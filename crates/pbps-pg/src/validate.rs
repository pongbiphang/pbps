//! PostgreSQL declaration structure and roles, checked before anything connects.
//!
//! The counterpart of `pbps-mssql/src/validate.rs`'s role half, and the place
//! [ADR-0010](../../../docs/ADR-0010-postgres-privileges.md) §1, §2 and §6
//! land. Every rule here is a rule of the engine, measured on 18.6; a matter
//! of taste is not a rule and does not belong in an error.
//!
//! # Why the schema grant is a refusal and not a warning
//!
//! PostgreSQL checks the *schema* before it looks at the object. A role
//! granted `SELECT` on a table in a schema it has no `USAGE` on holds a
//! permission the engine will never consult: measured, `has_table_privilege`
//! answers `t` while the very same role's `SELECT` is
//! `permission denied for schema app` (ADR-0010 §1). That is a declaration
//! whose plan applies cleanly and leaves the role unable to reach what it was
//! granted — the failure this project exists to make loud — so it is refused
//! where the user has the file open, with the line to add.

use pbps_model::ColumnName;
use pbps_model::storage::MethodPolicy;
use std::collections::BTreeSet;

use pbps_dialect::{DialectError, Expression};
use pbps_model::{
    GrantTarget, Index, ModuleId, ModuleKind, ObjectName, Permission, Role, Schema, Table,
};

use crate::quote;
use crate::types::DIALECT;

fn invalid(message: impl Into<String>) -> DialectError {
    DialectError::Invalid {
        dialect: DIALECT,
        message: message.into(),
    }
}

/// Structural declaration errors, measured on PostgreSQL 18.6. Unlike SQL
/// Server, repeated index keys, repeated INCLUDE columns, a key in INCLUDE,
/// and repeated local FK columns are legal here. Only PK/UNIQUE lists reject
/// duplicates. Index width depends on the server build and key-type eligibility
/// on installed operator classes. Both stay with the server, not guessed from
/// the stock catalogue by an offline validator (DECISIONS 452).
pub(crate) fn table_structure(table: &Table, declared: &pbps_model::Schema) -> Vec<DialectError> {
    let mut found = Vec::new();
    found.extend(table.constraint_name_conflicts().into_iter().map(invalid));
    // A comment is text, and the engine stores text without a NUL: refused where the file is
    // open rather than as a statement the server rejects (#2729; measured, DEC-2729.1).
    if table
        .description
        .as_ref()
        .is_some_and(|d| d.raw().contains('\0'))
    {
        found.push(invalid(
            "the table's `description` holds a NUL character, which a PostgreSQL comment cannot",
        ));
    }
    for (name, column) in &table.columns {
        if column
            .description
            .as_ref()
            .is_some_and(|d| d.raw().contains('\0'))
        {
            found.push(invalid(format!(
                "column `{name}`'s `description` holds a NUL character, which a PostgreSQL \
                 comment cannot",
                name = name.shown()
            )));
        }
    }
    for (part, name, text) in table.part_descriptions.iter() {
        if text.raw().contains('\0') {
            let kind = match part {
                pbps_model::Part::PrimaryKey => "primary key",
                pbps_model::Part::Unique => "unique constraint",
                pbps_model::Part::ForeignKey => "foreign key",
                pbps_model::Part::Check => "check",
                pbps_model::Part::Exclusion => "exclusion constraint",
                pbps_model::Part::Index => "index",
                pbps_model::Part::Computed => "computed column",
                pbps_model::Part::Policy => "policy",
            };
            let what = name.map_or_else(|| kind.to_owned(), |n| format!("{kind} `{}`", n.shown()));
            found.push(invalid(format!(
                "{what}'s `description` holds a NUL character, which a PostgreSQL comment cannot"
            )));
        }
    }
    // Refused whatever it names, so its structural problems are not asked
    // on top: the whole line is the mistake. `CLUSTER` is not the same
    // thing under another name — the engine's documentation calls it "a
    // one-time operation", after which new and updated rows go wherever
    // there is room — so there is no statement a plan could emit to honour
    // it (#1178).
    // The same for a column collation (#1175): the model holds SQL Server's,
    // and this reader still leaves a collated column out rather than
    // declaring it, so a declaration here has nothing it could round-trip to.
    for (name, column) in &table.columns {
        if let Some(collation) = &column.collation {
            found.push(invalid(format!(
                "column `{name}` names collation `{collation}`; column collations are modelled \
                 for SQL Server only, so remove the line",
                name = name.shown(),
                collation = pbps_model::escape::Escaped(collation.as_str()),
            )));
        }
    }
    if table.clustered.is_some() {
        found.push(invalid(
            "`clustered` is a SQL Server table layout: PostgreSQL has no clustered index \
             (`CLUSTER` reorders a table once and keeps no order), so remove the line",
        ));
    }
    // A filegroup is SQL Server's (#2813): PostgreSQL's counterpart is a
    // tablespace, which the model does not hold, so there is nothing a plan
    // could emit to honour the line.
    let filegrouped = table.filegroup.is_some()
        || table.primary_key.iter().any(|k| k.filegroup.is_some())
        || table.unique.values().any(|u| u.filegroup.is_some())
        || table.indexes.values().any(|i| i.filegroup.is_some());
    if filegrouped {
        found.push(invalid(
            "`filegroup` is a SQL Server placement: PostgreSQL's counterpart is a tablespace, \
             which these declarations do not hold, so remove the line",
        ));
    }
    found.extend(table.replica_identity_problems().into_iter().map(invalid));
    found.extend(table.storage_parameter_problems().into_iter().map(invalid));
    if let Some(pk) = &table.primary_key {
        found.extend(key_columns("primary key", &pk.columns, table, true));
    }
    for (name, unique) in &table.unique {
        let what = format!("unique constraint `{name}`", name = name.shown(),);
        found.extend(key_columns(&what, &unique.columns, table, true));
    }
    for (name, fk) in &table.foreign_keys {
        let what = format!("foreign key `{name}`", name = name.shown(),);
        found.extend(key_columns(&what, &fk.columns, table, false));
        if fk.columns.len() != fk.references_columns.len() {
            found.push(invalid(format!(
                "{what} has {} column(s) but references {}; the two sides must line up",
                fk.columns.len(),
                fk.references_columns.len()
            )));
        }
        if fk.references_columns.is_empty() {
            found.push(invalid(format!(
                "{what} names no columns on the referenced table"
            )));
        }
        // The referenced side, and only the referenced side. Measured on
        // 18.6, `FOREIGN KEY (a, b) REFERENCES p (x, x)` is
        // `42830: foreign key referenced-columns list must not contain
        // duplicates` — and it is refused even where a unique index really
        // does repeat that key, since `CREATE UNIQUE INDEX … (x, x)` is
        // itself legal here. So this is an analysis rule of the engine rather
        // than a missing-key error, unlike the 32-column width, which is the
        // build's `max_index_keys` and stays with the server (DECISIONS 452,
        // 506).
        //
        // The local list is left alone on purpose: 452 measured
        // `FOREIGN KEY (a, a) REFERENCES p (x, y)` **accepted** against a
        // composite unique key, and refusing it here would reject a valid
        // declaration. Two lists, two rules.
        //
        // Reported once per repeated name rather than once per repetition:
        // `(x, x, x)` is one mistake, and the remedy is the same for both
        // extra copies.
        let mut seen = BTreeSet::new();
        let mut said = BTreeSet::new();
        for column in &fk.references_columns {
            if !seen.insert(column) && said.insert(column) {
                found.push(invalid(format!(
                    "{what} names `{column}` twice on the referenced table;                      the referenced columns must be distinct",
                    column = column.shown(),
                )));
            }
        }
    }
    for (name, check) in &table.checks {
        // Asked of the engine's lexis rather than of Rust's whitespace class.
        // Non-ASCII whitespace can be an unquoted identifier here, so Unicode
        // `trim` would reject a legal boolean-column expression; `trim_ascii`
        // keeps those but misses the vertical tab, which this engine does
        // separate tokens with, and neither sees a comment (DECISIONS 504).
        if crate::LEXICON.expression_in(&check.expression) == Expression::Absent {
            found.push(invalid(format!(
                "check constraint `{name}` has an empty expression",
                name = name.shown(),
            )));
        }
    }
    // The prefix a staged attach's temporary CHECK takes (DEC-1638.1).
    // `baseline` removes one by its exact name, so a declared check that
    // could hold that name would be removed with it; and a table's
    // constraints of every kind share one namespace, so a key or a foreign
    // key holding it would fail the attach's `ADD`. None can.
    let constraints = table
        .primary_key
        .iter()
        .filter_map(|key| key.name.as_ref().map(|name| ("primary key", name)))
        .chain(table.unique.keys().map(|name| ("unique constraint", name)))
        .chain(table.foreign_keys.keys().map(|name| ("foreign key", name)))
        .chain(table.checks.keys().map(|name| ("check constraint", name)))
        .chain(
            table
                .exclude
                .keys()
                .map(|name| ("exclusion constraint", name)),
        );
    for (kind, name) in constraints {
        if name.raw().starts_with(crate::emit::SCAN_CHECK_PREFIX) {
            found.push(invalid(format!(
                "{kind} `{name}` starts with `{}`, which pbps keeps for the temporary \
                 CHECK of a staged attach; rename it",
                crate::emit::SCAN_CHECK_PREFIX,
                name = name.shown(),
            )));
        }
    }
    for (name, index) in &table.indexes {
        let what = format!("index `{name}`", name = name.shown(),);
        found.extend(index_shape(&what, index, table, declared));
    }
    found
}

/// The checks of a table's exclusion constraints, apart from [`table_structure`] since
/// a partition's own (DEC-2448.7) are checked with its parent's columns lent.
pub(crate) fn table_exclusions(table: &Table, declared: &pbps_model::Schema) -> Vec<DialectError> {
    table
        .exclude
        .iter()
        .flat_map(|(name, x)| exclusion(name, x, table, declared))
        .collect()
}

/// What an index and an exclusion constraint's backing index have in common:
/// the keys held to the table, an expression to being one, the payload and
/// the predicate, then the method's rules (DEC-1169.2, DEC-2448.1).
fn index_shape(
    what: &str,
    index: &Index,
    table: &Table,
    declared: &pbps_model::Schema,
) -> Vec<DialectError> {
    let mut found = Vec::new();
    // Column keys are held to the table; an expression key to being an
    // expression at all, as a filter is (DEC-1169.2). An index of
    // expression keys alone names no column and is not empty.
    let keys: Vec<_> = index
        .columns
        .iter()
        .filter_map(|c| c.key.column().cloned())
        .collect();
    if index.columns.is_empty() || !keys.is_empty() {
        found.extend(key_columns(what, &keys, table, false));
    }
    for key in &index.columns {
        if let Some(expression) = key.key.expression()
            && crate::LEXICON.expression_in(expression) == Expression::Absent
        {
            found.push(invalid(format!("{what} has an empty key expression")));
        }
    }
    for column in &index.include {
        if !table.columns.contains_key(column) {
            found.push(invalid(format!(
                "{what} includes `{column}`, which is not a column of this table",
                column = column.shown(),
            )));
        }
    }
    // The same question, and the same answer: measured, a partial index's
    // `WHERE` refuses a comment-only or whitespace-only expression exactly
    // as a check constraint does.
    if index
        .filter
        .as_ref()
        .is_some_and(|f| crate::LEXICON.expression_in(f) == Expression::Absent)
    {
        found.push(invalid(format!("{what} has an empty filter expression")));
    }
    found.extend(index_method(what, index, table, declared));
    found
}

/// An exclusion constraint (DEC-2448.3). Its keys, payload and predicate are an
/// index's, so they are asked as an index's are; what is its own is the method
/// (one the engine can back one with), the operator of each key, and where it
/// may stand. Whether an operator is commutative, is a member of the key's
/// operator family or returns a boolean is the engine's to say, as which key
/// types a method takes is: it refuses with its own message at the rehearsal.
/// A qualified operator class is held only where the project declares a package in
/// the class's schema (DEC-2447.14): with none there is nothing to vouch for what the
/// class is. Which of several declared packages owns it, and whether it is theirs
/// at all, is the plan's pin to prove against the engine.
pub(crate) fn provider_classes(
    name: &pbps_model::TableName,
    table: &Table,
    schema: &pbps_model::Schema,
) -> Vec<DialectError> {
    let mut uses = Vec::new();
    crate::class_pins::uses_in_table(name, table, &mut uses);
    let mut found = Vec::new();
    for used in uses {
        if schema
            .extensions
            .values()
            .any(|e| e.schema == used.wanted.schema)
        {
            continue;
        }
        found.push(invalid(format!(
            "`{}` indexes with operator class `{}`, and the project declares no extension in \
             schema `{}`; opt the package in with `pbps pull --extension NAME` and record it \
             with `pbps baseline`",
            name.shown(),
            used.shown,
            pbps_model::escape::Escaped(&used.wanted.schema),
        )));
    }
    for (exclusion, x) in &table.exclude {
        for key in &x.keys {
            let Some(operator_schema) = key.operator.schema() else {
                continue;
            };
            if !schema
                .extensions
                .values()
                .any(|e| e.schema == operator_schema)
            {
                found.push(invalid(format!(
                    "exclusion constraint `{}` on `{}` excludes with the operator `{}`, and the \
                     project declares no extension in schema `{}`; opt the package in with \
                     `pbps pull --extension NAME` and record it with `pbps baseline`",
                    exclusion.shown(),
                    name.shown(),
                    key.operator.shown(),
                    pbps_model::escape::Escaped(operator_schema),
                )));
            }
        }
    }
    found
}

fn exclusion(
    name: &pbps_model::ObjectLocalName,
    x: &pbps_model::ExclusionConstraint,
    table: &Table,
    declared: &pbps_model::Schema,
) -> Vec<DialectError> {
    let what = format!("exclusion constraint `{name}`", name = name.shown());
    let mut found = Vec::new();
    // A partitioned parent's (PostgreSQL 18 only; 16 refuses it, which the plan says by
    // name against a connected server, DEC-2448.6) holds every partition-key column.
    if let Some(by) = &table.partition_by {
        for column in &by.columns {
            if !pbps_diff::holds_key_with_equality(x, column) {
                found.push(invalid(format!(
                    "{what} is declared on a partitioned table and must hold the partition key \
                     column `{column}` as a plain key (not an expression, not `include`) \
                     excluded with `=`, or PostgreSQL 18 refuses it (DEC-2448.6)",
                    column = column.shown()
                )));
            }
        }
    }
    if !x.method.policy().exclusion {
        found.push(invalid(format!(
            "{what} names the `{}` method, which cannot back an exclusion constraint; use `btree` \
             or `gist`",
            x.method.as_str()
        )));
        return found;
    }
    if x.keys.is_empty() {
        found.push(invalid(format!("{what} has no keys")));
    }
    let as_index = Index {
        columns: x.keys.iter().map(|k| k.key.clone()).collect(),
        include: x.include.clone(),
        unique: false,
        filter: x.filter.clone(),
        method: x.method,
        storage_parameters: x.storage_parameters.clone(),
        filegroup: None,
    };
    found.extend(index_shape(&what, &as_index, table, declared));
    found
}

/// The access methods and operator classes this model holds (DEC-1169.1): the
/// B-tree under each type's default class, and GIN over `jsonb` under
/// `jsonb_ops`, its default, or `jsonb_path_ops`. Anything else would be
/// created as declared but read back as a limitation, so it is refused here
/// rather than applied and then refused. What each method may do is its row in
/// the model's policy table, and which classes are the engine's own is
/// [`crate::index_policy`]'s, shared with the pull (DEC-2448.1).
///
/// Measured on 18.6: `gin` refuses `UNIQUE` ("access method \"gin\" does not
/// support unique indexes"), `INCLUDE` and `ASC`/`DESC`, and an `int` column
/// has no default GIN class at all.
fn index_method(
    what: &str,
    index: &Index,
    table: &Table,
    declared: &pbps_model::Schema,
) -> Vec<DialectError> {
    use crate::index_policy::{
        ClassProblem, class_problem, expression_class_problem, holds_expression_key,
        holds_key_type, key_scope, key_type_of, offered, provider_key,
    };
    let policy = index.method.policy();
    let method = index.method.as_str().to_ascii_uppercase();
    let mut found = Vec::new();
    if index.unique && !policy.unique {
        found.push(invalid(format!(
            "{what} is a {method} index, which cannot be unique"
        )));
    }
    if !index.include.is_empty() && !policy.include {
        found.push(invalid(format!(
            "{what} is a {method} index, which cannot include payload columns"
        )));
    }
    for key in &index.columns {
        let shown = pbps_model::escape::Escaped(key.key.text());
        if key.descending && !policy.ordered {
            found.push(invalid(format!(
                "{what} orders `{shown}` descending, and a {method} index has no order"
            )));
        }
        // A key naming a class a package provides is held over what the class is for,
        // which the pin proves at plan (DEC-2447.14): the method's own key-type gates
        // are for the engine's classes.
        let provided = provider_key(policy, key);
        let column = match key.key.column() {
            Some(column) => Some(column),
            None if !holds_expression_key(policy, provided) => {
                found.push(invalid(format!(
                    "{what} is a {method} index over the expression `{shown}`, and this model \
                     holds {method} only over {}",
                    key_scope(policy)
                )));
                continue;
            }
            None => None,
        };
        if let Some(column) = column {
            // A missing column is already named by `key_columns`.
            if !provided
                && table
                    .columns
                    .get(column)
                    .is_some_and(|c| !holds_key_type(policy, c))
            {
                found.push(unnamed_package_default(what, &method, policy, key, table, declared).unwrap_or_else(|| invalid(format!(
                    "{what} is a {method} index over `{column}`, and this model holds {method} \
                     only over {}{}",
                    key_scope(policy),
                    // BRIN has an operator class for what a cast reaches, so an
                    // expression is the way to index a column of any other type.
                    if policy.method == pbps_model::IndexMethod::Brin {
                        "; index an expression over it, such as `(flag::integer)`"
                    } else {
                        ""
                    },
                    column = column.shown(),
                ))));
            }
        }
        found.extend(key_collation(what, policy, &method, key, table));
        let mut spoke = false;
        if let (Some(column), false, false) = (column, policy.typed_columns.is_empty(), provided) {
            let typed = typed_column(what, policy, &method, key, column, table).map(|refused| {
                unnamed_package_default(what, &method, policy, key, table, declared)
                    .unwrap_or(refused)
            });
            spoke = typed.is_some();
            found.extend(typed);
        }
        let Some(class) = &key.opclass else {
            found.extend(key_parameters(what, policy, key));
            continue;
        };
        // The type a class is read against: the key column's entry of the
        // method's key types (DEC-1984.1).
        let key_type = column
            .and_then(|c| table.columns.get(c))
            .and_then(|c| key_type_of(policy, c));
        let at = format!("`{shown}`");
        let named = class.shown();
        // The type's message already named the class; a method with no class of
        // its own to offer has nothing to add to it.
        if spoke && policy.classes.is_empty() {
            continue;
        }
        let problem = match column {
            Some(_) => class_problem(policy, class, key_type),
            None => expression_class_problem(policy, class),
        };
        let said = match problem {
            None => {
                found.extend(key_parameters(what, policy, key));
                continue;
            }
            // The B-tree's own wording: its direction words are the likelier slip.
            Some(ClassProblem::DefaultOnly) if method == "BTREE" => format!(
                "{what} indexes {at} with operator class `{named}`; a B-tree index here \
                 takes only its type's default class, so leave the class out \
                 (or, if `{named}` was meant as a direction, it is `asc` or `desc`)"
            ),
            Some(ClassProblem::DefaultOnly) => format!(
                "{what} indexes {at} with operator class `{named}`; a {method} index here \
                 takes only its type's default class, so leave the class out"
            ),
            Some(ClassProblem::DefaultSpelledOut) => format!(
                "{what} names `{named}` for {at}, which is {method}'s default for \
                 `{}`; leave the class out",
                key_type.map_or("its key type", |k| k.base)
            ),
            // An expression's type is the engine's to bind: the class is judged
            // against every type the method holds, and the engine against this one.
            Some(ClassProblem::NotHeld) if key_type.is_none() && !policy.key_types.is_empty() => {
                format!(
                    "{what} indexes {at} with operator class `{named}`, which is not an \
                     engine class of {method} that this model holds; leave the class out for \
                     the type's default, or name the minmax-multi or Bloom class of the \
                     expression's type (`int4_minmax_multi_ops`, `int4_bloom_ops`)"
                )
            }
            // A type with no class beside its default has nothing to offer but it.
            Some(ClassProblem::NotHeld) if key_type.is_some_and(|k| k.classes.is_empty()) => {
                let key = key_type.expect("checked");
                format!(
                    "{what} indexes {at} with operator class `{named}`; a {method} index \
                     over `{}` here takes only its default `{}`, so leave the class out",
                    key.base, key.default_class
                )
            }
            Some(ClassProblem::NotHeld) => format!(
                "{what} indexes {at} with operator class `{named}`; a {method} index \
                 over `{}` here takes `{}` or, by leaving it out, the \
                 default `{}`",
                key_type.map_or("its key type", |k| k.base),
                key_type
                    .map_or(policy.classes, |k| k.classes)
                    .join("` or `"),
                key_type.map_or("its default", |k| k.default_class),
            ),
            Some(ClassProblem::Outside) => format!(
                "{what} indexes {at} with operator class `{named}`, which a schema owns; a {method} \
                 index here holds only the engine's own classes ({}), because no package \
                 provides one for it",
                if policy.classes.is_empty() && policy.key_types.is_empty() {
                    "none, for a B-tree".to_owned()
                } else {
                    offered(policy, key_type)
                }
            ),
        };
        found.push(invalid(said));
    }
    found
}

/// The refusal of a column key without a class whose default is a package's:
/// pbps writes and reads such a class by name, so the message gives the one thing
/// to write (DEC-2448.10). `None` for every other key.
fn unnamed_package_default(
    what: &str,
    method: &str,
    policy: &MethodPolicy,
    key: &pbps_model::IndexColumn,
    table: &Table,
    declared: &pbps_model::Schema,
) -> Option<DialectError> {
    if key.opclass.is_some() {
        return None;
    }
    let column = key.key.column()?;
    let crate::index_policy::PackageDefault {
        package,
        class,
        schema,
    } = crate::index_policy::package_default(policy.method, table.columns.get(column)?, declared)?;
    let to_write = match schema {
        Some(schema) => format!(
            "name it with `opclass: {}.{class}`",
            pbps_model::escape::Escaped(schema)
        ),
        None => format!(
            "name it with `opclass: SCHEMA.{class}`, SCHEMA being the one the package is \
             installed in (a project that does not declare the package yet opts it in with \
             `pbps pull --extension {package}`)"
        ),
    };
    Some(invalid(format!(
        "{what} gives `{}` no operator class under {method}, where its default class comes from \
         the extension `{package}` and is written by name: {to_write}",
        column.shown()
    )))
}

/// A key's operator class parameters (DEC-2449.2): each is an option of the key's
/// class, in the one canonical spelling the loader and the pull both write, and
/// there are none without a class to hold them.
fn key_parameters(
    what: &str,
    policy: &MethodPolicy,
    key: &pbps_model::IndexColumn,
) -> Vec<DialectError> {
    let shown = pbps_model::escape::Escaped(key.key.text());
    let Some(class) = &key.opclass else {
        return (!key.opclass_parameters.is_empty())
            .then(|| {
                invalid(format!(
                    "{what} gives `{shown}` operator class parameters and no operator class"
                ))
            })
            .into_iter()
            .collect();
    };
    key.opclass_parameters
        .iter()
        .filter_map(|(name, value)| {
            let why = match policy.canonical_class_parameter(class, name, value) {
                Ok(canonical) if canonical == *value => return None,
                Ok(canonical) => {
                    format!("`{value}` is not in its canonical spelling `{canonical}`")
                }
                Err(why) => why,
            };
            Some(invalid(format!(
                "{what} sets operator class parameter `{}` on `{shown}`: {why}",
                pbps_model::escape::Escaped(name),
            )))
        })
        .collect()
}

/// What a key's collation may be (DEC-2448.2): held for a column key of a
/// method that collates, over a column the engine can collate, and never the
/// collation a key already has. Measured on 16.15 and 18.6: `COLLATE` on an
/// `integer`, `inet` or `int4range` key is "collations are not supported by
/// type ...", and `COLLATE "default"` on a default-collation column is stored
/// as no collation at all.
fn key_collation(
    what: &str,
    policy: &MethodPolicy,
    method: &str,
    key: &pbps_model::IndexColumn,
    table: &Table,
) -> Option<DialectError> {
    let collation = key.collation.as_deref()?;
    let shown = pbps_model::escape::Escaped(key.key.text());
    let named = pbps_model::escape::Escaped(collation);
    if !policy.collation {
        return Some(invalid(format!(
            "{what} collates `{shown}` by `{named}`, and a {method} index has no collation"
        )));
    }
    let Some(column) = key.key.column() else {
        return Some(invalid(format!(
            "{what} collates the expression `{shown}` by `{named}`; this model holds a collation \
             for a column key only, because the catalog does not tell an expression's own \
             collation from one written beside it"
        )));
    };
    if collation == "default" {
        return Some(invalid(format!(
            "{what} collates `{shown}` by `default`, which is what a key already has; leave the \
             collation out"
        )));
    }
    if collation.is_empty() || collation.contains(['.', '"', '\0']) {
        return Some(invalid(format!(
            "{what} collates `{shown}` by `{named}`, which is not the name of a `pg_catalog` \
             collation; a collation of another schema is not supported"
        )));
    }
    let ty = table
        .columns
        .get(column)
        .and_then(|c| crate::types::normalize(&c.ty).ok())?;
    // A type of the user's (a domain over `text`, an enum) is for the engine to
    // answer; a built-in one is collatable only if it is a string. An array is
    // collatable exactly when its element is: `text[]`, `varchar[]` and
    // `char[]` take a key collation, `int[]` is `42804` (measured on 16.15 and
    // 18.6).
    let element = ty.element();
    let collatable = element.type_ref().is_some()
        || matches!(
            element.base.as_str(),
            "text" | "character varying" | "character"
        );
    (!collatable).then(|| {
        invalid(format!(
            "{what} collates `{shown}` by `{named}`, and column `{column}` is of type `{}`, which \
             has no collation",
            pbps_model::escape::Escaped(&ty.base),
            column = column.shown(),
        ))
    })
}

/// A method held over a few column types only (GiST, DEC-2448.2): a column key
/// must be of one of them, and name the class the table says (`inet_ops` for
/// `inet`), or none where the type has a default. Every other type is indexed
/// through an expression.
fn typed_column(
    what: &str,
    policy: &MethodPolicy,
    method: &str,
    key: &pbps_model::IndexColumn,
    column: &ColumnName,
    table: &Table,
) -> Option<DialectError> {
    let ty = crate::types::normalize(&table.columns.get(column)?.ty).ok()?;
    let shown = pbps_model::escape::Escaped(key.key.text());
    let admitted = (!ty.is_array() && ty.type_ref().is_none())
        .then(|| {
            policy
                .typed_columns
                .iter()
                .find(|(base, _)| *base == ty.base)
        })
        .flatten();
    let example = if method == "BRIN" {
        "(flag::integer)"
    } else {
        "int4range(a, b)"
    };
    let Some((_, required)) = admitted else {
        return Some(invalid(format!(
            "{what} is a {method} index over `{shown}` of type `{}`, which has no {method} \
             operator class here; index an expression over it, such as `{example}` \
             (this model holds {method} over a column of the types {} only)",
            pbps_model::escape::Escaped(&ty.base),
            policy
                .typed_columns
                .iter()
                .map(|(base, _)| format!("`{base}`"))
                .collect::<Vec<_>>()
                .join(", "),
        )));
    };
    let named = key.opclass.as_ref().and_then(|c| c.as_bare());
    match (required, named) {
        (Some(class), Some(n)) if *class == n => None,
        (Some(class), _) => Some(invalid(format!(
            "{what} indexes `{shown}` of type `{}` under {method}, which needs the class \
             `{class}`: name it with `opclass: {class}`",
            pbps_model::escape::Escaped(&ty.base),
        ))),
        (None, Some(_)) => Some(invalid(format!(
            "{what} names a class for `{shown}` of type `{}`, which takes its default under \
             {method}; leave the class out",
            pbps_model::escape::Escaped(&ty.base),
        ))),
        (None, None) => None,
    }
}

/// The foreign keys of `table` that reference a column the referenced table does
/// not declare (#3348), as this dialect refuses them.
pub(crate) fn undeclared_references(
    table: &Table,
    schema: &pbps_model::Schema,
) -> Vec<DialectError> {
    table
        .undeclared_foreign_key_references(schema)
        .into_iter()
        .map(invalid)
        .collect()
}

fn key_columns(
    what: &str,
    columns: &[ColumnName],
    table: &Table,
    distinct: bool,
) -> Vec<DialectError> {
    let mut found = Vec::new();
    if columns.is_empty() {
        found.push(invalid(format!("{what} names no columns")));
    }
    let mut seen = BTreeSet::new();
    for name in columns {
        if !table.columns.contains_key(name) {
            found.push(invalid(format!(
                "{what} references `{name}`, which is not a column of this table",
                name = name.shown(),
            )));
        }
        if distinct && !seen.insert(name) {
            found.push(invalid(format!(
                "{what} names `{name}` twice",
                name = name.shown(),
            )));
        }
    }
    found
}

/// The permissions PostgreSQL has, among the words the model spells
/// (ADR-0010 §6). The union minus SQL Server's two: measured on 18.6,
/// `GRANT ALTER ON app.customer TO r` is
/// `ERROR: unrecognized privilege type "alter"` and `VIEW DEFINITION` is a
/// syntax error at `DEFINITION` — on an object and on a schema alike, so
/// neither is a permission this engine has anywhere.
///
/// `maintain` **is** in this list. Whether the server has it is a question
/// about the server, not about the word: it arrived in PostgreSQL 17, the
/// model holds no server version, and the check therefore belongs to the
/// connected path ([`crate::roles::unsupported_permissions`]) rather than here
/// (ADR-0010 amendment).
pub(crate) const PERMISSIONS: [Permission; 11] = [
    Permission::Select,
    Permission::Insert,
    Permission::Update,
    Permission::Delete,
    Permission::References,
    Permission::Execute,
    Permission::Usage,
    Permission::Create,
    Permission::Truncate,
    Permission::Trigger,
    Permission::Maintain,
];

/// Whether PostgreSQL has `p` at all, on any target.
pub(crate) fn has_permission(p: Permission) -> bool {
    PERMISSIONS.contains(&p)
}

/// The words this engine has, for a message.
pub(crate) fn permission_words() -> String {
    PERMISSIONS
        .iter()
        .map(|p| p.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The permissions the engine defines on a schema. Measured:
/// `GRANT SELECT ON SCHEMA app TO r` is
/// `ERROR: invalid privilege type SELECT for schema`, and
/// `GRANT USAGE, CREATE ON SCHEMA app` is accepted and reads back as `UC`.
const SCHEMA_PERMISSIONS: [Permission; 2] = [Permission::Usage, Permission::Create];

/// PostgreSQL's own name for "everyone", which is not a role a declaration may
/// name.
///
/// Measured, and the quoting is the trap: `GRANT INSERT ON gr.t TO "public"` —
/// quoted, the way every identifier this emitter writes is quoted — grants to
/// PUBLIC (`=a/postgres` in the ACL), while `CREATE ROLE "public"` is
/// `role name "public" is reserved`. So a role declared under that name is not
/// a role at all: pbps would compare a set of grants against every principal
/// in the cluster, and a `GRANT` it wrote would open the object to all of
/// them. `"Public"` is an ordinary role and is left alone — measured, it lands
/// in the ACL as `Public=d/postgres`.
const PUBLIC: &str = "public";

/// The schema every principal can enter without holding a grant on it.
///
/// It is the same word, and for a related reason: `initdb` grants `USAGE` on
/// the schema `public` to PUBLIC in every database it makes. **Measured on
/// 18.6**, `pg_namespace.nspacl` for it is
/// `{pg_database_owner=UC/pg_database_owner,=U/pg_database_owner}` — the second
/// entry is PUBLIC's `USAGE`, and it is not `acldefault`'s doing
/// (`acldefault('n', ...)` is `{owner=UC/owner}` alone) but the state every
/// database starts in. A role holding only `SELECT` on `public.pubt` reads it
/// with no schema grant at all, measured.
///
/// So §1's rule — a grant in a schema the role cannot enter reaches nothing —
/// does not hold here, and applying it refused every project whose tables live
/// where PostgreSQL puts them by default, including the one `pull` writes from
/// such a database.
///
/// A DBA who revokes that `USAGE` makes this check say nothing where it would
/// have had something to say. That is the limit this check already has: `USAGE`
/// can also arrive through a membership, which is never declared, compared or
/// touched (ADR-0005), so what it catches is the ordinary mistake — a project's
/// own schema with no `usage` line — and not every unreachable grant there is.
/// What PUBLIC holds on a schema is reported by `pull` as context (ADR-0010
/// §5, DECISIONS 383).
const REACHABLE_WITHOUT_A_GRANT: &str = "public";

/// What a grant target is, among the kinds this model can declare.
///
/// A trigger is missing on purpose: measured, `GRANT SELECT ON gr.gr_trg` is
/// `relation "gr.gr_trg" does not exist` — a trigger is not a securable on
/// this engine, and it is not an [`ObjectName`] either
/// ([`ModuleId::referenced_name`] answers `None` for one), so the model refuses
/// the target before this file sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    Table,
    View,
    Function,
    Procedure,
    Sequence,
}

impl TargetKind {
    /// The permissions the engine defines on this kind, among the ones a
    /// declaration can name. Measured on 18.6, every word against every kind:
    /// a table and a view take the same eight, and a function and a procedure
    /// take `EXECUTE` and nothing else.
    const fn permissions(self) -> &'static [Permission] {
        use Permission::*;
        match self {
            TargetKind::Table | TargetKind::View => &[
                Select, Insert, Update, Delete, References, Truncate, Trigger, Maintain,
            ],
            TargetKind::Function | TargetKind::Procedure => &[Execute],
            TargetKind::Sequence => &[Usage, Select, Update],
        }
    }

    const fn article(self) -> &'static str {
        match self {
            TargetKind::Table => "a table",
            TargetKind::View => "a view",
            TargetKind::Function => "a function",
            TargetKind::Procedure => "a procedure",
            TargetKind::Sequence => "a serial sequence",
        }
    }
}

/// What the declarations say `object` is, or why the name does not identify
/// one thing.
///
/// `Ok(None)` is "the declarations do not have it" — the model's own finding
/// ([`pbps_model::role::check`]), not this one's, and reporting it twice would
/// have the user fix one message and see the other.
///
/// **Which namespace a bare name means is read off the permissions**, exactly
/// as [`crate::emit`]'s `securable` reads it. PostgreSQL keeps relations and
/// routines in two namespaces and a name may be in both — measured on 18.6, a
/// table `co.f` and a function `co.f(integer)` coexist, `GRANT SELECT ON TABLE
/// co.f` reaches the table and `GRANT EXECUTE ON ROUTINE co.f` reaches the
/// routine. Answering "a table" for both would refuse the second, which is a
/// grant this engine runs (DECISIONS 379).
fn target_kind(
    object: &ObjectName,
    permissions: &BTreeSet<Permission>,
    schema: &Schema,
) -> Result<Option<TargetKind>, DialectError> {
    // A relation of that name, if the declarations have one. Not consulted
    // first when `EXECUTE` is asked for: the emitter would write `ON ROUTINE`
    // there, and the routine is what the grant reaches.
    let relation = || {
        if schema.tables.contains_key(object) {
            return Some(TargetKind::Table);
        }
        schema
            .modules
            .iter()
            .find(|(id, m)| {
                m.kind == ModuleKind::View && id.referenced_name().as_ref() == Some(object)
            })
            .map(|_| TargetKind::View)
    };
    if !permissions.contains(&Permission::Execute)
        && let Some(kind) = relation()
    {
        return Ok(Some(kind));
    }
    let answering: Vec<(&ModuleId, ModuleKind)> = schema
        .modules
        .iter()
        .filter(|(id, _)| matches!(id, ModuleId::Routine(_)))
        .filter(|(id, _)| id.referenced_name().as_ref() == Some(object))
        .map(|(id, m)| (id, m.kind))
        .collect();
    // Overloading is why `GrantTarget::Routine` exists (ADR-0009 §1), and a
    // bare name is not that identity — so on this engine a routine is granted
    // on by signature and by nothing else, however few overloads there are
    // today.
    //
    // **Not only the ambiguous case.** With one overload the engine takes the
    // bare `GRANT EXECUTE ON ROUTINE gr.f` happily, and the plan still never
    // converges: `pull` reads every routine grant back out of `pg_proc` as
    // `app.f(integer)` — the signature is all the catalog has — so a
    // declaration spelling it `app.f` differs from the state on every
    // comparison, and each plan revokes the signature and grants the bare name
    // again for ever. The mirror of this is refused on the other engine, where
    // nothing overloads and a signature is the spelling its catalog cannot
    // produce (`pbps_mssql::validate::role`).
    //
    // (DECISIONS 381.) The two overloads case says more, because there the
    // statement fails as well: measured, `GRANT EXECUTE ON ROUTINE gr.f` on an overloaded name is
    // `routine name "gr.f" is not unique`, with the engine's own hint to name
    // the argument list — after everything ordered before it has run.
    if !answering.is_empty() {
        let mut signatures: Vec<String> = answering
            .iter()
            .map(|(id, _)| id.raw().to_string())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        signatures.sort();
        let signatures: Vec<_> = signatures
            .iter()
            .map(|signature| pbps_model::escape::Escaped(signature).to_string())
            .collect();
        return Err(invalid(if signatures.len() == 1 {
            format!(
                "`{object}` is a routine, which this engine identifies by its signature and not \
                 by its name (ADR-0009 section 1): `pull` reads the grant back as `{}`, so a declaration \
                 spelling it `{object}` would differ from the database on every plan and each \
                 plan would revoke and re-grant it. Write `{}` instead",
                signatures[0],
                signatures[0],
                object = object.shown()
            )
        } else {
            format!(
                "`{object}` names {} overloads, so PostgreSQL cannot tell which one this grant is \
                 on (`routine name \"{object}\" is not unique`); write the signature instead -- \
                 one of {}",
                answering.len(),
                signatures.join(", "),
                object = object.shown()
            )
        }));
    }
    // `EXECUTE` on a name the declarations hold only as a relation: the kind
    // is the relation's, so the message below names what it actually is.
    Ok(relation())
}

/// What the declarations say the routine at this exact signature is.
///
/// `None` is "the declarations do not have it", which is the model's finding
/// (`pbps_model::role::check`) and not this one's.
fn routine_kind(routine: &pbps_model::RoutineId, schema: &Schema) -> Option<TargetKind> {
    let (_, module) = schema
        .modules
        .iter()
        .find(|(id, _)| matches!(id, ModuleId::Routine(other) if other == routine))?;
    Some(match module.kind {
        ModuleKind::Procedure => TargetKind::Procedure,
        ModuleKind::View | ModuleKind::Function | ModuleKind::Trigger => TargetKind::Function,
    })
}

/// Every problem with a role (ADR-0005, ADR-0010).
///
/// The names have to be ones this dialect can write, each permission has to be
/// one this engine has at all (§6) and then one the engine defines on what the
/// target *is*, and a grant on an object has to come with the `USAGE` that
/// makes it reach anything (§1).
///
/// Returns one error per problem, all of them: a role with three unspellable
/// grants should need one pass.
pub fn role(name: &pbps_model::RoleName, role: &Role, schema: &Schema) -> Vec<DialectError> {
    let mut errs = Vec::new();
    if let Err(e) = quote(name.raw()) {
        errs.push(e);
    }
    if name.raw() == PUBLIC {
        errs.push(invalid(format!(
            "`{PUBLIC}` is PostgreSQL's name for every principal in the cluster, not a role: \
             `CREATE ROLE \"{PUBLIC}\"` is refused as reserved, and a `GRANT ... TO \"{PUBLIC}\"` \
             -- quoted, as this emitter writes every name -- opens the object to all of them. \
             Declare a role of your own and grant to that; what PUBLIC holds is reported by \
             `pull` as context and never managed (ADR-0010 section 5)"
        )));
    }
    // `pg_` is the engine's own prefix: measured, `CREATE ROLE pg_thing` is
    // `role name "pg_thing" is reserved`. Nothing here creates a role
    // (`manages_roles` is false), so the refusal is not about the `CREATE` —
    // it is that the sixteen `pg_*` roles are the cluster's predefined ones,
    // whose membership and grants are the DBA's and not this project's.
    if name.raw().starts_with("pg_") {
        errs.push(invalid(format!(
            "`{name}` is in PostgreSQL's reserved `pg_` namespace, which holds the cluster's \
             predefined roles; the engine refuses `CREATE ROLE` on such a name, and what those \
             roles are granted is the cluster's business rather than this database's \
             (ADR-0010 section 3)",
            name = name.shown(),
        )));
    }

    // The schemas this role holds `USAGE` on, from its own declaration. A
    // membership could supply it too — and membership is deliberately never
    // declared, compared or touched (ADR-0005), so it is not a fact this file
    // could read even if it wanted to.
    let usable: BTreeSet<&str> = role
        .grants
        .iter()
        .filter(|(_, permissions)| permissions.contains(&Permission::Usage))
        .filter_map(|(target, _)| match target {
            GrantTarget::Schema(s) => Some(s.as_str()),
            GrantTarget::Object(_) | GrantTarget::Routine(_) | GrantTarget::Sequence(_) => None,
        })
        .collect();

    for (target, permissions) in &role.grants {
        let parts: Vec<&str> = match target {
            GrantTarget::Object(o) => vec![&o.schema, &o.name],
            GrantTarget::Routine(r) => vec![&r.name.schema, &r.name.name],
            GrantTarget::Sequence(c) => vec![&c.table.schema, &c.table.name, c.name.raw()],
            GrantTarget::Schema(s) => vec![s],
        };
        for part in parts {
            if let Err(e) = quote(part) {
                errs.push(e);
            }
        }
        // A schema the pull does not read. The engine takes the grant —
        // measured, `GRANT USAGE ON SCHEMA information_schema TO r` runs — and
        // the reader skips those schemas because they are the engine's own and
        // not a project's (`crate::catalog::a_projects_schema`). The grant
        // would then come back as absent: the apply's own read-back would
        // refuse it for not having achieved what it asked, and every plan after
        // it would propose the same `GRANT` again. Refused here, where the
        // remedy is a line in a file.
        let schema_of = target.schema();
        // The name that fails somewhere else entirely, and the reason a grant
        // needs the check a table already has: `$user` is what this engine
        // substitutes for the current role's own schema wherever a
        // `search_path` names it, quoted or not
        // (`emit::NOT_A_SCHEMA_A_PATH_CAN_NAME`). Every `Grant` and `Revoke`
        // is emitted through `scoped`, whose `write_path` refuses that name —
        // so the declaration passes this command and stops `plan` instead,
        // one command later than the remedy is (#272).
        if schema_of == crate::emit::NOT_A_SCHEMA_A_PATH_CAN_NAME {
            errs.push(invalid(format!(
                "role `{name}`: `{target}` is in a schema named `{schema_of}`, which this \
                 engine reads as the current role's own schema wherever a `search_path` names \
                 it -- quoting does not make it literal. Every grant this dialect emits sets \
                 the path first, so no plan can carry this one. Grant in a schema the path \
                 can name",
                target = target.shown(),
                name = name.shown(),
            )));
            continue;
        }
        if !crate::catalog::a_projects_schema(schema_of) {
            errs.push(invalid(format!(
                "role `{name}`: `{target}` is in schema `{schema_of}`, which is the engine's \
                 own and not a project's: `pg_catalog`, `information_schema` and every `pg_` \
                 schema are left out of the pull, so a grant there reads back as absent and \
                 every plan would propose it again (DECISIONS 385). Grant in a schema this \
                 project declares",
                target = target.shown(),
                name = name.shown(),
                schema_of = pbps_model::escape::Escaped(schema_of),
            )));
            continue;
        }
        // A word the model spells for the other engine (§6). Refused by name,
        // on any target — the engine's parser stops at the word before it
        // looks at the target — and left out of the kind check below, which
        // would otherwise report the same grant twice.
        for p in permissions
            .iter()
            .filter(|p| **p != Permission::SerialSequences && !has_permission(**p))
        {
            errs.push(invalid(format!(
                "role `{name}`: `{}` on `{target}` is not a permission PostgreSQL has; it is SQL \
                 Server's (ADR-0010 section 6), and this engine takes {}",
                p.as_str(),
                permission_words(),
                target = target.shown(),
                name = name.shown(),
            )));
        }
        let engine_words = || permissions.iter().copied().filter(|p| has_permission(*p));

        match target {
            // §2. A `schema::` grant means "present and future" on SQL Server,
            // and PostgreSQL has no such thing to mean: `GRANT SELECT ON ALL
            // TABLES IN SCHEMA` is one-shot — measured, a table created after
            // it is not covered — and `ALTER DEFAULT PRIVILEGES` covers only
            // what *one* role goes on to create, which makes who runs the plan
            // part of what the declaration means. Refused rather than
            // approximated by either: the two spellings would read identically
            // in the file and differ in the database.
            GrantTarget::Schema(s) => {
                for p in engine_words().filter(|p| !SCHEMA_PERMISSIONS.contains(p)) {
                    errs.push(invalid(format!(
                        "role `{name}`: `{}` on `{target}` is not a permission PostgreSQL defines \
                         on a schema (`invalid privilege type {} for schema`), which takes only \
                         {}. On this engine a schema grant does not carry to the objects in it: \
                         `GRANT ... ON ALL TABLES IN SCHEMA` applies once to what is there now, \
                         and `ALTER DEFAULT PRIVILEGES` covers only what one role creates \
                         afterwards (ADR-0010 section 2). Grant `{}` on each object instead, and keep \
                         `schema::{s}: [usage]` so the role can reach them",
                        p.as_str(),
                        p.as_str().to_ascii_uppercase(),
                        SCHEMA_PERMISSIONS
                            .iter()
                            .map(|p| p.as_str())
                            .collect::<Vec<_>>()
                            .join(" and "),
                        p.as_str(),

                        target = target.shown(),
                        name = name.shown(),
                        s = pbps_model::escape::Escaped(s),
                    )));
                }
            }
            GrantTarget::Object(_) | GrantTarget::Routine(_) | GrantTarget::Sequence(_) => {
                let schema_of = target.schema();
                // §1, and it is checked once per target rather than once per
                // permission: a grant with three permissions on a schema the
                // role cannot enter is one mistake.
                if !usable.contains(schema_of) && schema_of != REACHABLE_WITHOUT_A_GRANT {
                    errs.push(invalid(format!(
                        "role `{name}`: `{target}` is granted in schema `{schema_of}`, which this \
                         role has no `usage` on -- PostgreSQL checks the schema before the object, \
                         so every permission here reaches nothing and the role's own query is \
                         `permission denied for schema {schema_of}` (ADR-0010 section 1, measured). Add \
                         `schema::{schema_of}: [usage]` to this role",
                        target = target.shown(),
                        name = name.shown(),
                        schema_of = pbps_model::escape::Escaped(schema_of),
                    )));
                }
                let kind = match target {
                    GrantTarget::Object(o) => match target_kind(o, permissions, schema) {
                        Ok(kind) => kind,
                        Err(e) => {
                            errs.push(e);
                            continue;
                        }
                    },
                    // A signature names one overload, so the schema answers
                    // directly. `EXECUTE` is the only permission either kind
                    // takes, but which kind it is decides what the message
                    // calls it — and a message that told an operator their
                    // procedure was a function would be one more thing to
                    // disbelieve.
                    GrantTarget::Routine(r) => routine_kind(r, schema),
                    GrantTarget::Sequence(_) => Some(TargetKind::Sequence),
                    GrantTarget::Schema(_) => unreachable!("matched above"),
                };
                let Some(kind) = kind else { continue };
                for p in engine_words().filter(|p| !kind.permissions().contains(p)) {
                    errs.push(invalid(format!(
                        "role `{name}`: `{}` does not apply to `{target}`, {}: the engine refuses \
                         that GRANT, and it would refuse it on a database the changes before it \
                         had already altered. {} takes {}",
                        p.as_str(),
                        kind.article(),
                        kind.article(),
                        kind.permissions()
                            .iter()
                            .map(|p| p.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                        target = target.shown(),
                        name = name.shown(),
                    )));
                }
            }
        }
    }
    errs
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::{IndexMethod, Module, ModuleKind, RoutineArg, RoutineId, Table};

    /// A schema with one table, one view, one procedure and two overloads of
    /// one function — the shapes a grant can name, and the one that is not an
    /// identity.
    fn declarations() -> Schema {
        let mut schema = Schema::default();
        schema.tables.insert(
            "app.customer".parse().expect("a table name parses"),
            Table::default(),
        );
        let mut module = |id: &str, kind: ModuleKind| {
            schema.modules.insert(
                id.parse().expect("a module id parses"),
                Module {
                    kind,
                    description: None,
                    definition: "SELECT 1".to_owned(),
                    options: Default::default(),
                },
            );
        };
        module("app.recent", ModuleKind::View);
        module("app.archive(integer)", ModuleKind::Procedure);
        module("app.f(integer)", ModuleKind::Function);
        module("app.f(text)", ModuleKind::Function);
        module("app.solo(integer)", ModuleKind::Function);
        // A name in both namespaces. **Measured on 18.6**: a table `co.f` and
        // a function `co.f(integer)` coexist, and each takes its own GRANT.
        schema.tables.insert(
            "app.both".parse().expect("a table name parses"),
            Table::default(),
        );
        module("app.both(integer)", ModuleKind::Function);
        schema
    }

    fn granting(pairs: &[(&str, &[Permission])]) -> Role {
        let mut role = Role::default();
        for (target, permissions) in pairs {
            role.grants.insert(
                target.parse().expect("a grant target parses"),
                permissions.iter().copied().collect(),
            );
        }
        role
    }

    fn messages(name: &str, role: &Role) -> Vec<String> {
        role_errors(name, role)
            .into_iter()
            .map(|e| e.to_string())
            .collect()
    }

    fn role_errors(name: &str, role: &Role) -> Vec<DialectError> {
        super::role(&pbps_model::RoleName::from(name), role, &declarations())
    }

    /// `baseline` removes a staged attach's temporary CHECK by its exact
    /// name, so no declared constraint may take the prefix that name has
    /// (DEC-1638.1): a check would be removed with it, and any kind would
    /// fail the attach's `ADD`, in the namespace they share.
    #[test]
    fn a_declared_constraint_cannot_take_the_staged_attachs_name() {
        let refused = |kind: &str, name: &str| {
            let mut table = Table::default();
            for column in ["n", "m"] {
                table.columns.insert(
                    column.into(),
                    pbps_model::Column::new("integer".parse().unwrap()),
                );
            }
            if kind == "primary key" {
                table.primary_key = Some(pbps_model::PrimaryKey {
                    name: Some(name.into()),
                    columns: vec!["n".into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                });
            } else if kind == "unique constraint" {
                table.unique.insert(
                    name.into(),
                    pbps_model::UniqueConstraint {
                        columns: vec!["m".into()],
                        storage_parameters: Default::default(),
                        filegroup: None,
                    },
                );
            } else if kind == "foreign key" {
                table.foreign_keys.insert(
                    name.into(),
                    pbps_model::ForeignKey {
                        columns: vec!["m".into()],
                        references_table: "app.other".parse().unwrap(),
                        references_columns: vec!["id".into()],
                        on_delete: Default::default(),
                        on_update: Default::default(),
                    },
                );
            } else {
                table.checks.insert(
                    name.into(),
                    pbps_model::CheckConstraint {
                        expression: "n > 0".into(),
                    },
                );
            }
            table_structure(&table, &Default::default())
                .iter()
                .any(|e| {
                    let said = e.to_string();
                    said.contains(&format!("{kind} `{name}`"))
                        && said.contains("keeps for the temporary CHECK")
                })
        };
        for kind in [
            "primary key",
            "unique constraint",
            "foreign key",
            "check constraint",
        ] {
            assert!(refused(kind, "pbps_attach_t_01"), "{kind}");
            assert!(refused(kind, "pbps_attach_"), "{kind}");
            // Negative: the prefix elsewhere in the name, or spelled
            // otherwise, is another name to the engine, and never one pbps
            // writes.
            for name in [
                "ck_pbps_attach_t",
                "PBPS_ATTACH_t",
                "pbps_attach",
                "pbps_ck",
            ] {
                assert!(!refused(kind, name), "{kind} {name}");
            }
        }
    }

    /// A table with a `jsonb` and an `integer` column, and one index over the
    /// keys given, each `(column, opclass, descending)`.
    fn indexed(method: IndexMethod, keys: &[(&str, Option<&str>, bool)]) -> Table {
        let mut table = Table::default();
        table.columns.insert(
            "body".into(),
            pbps_model::Column::new("jsonb".parse().unwrap()),
        );
        table.columns.insert(
            "n".into(),
            pbps_model::Column::new("integer".parse().unwrap()),
        );
        for (name, ty) in [("tsv", "tsvector"), ("q", "tsquery"), ("t", "text")] {
            table
                .columns
                .insert(name.into(), pbps_model::Column::new(ty.parse().unwrap()));
        }
        table.indexes.insert(
            "ix".into(),
            Index {
                columns: keys
                    .iter()
                    .map(|(name, class, descending)| pbps_model::IndexColumn {
                        key: pbps_model::IndexKey::Column((*name).into()),
                        descending: *descending,
                        opclass: class.map(|c| c.parse().unwrap()),
                        collation: None,
                        opclass_parameters: Default::default(),
                    })
                    .collect(),
                include: Vec::new(),
                unique: false,
                filter: None,
                method,
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        table
    }

    /// The public entry every declaration takes, a partition's included.
    fn entry(table: &Table) -> Vec<String> {
        use pbps_dialect::Dialect;
        crate::Postgres::new()
            .validate_table(&"public.t".parse().unwrap(), table)
            .into_iter()
            .map(|e| e.to_string())
            .collect()
    }

    fn structure(table: &Table) -> Vec<String> {
        table_structure(table, &Default::default())
            .into_iter()
            .map(|e| e.to_string())
            .collect()
    }

    /// A table with one column of each type the GiST and collation rules look
    /// at, and one index of `method` over `keys`, each `(column or expression,
    /// opclass, collation)`.
    fn gist_table(method: IndexMethod, keys: &[(&str, Option<&str>, Option<&str>)]) -> Table {
        let mut table = Table::default();
        for (name, ty) in [
            ("ip", "inet"),
            ("net", "cidr"),
            ("doc", "tsvector"),
            ("q", "tsquery"),
            ("n", "integer"),
            ("body", "text"),
            ("tags", "text[]"),
            ("vtags", "varchar(5)[]"),
            ("ctags", "char(3)[]"),
            ("nums", "integer[]"),
        ] {
            table
                .columns
                .insert(name.into(), pbps_model::Column::new(ty.parse().unwrap()));
        }
        table.indexes.insert(
            "ix".into(),
            Index {
                columns: keys
                    .iter()
                    .map(|(key, class, collation)| pbps_model::IndexColumn {
                        key: if table.columns.contains_key(*key) {
                            pbps_model::IndexKey::Column((*key).into())
                        } else {
                            pbps_model::IndexKey::Expression((*key).to_owned())
                        },
                        descending: false,
                        opclass: class.map(|c| c.parse().unwrap()),
                        collation: collation.map(str::to_owned),
                        opclass_parameters: Default::default(),
                    })
                    .collect(),
                include: Vec::new(),
                unique: false,
                filter: None,
                method,
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        table
    }

    /// GiST over the column types it is held over, each under the class the
    /// engine needs, and over any expression (DEC-2448.2; measured: `inet` and
    /// `cidr` have no default class, `tsvector` and `tsquery` do).
    #[test]
    fn a_gist_key_is_a_held_column_type_under_its_class_or_an_expression() {
        use IndexMethod::Gist;
        for keys in [
            vec![("doc", None, None)],
            vec![("q", None, None)],
            vec![("ip", Some("inet_ops"), None)],
            vec![("net", Some("pg_catalog.inet_ops"), None)],
            vec![("int4range(n, n + 1)", None, None)],
            vec![("int4range(n, n + 1)", None, None), ("doc", None, None)],
        ] {
            assert!(structure(&gist_table(Gist, &keys)).is_empty(), "{keys:?}");
        }
    }

    /// Negative: a column of any other type, `inet` without its class, a class
    /// on a type with a default, the default spelled out, and a class of
    /// another schema are each refused by name, the first with the advice to
    /// index an expression.
    #[test]
    fn a_gist_key_the_engine_has_no_class_for_is_refused_by_name() {
        use IndexMethod::Gist;
        let said = |keys: &[(&str, Option<&str>, Option<&str>)]| {
            structure(&gist_table(Gist, keys)).join("\n")
        };
        let int = said(&[("n", None, None)]);
        assert!(
            int.contains("`opclass: SCHEMA.gist_int4_ops`") && !int.contains("index an expression"),
            "{int}"
        );
        assert!(said(&[("tags", None, None)]).contains("index an expression"));
        let bare = said(&[("ip", None, None)]);
        assert!(bare.contains("needs the class `inet_ops`"), "{bare}");
        let on_default = said(&[("doc", Some("inet_ops"), None)]);
        assert!(on_default.contains("leave the class out"), "{on_default}");
        let spelled = said(&[("int4range(n, n)", Some("range_ops"), None)]);
        assert!(spelled.contains("`range_ops`"), "{spelled}");
        // A class of a schema is a package's to prove at plan (DEC-2447.14), so the
        // gate that names the engine's classes does not answer for it.
        assert_eq!(said(&[("ip", Some("ext.inet_ops"), None)]), "");
        // GiST is never unique, ordered, or INCLUDEs an expression's payload.
        let mut unique = gist_table(Gist, &[("doc", None, None)]);
        unique.indexes.get_mut("ix").unwrap().unique = true;
        assert!(structure(&unique).join("\n").contains("cannot be unique"));
        let mut desc = gist_table(Gist, &[("doc", None, None)]);
        desc.indexes.get_mut("ix").unwrap().columns[0].descending = true;
        assert!(structure(&desc).join("\n").contains("has no order"));
    }

    /// BRIN over every column type the engine gives a default class (the minmax
    /// ones, and inclusion for `inet`/`cidr`) and over any expression, with
    /// several keys, a predicate and either option (DEC-2449.1; measured on
    /// 16.15 and 18.6).
    #[test]
    fn a_brin_key_is_a_type_with_a_default_class_or_an_expression() {
        use IndexMethod::Brin;
        for keys in [
            vec![("n", None, None)],
            vec![("body", None, None)],
            vec![("ip", None, None)],
            vec![("net", None, None)],
            vec![("n", None, None), ("body", None, None)],
            // An expression over a type with no BRIN class is the advised way.
            vec![("(doc::text)", None, None)],
            vec![("int4range(n, n + 1)", None, None)],
        ] {
            assert!(structure(&gist_table(Brin, &keys)).is_empty(), "{keys:?}");
        }
        let mut filtered = gist_table(Brin, &[("n", None, None)]);
        let ix = filtered.indexes.get_mut("ix").unwrap();
        ix.filter = Some("n > 0".into());
        ix.storage_parameters = [
            ("pages_per_range".to_owned(), "16".to_owned()),
            ("autosummarize".to_owned(), "true".to_owned()),
        ]
        .into();
        assert!(structure(&filtered).is_empty());
    }

    /// BRIN holds the engine's minmax-multi and Bloom class of each key's own
    /// input type, over a column or an expression, with that family's options in
    /// their canonical spelling, and nothing else takes options (DEC-2449.2).
    #[test]
    fn a_brin_key_holds_its_types_multi_and_bloom_classes_with_their_options() {
        use IndexMethod::Brin;
        for (column, class) in [
            ("n", "int4_minmax_multi_ops"),
            ("n", "pg_catalog.int4_bloom_ops"),
            ("body", "text_bloom_ops"),
            ("ip", "inet_minmax_ops"),
            ("ip", "inet_minmax_multi_ops"),
            ("net", "inet_bloom_ops"),
            // An expression's type is the engine's: any held class is let through.
            ("n + 1", "int8_minmax_multi_ops"),
        ] {
            let keys = [(column, Some(class), None)];
            assert!(
                structure(&gist_table(Brin, &keys)).is_empty(),
                "{column} {class}"
            );
        }
        let with = |class: &str, parameters: &[(&str, &str)]| {
            let mut t = gist_table(Brin, &[("n", Some(class), None)]);
            t.indexes.get_mut("ix").unwrap().columns[0].opclass_parameters = parameters
                .iter()
                .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
                .collect();
            structure(&t).join("\n")
        };
        assert_eq!(
            with("int4_minmax_multi_ops", &[("values_per_range", "16")]),
            ""
        );
        assert_eq!(
            with(
                "int4_bloom_ops",
                &[
                    ("false_positive_rate", "0.01"),
                    ("n_distinct_per_range", "-0.1")
                ]
            ),
            ""
        );
        // Negatives: each is refused by the option's or the class's name.
        for (class, parameters, expected) in [
            (
                "int4_minmax_multi_ops",
                vec![("values_per_range", "040")],
                "canonical spelling `32`",
            ),
            (
                "int4_minmax_multi_ops",
                vec![("values_per_range", "7")],
                "outside 8 to 256",
            ),
            (
                "int4_minmax_multi_ops",
                vec![("false_positive_rate", "0.01")],
                "takes `values_per_range`",
            ),
            (
                "int4_bloom_ops",
                vec![("values_per_range", "16")],
                "takes `n_distinct_per_range`",
            ),
            (
                "int8_bloom_ops",
                vec![("false_positive_rate", "0.01")],
                "over `integer` here takes",
            ),
        ] {
            let found = with(class, &parameters);
            assert!(found.contains(expected), "{class} {parameters:?}: {found}");
        }
        let mut orphan = gist_table(Brin, &[("n", None, None)]);
        orphan.indexes.get_mut("ix").unwrap().columns[0]
            .opclass_parameters
            .insert("values_per_range".into(), "16".into());
        assert!(structure(&orphan).join("\n").contains("no operator class"));
        // B-tree has no family: an option on its (spelled-out) class is refused.
        let mut btree = gist_table(IndexMethod::Btree, &[("n", Some("int4_bloom_ops"), None)]);
        btree.indexes.get_mut("ix").unwrap().columns[0]
            .opclass_parameters
            .insert("false_positive_rate".into(), "0.01".into());
        assert!(!structure(&btree).is_empty());
    }

    /// Negative: BRIN is never unique, ordered or `INCLUDE`d; a column the
    /// engine has no class for (`tsvector`, an array, a user type) is refused with
    /// the advice to index an expression; the type's own default class is
    /// "leave it out"; minmax-multi and Bloom are named as the next part; a
    /// collation and a class of another schema are refused by name.
    #[test]
    fn a_brin_index_the_engine_or_this_part_does_not_hold_is_refused_by_name() {
        use IndexMethod::Brin;
        let said = |keys: &[(&str, Option<&str>, Option<&str>)]| {
            structure(&gist_table(Brin, keys)).join("\n")
        };
        for column in ["doc", "tags", "nums"] {
            let found = said(&[(column, None, None)]);
            assert!(
                found.contains("index an expression") && found.contains("(flag::integer)"),
                "{column}: {found}"
            );
        }
        let mut user = gist_table(Brin, &[("n", None, None)]);
        user.columns.insert(
            "mood".into(),
            pbps_model::Column::new("app.mood".parse().unwrap()),
        );
        user.indexes.get_mut("ix").unwrap().columns = vec![pbps_model::IndexColumn::column("mood")];
        assert!(structure(&user).join("\n").contains("index an expression"));
        let spelled = said(&[("n", Some("int4_minmax_ops"), None)]);
        assert!(
            spelled.contains("leave the class out") && !spelled.contains("B-tree"),
            "{spelled}"
        );
        // The engine's class of another type, and of none: named, with the type's own.
        for class in [
            "int8_bloom_ops",
            "text_bloom_ops",
            "range_inclusion_ops",
            "nope_ops",
        ] {
            let wrong = said(&[("n", Some(class), None)]);
            assert!(
                wrong.contains("over `integer` here takes `int4_minmax_multi_ops`"),
                "{class}: {wrong}"
            );
        }
        // An expression's type is the engine's to bind, so a class that is no
        // BRIN class of this model is named, and the default is "leave it out".
        let expression = said(&[("int4range(n, n)", Some("range_inclusion_ops"), None)]);
        assert!(
            expression.contains("not an engine class of BRIN that this model holds"),
            "{expression}"
        );
        let expression = said(&[("n + 1", Some("int4_minmax_ops"), None)]);
        assert!(
            expression.contains("is BRIN's default") && expression.contains("leave the class out"),
            "{expression}"
        );
        let outside = said(&[("n", Some("ext.int4_minmax_ops"), None)]);
        assert!(
            outside.contains("a schema owns") || outside.contains("leave the class out"),
            "{outside}"
        );
        assert!(said(&[("body", None, Some("C"))]).contains("a BRIN index has no collation"));
        let mut unique = gist_table(Brin, &[("n", None, None)]);
        unique.indexes.get_mut("ix").unwrap().unique = true;
        assert!(structure(&unique).join("\n").contains("cannot be unique"));
        let mut include = gist_table(Brin, &[("n", None, None)]);
        include.indexes.get_mut("ix").unwrap().include = vec!["body".into()];
        assert!(structure(&include).join("\n").contains("cannot include"));
        let mut desc = gist_table(Brin, &[("n", None, None)]);
        desc.indexes.get_mut("ix").unwrap().columns[0].descending = true;
        assert!(structure(&desc).join("\n").contains("has no order"));
        // Negative control for the message change: the B-tree keeps its words.
        let btree = structure(&gist_table(
            IndexMethod::Btree,
            &[("n", Some("int4_ops"), None)],
        ));
        assert!(
            btree.join("\n").contains("a B-tree index here"),
            "{btree:?}"
        );
    }

    /// A SQL Server filegroup is refused on every object that can carry one,
    /// by name of the field: PostgreSQL's counterpart is a tablespace, which
    /// the model does not hold, so no plan could honour it (#2813).
    #[test]
    fn a_sql_server_filegroup_is_refused_on_a_table_a_key_and_an_index() {
        use pbps_model::Filegroup;
        let fg = || Some(Filegroup::new("fgx"));
        let base = || {
            let mut t = gist_table(IndexMethod::Btree, &[("body", None, None)]);
            t.primary_key = Some(pbps_model::PrimaryKey {
                name: None,
                columns: vec!["body".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            });
            t
        };
        assert!(!structure(&base()).join("\n").contains("filegroup"));
        let mut on_table = base();
        on_table.filegroup = fg();
        let mut on_key = base();
        on_key.primary_key.as_mut().unwrap().filegroup = fg();
        let mut on_index = base();
        on_index
            .indexes
            .values_mut()
            .for_each(|i| i.filegroup = fg());
        for (what, table) in [("table", on_table), ("key", on_key), ("index", on_index)] {
            let said = structure(&table).join("\n");
            assert!(
                said.contains("`filegroup` is a SQL Server placement"),
                "{what}: {said}"
            );
        }
    }

    /// A column key may be collated by a `pg_catalog` collation on a column the
    /// engine can collate; every other case is refused by name (DEC-2448.2;
    /// measured on 16.15 and 18.6: `COLLATE` on `integer`, `inet`, `int4range`
    /// is "collations are not supported by type ...").
    #[test]
    fn a_key_collation_is_held_for_a_collatable_column_key_only() {
        use IndexMethod::{Btree, Gin, Gist};
        let said = |m, keys: &[(&str, Option<&str>, Option<&str>)]| {
            structure(&gist_table(m, keys)).join("\n")
        };
        assert!(said(Btree, &[("body", None, Some("C"))]).is_empty());
        let int = said(Btree, &[("n", None, Some("C"))]);
        assert!(int.contains("has no collation"), "{int}");
        let ip = said(Gist, &[("ip", Some("inet_ops"), Some("C"))]);
        assert!(
            ip.contains("`inet`") && ip.contains("has no collation"),
            "{ip}"
        );
        // An array is collatable by its element (measured: `text[]`,
        // `varchar[]` and `char[]` build under `COLLATE "C"`, `int[]` is 42804).
        for column in ["tags", "vtags", "ctags"] {
            assert!(
                said(Btree, &[(column, None, Some("C"))]).is_empty(),
                "{column}"
            );
        }
        // Still refused for GiST: `text[]` has no GiST class, whatever its
        // collation, and the advice is the existing one.
        let gist = said(Gist, &[("tags", None, Some("C"))]);
        assert!(gist.contains("index an expression"), "{gist}");
        let array = said(Btree, &[("nums", None, Some("C"))]);
        assert!(
            array.contains("has no collation") && array.contains("`integer`"),
            "{array}"
        );
        let expression = said(Btree, &[("lower(body)", None, Some("C"))]);
        assert!(expression.contains("column key only"), "{expression}");
        let default = said(Btree, &[("body", None, Some("default"))]);
        assert!(default.contains("leave the collation out"), "{default}");
        let schema = said(Btree, &[("body", None, Some("other.mine"))]);
        assert!(
            schema.contains("not the name of a `pg_catalog`"),
            "{schema}"
        );
        let gin = said(Gin, &[("body", None, Some("C"))]);
        assert!(gin.contains("has no collation"), "{gin}");
    }

    /// GIN over `jsonb` is accepted with its default class or
    /// `jsonb_path_ops`, filtered or not; everything the engine refuses for
    /// GIN, or this model would read back as a limitation, is refused before
    /// it is applied (DEC-1169.1).
    #[test]
    fn a_gin_index_is_held_to_jsonb_and_to_what_the_engine_accepts() {
        use IndexMethod::Gin;
        assert!(structure(&indexed(Gin, &[("body", None, false)])).is_empty());
        assert!(structure(&indexed(Gin, &[("body", Some("jsonb_path_ops"), false)])).is_empty());
        let mut filtered = indexed(Gin, &[("body", None, false)]);
        filtered.indexes.get_mut("ix").unwrap().filter = Some("n > 0".into());
        assert!(structure(&filtered).is_empty());

        let refused = |table: Table, expected: &str| {
            let found = structure(&table);
            assert!(
                found.iter().any(|m| m.contains(expected)),
                "expected `{expected}` in {found:?}"
            );
        };
        refused(indexed(Gin, &[("q", None, false)]), "only over `jsonb`");
        refused(indexed(Gin, &[("body", None, true)]), "has no order");
        refused(
            indexed(Gin, &[("body", Some("jsonb_ops"), false)]),
            "leave the class out",
        );
        refused(
            indexed(Gin, &[("body", Some("gin_trgm_ops"), false)]),
            "takes `jsonb_path_ops`",
        );
        let mut unique = indexed(Gin, &[("body", None, false)]);
        unique.indexes.get_mut("ix").unwrap().unique = true;
        refused(unique, "cannot be unique");
        let mut include = indexed(Gin, &[("body", None, false)]);
        include.indexes.get_mut("ix").unwrap().include = vec!["n".into()];
        refused(include, "cannot include");
    }

    /// An expression key is held on a B-tree, and refused on GIN, empty, or
    /// with a class; an index of expression keys alone names no column and
    /// is not "empty" (DEC-1169.2).
    #[test]
    fn an_expression_key_is_held_to_a_btree_and_to_being_an_expression() {
        let with_key = |method: IndexMethod, text: &str, class: Option<&str>| {
            let mut table = indexed(method, &[("body", None, false)]);
            table.indexes.get_mut("ix").unwrap().columns = vec![pbps_model::IndexColumn {
                key: pbps_model::IndexKey::Expression(text.into()),
                descending: false,
                opclass: class.map(|c| c.parse().unwrap()),
                collation: None,
                opclass_parameters: Default::default(),
            }];
            structure(&table)
        };
        assert!(with_key(IndexMethod::Btree, "lower(body::text)", None).is_empty());
        let refused = |found: Vec<String>, expected: &str| {
            assert!(
                found.iter().any(|m| m.contains(expected)),
                "expected `{expected}` in {found:?}"
            );
        };
        refused(
            with_key(IndexMethod::Gin, "body", None),
            "over the expression",
        );
        refused(
            with_key(IndexMethod::Btree, " -- nothing", None),
            "empty key expression",
        );
        // A non-breaking space is an identifier to this engine, not blank
        // (DECISIONS 504): not refused as empty.
        let nbsp = with_key(IndexMethod::Btree, "\u{a0}", None);
        assert!(
            !nbsp.iter().any(|m| m.contains("empty key expression")),
            "{nbsp:?}"
        );
        refused(
            with_key(
                IndexMethod::Btree,
                "lower(body::text)",
                Some("text_pattern_ops"),
            ),
            "operator class",
        );
    }

    /// A B-tree takes no operator class here, and a class that looks like a
    /// misspelt direction says so (DEC-1169.1); without one it is unchanged.
    #[test]
    fn a_btree_index_takes_no_operator_class() {
        assert!(structure(&indexed(IndexMethod::Btree, &[("n", None, true)])).is_empty());
        let found = structure(&indexed(IndexMethod::Btree, &[("n", Some("dsc"), false)]));
        assert!(
            found
                .iter()
                .any(|m| m.contains("operator class `dsc`") && m.contains("`asc` or `desc`")),
            "{found:?}"
        );
    }

    /// A class a schema owns is parsed by the loader and held here for a method
    /// that takes a package's classes, whose pin proves what it is (DEC-2447.14);
    /// a method that holds none refuses it by name. The engine's own spelling
    /// `pg_catalog.x` is the bare class and gets the bare class's verdict
    /// (DEC-2448.1).
    #[test]
    fn a_class_a_schema_owns_is_held_where_a_package_can_provide_it_and_pg_catalog_is_not_one() {
        let refused = |table: Table, expected: &[&str]| {
            let found = structure(&table);
            assert!(
                found.iter().any(|m| expected.iter().all(|e| m.contains(e))),
                "expected {expected:?} in {found:?}"
            );
        };
        // Held on a B-tree and on GIN, on a `text` column the method's own gate
        // would refuse: the pin proves the class, not the column's type.
        for method in [IndexMethod::Btree, IndexMethod::Gin, IndexMethod::Gist] {
            assert!(
                structure(&indexed(
                    method,
                    &[("body", Some("ext.gin_trgm_ops"), false)]
                ))
                .is_empty(),
                "{method:?}"
            );
        }
        // Negative: BRIN holds no class a package provides.
        refused(
            indexed(IndexMethod::Brin, &[("n", Some("ext.int4_ops"), false)]),
            &["`ext.int4_ops`", "a schema owns", "no package provides one"],
        );
        // The same name in `pg_catalog` is the bare class, and held.
        assert!(
            structure(&indexed(
                IndexMethod::Gin,
                &[("body", Some("pg_catalog.jsonb_path_ops"), false)]
            ))
            .is_empty()
        );
        // Negative: the bare btree class stays refused, with its own wording, and
        // the gates stay for a key that names no package class.
        refused(
            indexed(
                IndexMethod::Btree,
                &[("n", Some("pg_catalog.int4_ops"), false)],
            ),
            &["takes only its type's default class"],
        );
        refused(
            indexed(IndexMethod::Gin, &[("q", None, false)]),
            &["only over `jsonb` or `tsvector` columns"],
        );
    }

    /// A bare key whose default class is a package's is told the class to write,
    /// qualified where the project declares the package, and a package's own type
    /// is the package's only in the package's schema (DEC-2448.10). Negatives: the
    /// class written is accepted; a type with an engine default, a bare B-tree key
    /// and a key naming some other class are judged as they were.
    #[test]
    fn a_bare_key_on_a_packages_default_is_told_the_class_to_write() {
        use IndexMethod::{Btree, Gin, Gist};
        let package = |schema: &str| pbps_model::Extension {
            schema: schema.into(),
            version: "1".into(),
        };
        let mut declared = pbps_model::Schema::default();
        for name in ["btree_gist", "btree_gin", "intarray"] {
            declared.extensions.insert(name.into(), package("ext"));
        }
        for name in ["hstore", "ltree", "cube", "seg"] {
            declared.extensions.insert(name.into(), package("pkg"));
        }
        declared.types.insert(
            "app.mood".parse().unwrap(),
            pbps_model::ManagedType::Enum {
                values: vec!["ok".into()],
            },
        );
        let said = |method, ty: &str, class: Option<&str>, declared: &pbps_model::Schema| {
            let mut table = Table::default();
            table
                .columns
                .insert("k".into(), pbps_model::Column::new(ty.parse().unwrap()));
            table.indexes.insert(
                "ix".into(),
                Index {
                    columns: vec![pbps_model::IndexColumn {
                        key: pbps_model::IndexKey::Column("k".into()),
                        descending: false,
                        opclass: class.map(|c| c.parse().unwrap()),
                        collation: None,
                        opclass_parameters: Default::default(),
                    }],
                    include: Vec::new(),
                    unique: false,
                    filter: None,
                    method,
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
            );
            table_structure(&table, declared)
                .into_iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        };
        for (method, ty, written) in [
            (Gist, "integer", "ext.gist_int4_ops"),
            (Gist, "varchar(5)", "ext.gist_text_ops"),
            (Gist, "timestamptz", "ext.gist_timestamptz_ops"),
            (Gist, "app.mood", "ext.gist_enum_ops"),
            (Gist, "integer[]", "ext.gist__int_ops"),
            (Gin, "integer", "ext.int4_ops"),
            (Gin, "text", "ext.text_ops"),
            (Gist, "pkg.hstore", "pkg.gist_hstore_ops"),
            (Gin, "pkg.hstore", "pkg.gin_hstore_ops"),
            (Gist, "pkg.ltree", "pkg.gist_ltree_ops"),
            (Gist, "pkg.ltree[]", "pkg.gist__ltree_ops"),
            (Gist, "pkg.cube", "pkg.gist_cube_ops"),
            (Gist, "pkg.seg", "pkg.gist_seg_ops"),
        ] {
            let bare = said(method, ty, None, &declared);
            assert!(
                bare.contains(&format!("`opclass: {written}`")),
                "{method:?} {ty}: {bare}"
            );
            assert_eq!(
                said(method, ty, Some(written), &declared),
                "",
                "{method:?} {ty}"
            );
        }
        let undeclared = said(Gist, "integer", None, &Default::default());
        assert!(
            undeclared.contains("pull --extension btree_gist")
                && undeclared.contains("`opclass: SCHEMA.gist_int4_ops`"),
            "{undeclared}"
        );
        // A user's type that shares a package type's name is not the package's.
        for ty in ["app.hstore", "app.cube"] {
            let other = said(Gist, ty, None, &declared);
            assert!(
                !other.contains("_ops`") && other.contains("index an expression"),
                "{ty}: {other}"
            );
        }
        // An engine default is left out, and a type nothing has a default for is
        // refused as it was: `array_ops` is the engine's, which this model does not
        // hold.
        assert_eq!(said(Gin, "jsonb", None, &declared), "");
        let array = said(Gin, "integer[]", None, &declared);
        assert!(array.contains("only over"), "{array}");
        assert_eq!(said(Btree, "integer", None, &declared), "");
        let wrong = said(Gist, "integer", Some("gist_int4_ops"), &declared);
        assert!(wrong.contains("index an expression"), "{wrong}");
    }

    /// GIN over `tsvector` is the ordinary full-text index: held under its default
    /// class, which a declaration leaves out; naming it is refused as `jsonb_ops` is,
    /// and everything the engine refuses for GIN stays refused. A btree over a
    /// `tsvector`, GIN over a type with no GIN class and an expression are as before
    /// (DEC-1984.1).
    #[test]
    fn a_gin_index_over_a_tsvector_is_held_under_its_default_class() {
        use IndexMethod::{Btree, Gin};
        assert!(structure(&indexed(Gin, &[("tsv", None, false)])).is_empty());
        let mut filtered = indexed(Gin, &[("tsv", None, false)]);
        filtered.indexes.get_mut("ix").unwrap().filter = Some("n > 0".into());
        assert!(structure(&filtered).is_empty());
        // A jsonb one is as it was.
        assert!(structure(&indexed(Gin, &[("body", None, false)])).is_empty());
        let refused = |table: Table, expected: &[&str]| {
            let found = structure(&table);
            for part in expected {
                assert!(
                    found.iter().any(|m| m.contains(part)),
                    "expected `{part}` in {found:?}"
                );
            }
            assert!(!found.is_empty(), "{expected:?}");
        };
        // Naming the default is refused, with the message `jsonb_ops` gets.
        let named = structure(&indexed(Gin, &[("tsv", Some("tsvector_ops"), false)]));
        let jsonb = structure(&indexed(Gin, &[("body", Some("jsonb_ops"), false)]));
        assert!(
            named
                .iter()
                .any(|m| m.contains("is GIN's default for `tsvector`; leave the class out")),
            "{named:?}"
        );
        assert!(
            jsonb
                .iter()
                .any(|m| m.contains("is GIN's default for `jsonb`; leave the class out")),
            "{jsonb:?}"
        );
        refused(
            indexed(Gin, &[("tsv", Some("pg_catalog.tsvector_ops"), false)]),
            &["leave the class out"],
        );
        // Another type's class is no class of a tsvector.
        refused(
            indexed(Gin, &[("tsv", Some("jsonb_path_ops"), false)]),
            &["takes only its default `tsvector_ops`"],
        );
        // What stays refused on this index, as on a jsonb one.
        refused(indexed(Gin, &[("tsv", None, true)]), &["has no order"]);
        let mut unique = indexed(Gin, &[("tsv", None, false)]);
        unique.indexes.get_mut("ix").unwrap().unique = true;
        refused(unique, &["cannot be unique"]);
        let mut include = indexed(Gin, &[("tsv", None, false)]);
        include.indexes.get_mut("ix").unwrap().include = vec!["n".into()];
        refused(include, &["cannot include"]);
        // A type GIN has no class for, and the names of the held ones. One a package
        // has a default for is told that class instead (DEC-2448.10).
        refused(
            indexed(Gin, &[("q", None, false)]),
            &["only over `jsonb` or `tsvector` columns"],
        );
        for (column, class) in [("t", "text_ops"), ("n", "int4_ops")] {
            refused(indexed(Gin, &[(column, None, false)]), &[class]);
        }
        // A btree over a tsvector is unchanged: held, under its default class.
        assert!(structure(&indexed(Btree, &[("tsv", None, false)])).is_empty());
        refused(
            indexed(Btree, &[("tsv", Some("tsvector_ops"), false)]),
            &["takes only its type's default class"],
        );
    }

    /// A GIN expression key is declarable exactly where the pull reads it back: under
    /// a class a package provides. Under no class, or the engine's, it is refused as
    /// before (DEC-2447.14).
    #[test]
    fn a_gin_expression_key_is_declarable_only_under_a_package_class() {
        let expression = |class: Option<&str>| {
            let mut table = indexed(IndexMethod::Gin, &[("body", class, false)]);
            let ix = table.indexes.get_mut("ix").unwrap();
            ix.columns[0].key = pbps_model::IndexKey::Expression("lower(body::text)".into());
            table
        };
        assert!(structure(&expression(Some("ext.gin_trgm_ops"))).is_empty());
        for class in [None, Some("pg_catalog.jsonb_path_ops")] {
            let found = structure(&expression(class)).join("\n");
            assert!(found.contains("over the expression"), "{class:?}: {found}");
        }
    }

    /// A qualified class is held only where the project declares a package in
    /// its schema, and an exclusion's qualified operator likewise (DEC-2447.14).
    #[test]
    fn a_qualified_class_or_operator_needs_a_package_declared_in_its_schema() {
        let name: pbps_model::TableName = "app.docs".parse().unwrap();
        let mut table = indexed(
            IndexMethod::Gin,
            &[("body", Some("ext.gin_trgm_ops"), false)],
        );
        let with = |schema: &str| {
            let mut s = pbps_model::Schema::default();
            s.extensions.insert(
                "pg_trgm".into(),
                pbps_model::Extension {
                    schema: schema.into(),
                    version: "1.6".into(),
                },
            );
            s
        };
        assert!(provider_classes(&name, &table, &with("ext")).is_empty());
        let found = provider_classes(&name, &table, &with("other"));
        assert!(
            found
                .iter()
                .any(|m| m.to_string().contains("declares no extension in schema")),
            "{found:?}"
        );
        assert_eq!(
            provider_classes(&name, &table, &pbps_model::Schema::default()).len(),
            1
        );
        // The engine's own class asks nothing of a package.
        table = indexed(
            IndexMethod::Gin,
            &[("body", Some("pg_catalog.jsonb_path_ops"), false)],
        );
        assert!(provider_classes(&name, &table, &pbps_model::Schema::default()).is_empty());
        // An exclusion over `ext.%` needs the same.
        let mut table = Table::default();
        table.exclude.insert(
            "ex".into(),
            pbps_model::ExclusionConstraint {
                method: IndexMethod::Gist,
                keys: vec![pbps_model::ExclusionKey {
                    key: pbps_model::IndexColumn {
                        key: pbps_model::IndexKey::Column("body".into()),
                        descending: false,
                        opclass: None,
                        collation: None,
                        opclass_parameters: Default::default(),
                    },
                    operator: "ext.%".parse().unwrap(),
                }],
                include: Vec::new(),
                filter: None,
                storage_parameters: Default::default(),
                timing: Default::default(),
            },
        );
        assert!(provider_classes(&name, &table, &with("ext")).is_empty());
        assert_eq!(
            provider_classes(&name, &table, &pbps_model::Schema::default()).len(),
            1
        );
    }

    /// The declaration this file exists to accept. Every rule below refuses
    /// something; a file with only refusing tests cannot tell "correct" from
    /// "refuses everything".
    #[test]
    fn a_role_that_can_reach_what_it_is_granted_has_nothing_wrong_with_it() {
        let role = granting(&[
            ("schema::app", &[Permission::Usage]),
            (
                "app.customer",
                &[Permission::Select, Permission::Insert, Permission::Maintain],
            ),
            ("app.recent", &[Permission::Select]),
            ("app.f(integer)", &[Permission::Execute]),
            ("app.archive(integer)", &[Permission::Execute]),
            ("app.solo(integer)", &[Permission::Execute]),
        ]);
        let problems = messages("app_reader", &role);
        assert!(problems.is_empty(), "{problems:?}");
    }

    /// Relations and routines are two namespaces on this engine and a name may
    /// be in both. **Measured on 18.6**: with a table `co.f` and a function
    /// `co.f(integer)` in place, `GRANT SELECT ON TABLE co.f` reaches the
    /// table and `GRANT EXECUTE ON ROUTINE co.f` reaches the routine. Which
    /// one a bare target means is read off the permissions — the same answer
    /// [`crate::emit`] writes into the statement — so calling it a table
    /// whenever a table of that name exists refused a grant this engine runs.
    #[test]
    fn a_bare_name_in_both_namespaces_is_read_off_the_permissions() {
        let both = |permissions: &[Permission]| {
            granting(&[
                ("schema::app", &[Permission::Usage]),
                ("app.both", permissions),
            ])
        };
        // A table word on the bare name is the table's, and there is nothing
        // wrong with it.
        let problems = messages("app_reader", &both(&[Permission::Select]));
        assert!(problems.is_empty(), "{problems:?}");
        // `execute` chooses the other namespace, and there the bare name is
        // not an identity at all: refused with the signature `pull` will
        // write. The message is the routine's, not `execute does not apply to
        // a table`.
        let problems = messages("app_reader", &both(&[Permission::Execute]));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("app.both(integer)"), "{}", problems[0]);
        // And a mixed set is the routine's too — `execute` is what chooses
        // the namespace — so it is refused as one bare routine target rather
        // than reported as `truncate does not apply to a function`: the
        // spelling is what is wrong with it, and the kind check never runs.
        let problems = messages(
            "app_reader",
            &both(&[Permission::Execute, Permission::Truncate]),
        );
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("app.both(integer)"), "{}", problems[0]);
    }

    /// A schema the pull does not read is a schema a declaration may not name.
    ///
    /// The engine takes the grant — measured, `GRANT USAGE ON SCHEMA
    /// information_schema TO r` runs — and the reader leaves those schemas out
    /// because they are the engine's own. The grant would come back as absent,
    /// the apply's own read-back would refuse it, and every plan after it would
    /// propose the same `GRANT` again.
    #[test]
    fn a_schema_the_pull_does_not_read_is_refused_as_a_target() {
        for target in [
            "schema::information_schema",
            "schema::pg_catalog",
            "schema::pg_toast",
            "information_schema.tables",
        ] {
            let role = granting(&[
                ("schema::app", &[Permission::Usage]),
                (target, &[Permission::Usage]),
            ]);
            let problems = messages("app_reader", &role);
            assert_eq!(problems.len(), 1, "{target}: {problems:?}");
            assert!(
                problems[0].contains("the engine's own"),
                "{target}: {}",
                problems[0]
            );
        }
        // A schema whose name merely starts with `p` is a project's.
        let role = granting(&[("schema::pga", &[Permission::Usage])]);
        assert!(messages("app_reader", &role).is_empty());
    }

    /// The one schema §1 does not apply to. **Measured on 18.6**: a role
    /// holding `SELECT` on `public.pubt` and nothing else reads it, because
    /// `initdb` grants `USAGE` on `public` to PUBLIC in every database
    /// (`nspacl` is `{pg_database_owner=UC/pg_database_owner,=U/pg_database_owner}`).
    /// Requiring the usage line there refused every project whose tables live
    /// where PostgreSQL puts them, and refused the project `pull` writes from
    /// such a database — which no `schema::public: [usage]` grant would appear
    /// in, because PUBLIC is not a role that can be declared.
    #[test]
    fn the_public_schema_needs_no_usage_line_to_be_reachable() {
        let mut schema = declarations();
        schema.tables.insert(
            "public.pubt".parse().expect("a table name parses"),
            Table::default(),
        );
        let mut role = Role::default();
        role.grants.insert(
            "public.pubt".parse().expect("a grant target parses"),
            [Permission::Select].into_iter().collect(),
        );
        let problems: Vec<String> =
            super::role(&pbps_model::RoleName::from("app_reader"), &role, &schema)
                .into_iter()
                .map(|e| e.to_string())
                .collect();
        assert!(problems.is_empty(), "{problems:?}");
        // And a schema that is not `public` still needs it.
        let mut role = Role::default();
        role.grants.insert(
            "app.customer".parse().expect("a grant target parses"),
            [Permission::Select].into_iter().collect(),
        );
        let problems: Vec<String> =
            super::role(&pbps_model::RoleName::from("app_reader"), &role, &schema)
                .into_iter()
                .map(|e| e.to_string())
                .collect();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("`usage`"), "{}", problems[0]);
    }

    /// §1, and it is a refusal because the plan applies cleanly and the role
    /// still cannot read the table: measured, `has_table_privilege` says `t`
    /// while the role's own `SELECT` is `permission denied for schema app`.
    #[test]
    fn a_grant_in_a_schema_the_role_cannot_enter_is_refused_naming_the_line_to_add() {
        let role = granting(&[("app.customer", &[Permission::Select])]);
        let problems = messages("app_reader", &role);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("`usage`"), "{}", problems[0]);
        assert!(
            problems[0].contains("schema::app: [usage]"),
            "{}",
            problems[0]
        );
        assert!(
            problems[0].contains("permission denied for schema app"),
            "{}",
            problems[0]
        );
    }

    /// Issue #272. `$user` is not a schema name here: this engine substitutes
    /// the current role's own schema for it wherever a `search_path` names
    /// it, and every grant this dialect emits sets the path first. The
    /// offline command took the declaration and `plan` stopped on it — the
    /// right answer, one command later than the remedy is.
    ///
    /// # Which spellings are the hazard, measured
    ///
    /// A grant target keeps the quoting it was written with: `$user.t` and
    /// `schema::$user` name the schema `$user`, while `"$user".t` names a
    /// schema whose name *contains* the quote characters. Only the first two
    /// reach the substitution — `quote` renders `$user` as `"$user"`, which
    /// is the token a `search_path` replaces, and renders the quoted name as
    /// `"""$user"""`, which is not. So the bare spellings are refused and the
    /// odd-but-distinct name is left alone, along with every schema that
    /// merely has the word in it.
    #[test]
    fn a_grant_target_in_a_schema_a_path_cannot_name_is_refused() {
        for target in ["schema::$user", "$user.t", "$user.f(integer)"] {
            let role = granting(&[(target, &[Permission::Usage, Permission::Select])]);
            let problems = messages("app_reader", &role);
            assert_eq!(problems.len(), 1, "{target}: {problems:?}");
            assert!(problems[0].contains("$user"), "{target}: {}", problems[0]);
            assert!(
                problems[0].contains("the current role's own schema"),
                "{target}: {}",
                problems[0]
            );
            // One message, not that one plus the kind and permission checks
            // below it: the target is unusable, so there is nothing further
            // to say about it.
            assert!(
                !problems[0].contains("DECISIONS 385"),
                "{target}: {}",
                problems[0]
            );
        }
        // Neither a schema that merely has the word in its name, nor the one
        // whose name holds the quote characters, is the engine's token.
        for target in ["schema::user", "schema::\"$user\""] {
            let role = granting(&[(target, &[Permission::Usage])]);
            let problems = messages("app_reader", &role);
            assert!(
                !problems.iter().any(|m| m.contains("a `search_path` names")),
                "{target}: {problems:?}"
            );
        }
    }

    /// One mistake, one message: a grant with three permissions on a schema
    /// the role cannot enter is one missing `usage`, not three.
    #[test]
    fn the_missing_usage_is_reported_once_per_target_and_not_once_per_permission() {
        let role = granting(&[(
            "app.customer",
            &[Permission::Select, Permission::Insert, Permission::Delete],
        )]);
        assert_eq!(messages("app_reader", &role).len(), 1);
    }

    /// `create` on the schema is not `usage` on it. The two are separate
    /// letters in the ACL (`UC`) and only one of them opens the door.
    #[test]
    fn create_on_the_schema_is_not_the_usage_that_makes_a_grant_reach_anything() {
        let role = granting(&[
            ("schema::app", &[Permission::Create]),
            ("app.customer", &[Permission::Select]),
        ]);
        let problems = messages("app_reader", &role);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("no `usage` on"), "{}", problems[0]);
    }

    /// §2. A `schema::` grant means "present and future" on the other engine
    /// and PostgreSQL has nothing that means it, so the word is refused and
    /// the message says what to write instead.
    #[test]
    fn a_table_permission_on_a_schema_target_is_refused_naming_the_object_grants() {
        let role = granting(&[("schema::app", &[Permission::Usage, Permission::Select])]);
        let problems = messages("app_reader", &role);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("invalid privilege type SELECT for schema"),
            "{}",
            problems[0]
        );
        assert!(
            problems[0].contains("ALL TABLES IN SCHEMA"),
            "{}",
            problems[0]
        );
        assert!(
            problems[0].contains("ALTER DEFAULT PRIVILEGES"),
            "{}",
            problems[0]
        );
        assert!(
            problems[0].contains("schema::app: [usage]"),
            "{}",
            problems[0]
        );
    }

    /// §6. The two words the model holds for the other engine, refused by
    /// name — measured, `GRANT ALTER` is `unrecognized privilege type
    /// "alter"`, before the engine looks at the securable at all.
    #[test]
    fn the_two_words_this_engine_does_not_have_are_refused_by_name() {
        for permission in [Permission::Alter, Permission::ViewDefinition] {
            let role = granting(&[
                ("schema::app", &[Permission::Usage]),
                ("app.customer", &[permission]),
            ]);
            let problems = messages("app_reader", &role);
            assert_eq!(problems.len(), 1, "{permission}: {problems:?}");
            assert!(
                problems[0].contains("is not a permission PostgreSQL has"),
                "{}",
                problems[0]
            );
            assert!(problems[0].contains("SQL Server's"), "{}", problems[0]);
        }
    }

    /// A word this engine lacks is reported once, by name, and not a second
    /// time as a word the kind does not take: two messages about one line
    /// send the user to fix the same thing twice.
    #[test]
    fn a_word_this_engine_lacks_is_not_also_reported_against_the_kind() {
        let role = granting(&[
            ("schema::app", &[Permission::Usage]),
            ("app.f(integer)", &[Permission::Alter]),
        ]);
        assert_eq!(messages("app_reader", &role).len(), 1);
    }

    /// The measured matrix: a table takes no `EXECUTE` and a routine takes
    /// nothing but. The engine refuses each, and it would refuse it on a
    /// database the changes before it had already altered.
    #[test]
    fn a_permission_the_kind_does_not_take_is_refused_before_a_plan_exists() {
        let cases = [
            ("app.customer", Permission::Execute, "a table"),
            ("app.recent", Permission::Execute, "a view"),
            ("app.f(integer)", Permission::Select, "a function"),
            ("app.archive(integer)", Permission::Truncate, "a procedure"),
            ("app.solo(integer)", Permission::Usage, "a function"),
        ];
        for (target, permission, article) in cases {
            let role = granting(&[
                ("schema::app", &[Permission::Usage]),
                (target, &[permission]),
            ]);
            let problems = messages("app_reader", &role);
            assert_eq!(problems.len(), 1, "{target}: {problems:?}");
            assert!(problems[0].contains(article), "{}", problems[0]);
            assert!(problems[0].contains("does not apply to"), "{}", problems[0]);
        }
    }

    /// A routine target is checked against `EXECUTE` even where the routine is
    /// named by signature, which is the path that does not go through
    /// `target_kind`.
    #[test]
    fn a_signature_target_takes_execute_and_nothing_else() {
        let role = granting(&[
            ("schema::app", &[Permission::Usage]),
            ("app.f(text)", &[Permission::Select]),
        ]);
        let problems = messages("app_reader", &role);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("a function"), "{}", problems[0]);
    }

    /// ADR-0009 §1 again, and the case the engine itself accepts: with one
    /// overload `GRANT EXECUTE ON ROUTINE app.solo` runs. The plan still never
    /// converges — `pull` has only `pg_proc` to read a routine grant out of,
    /// so it comes back as `app.solo(integer)` every time, differs from a
    /// declaration spelling it `app.solo`, and every plan revokes the
    /// signature and grants the bare name again.
    ///
    /// The mirror image is refused on the other engine, where nothing
    /// overloads and the signature is the spelling its catalog cannot produce
    /// (`pbps_mssql::validate::role`). One spelling per engine, and it is the
    /// one that survives a round trip.
    #[test]
    fn a_bare_routine_name_is_refused_with_the_signature_the_pull_will_write() {
        let role = granting(&[
            ("schema::app", &[Permission::Usage]),
            ("app.solo", &[Permission::Execute]),
        ]);
        let problems = messages("app_reader", &role);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("app.solo(integer)"), "{}", problems[0]);
        // And the signature it names is accepted.
        let role = granting(&[
            ("schema::app", &[Permission::Usage]),
            ("app.solo(integer)", &[Permission::Execute]),
        ]);
        assert!(messages("app_reader", &role).is_empty());
    }

    /// ADR-0009 §1. A bare name is not an identity where the kind overloads,
    /// and the engine says so at apply time — `routine name "app.f" is not
    /// unique`. Refused here, with the signatures to write instead.
    #[test]
    fn a_bare_name_for_an_overloaded_routine_is_refused_with_the_signatures() {
        let role = granting(&[
            ("schema::app", &[Permission::Usage]),
            ("app.f", &[Permission::Execute]),
        ]);
        let problems = messages("app_reader", &role);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("is not unique"), "{}", problems[0]);
        assert!(problems[0].contains("app.f(integer)"), "{}", problems[0]);
        assert!(problems[0].contains("app.f(text)"), "{}", problems[0]);
    }

    /// An object the declarations do not have is the model's finding
    /// (`pbps_model::role::check`), not this one's: reported twice, the user
    /// fixes one message and sees the other.
    #[test]
    fn an_object_the_declarations_do_not_have_is_left_to_the_model_to_report() {
        let role = granting(&[
            ("schema::app", &[Permission::Usage]),
            ("app.nowhere", &[Permission::Select]),
        ]);
        let problems = messages("app_reader", &role);
        assert!(problems.is_empty(), "{problems:?}");
    }

    /// Measured, and the quoting is the trap: `GRANT INSERT ON gr.t TO
    /// "public"` — quoted, the way this emitter writes every name — grants to
    /// PUBLIC, while `CREATE ROLE "public"` is refused as reserved.
    #[test]
    fn public_is_not_a_role_a_declaration_may_name() {
        let problems = messages("public", &Role::default());
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("every principal in the cluster"),
            "{}",
            problems[0]
        );
        // A different name, and an ordinary role: measured, `"Public"` lands
        // in the ACL as `Public=d/postgres`.
        assert!(messages("Public", &Role::default()).is_empty());
    }

    /// The engine's own namespace: measured, `CREATE ROLE pg_thing` is
    /// `role name "pg_thing" is reserved`.
    #[test]
    fn a_role_in_the_engines_reserved_namespace_is_refused() {
        let problems = messages("pg_read_all_data", &Role::default());
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("reserved"), "{}", problems[0]);
    }

    /// A name the engine cannot hold is refused wherever it appears — the
    /// role's own, and each half of a target's.

    #[test]
    fn serial_sequence_targets_admit_only_sequence_words_and_need_schema_usage() {
        for permission in Permission::ALL {
            let role = granting(&[
                ("schema::app", &[Permission::Usage]),
                ("sequence::app.t.id", &[permission]),
            ]);
            let errors = messages("reader", &role);
            assert_eq!(
                errors.is_empty(),
                [Permission::Usage, Permission::Select, Permission::Update].contains(&permission),
                "{permission}: {errors:?}"
            );
            if !errors.is_empty() {
                assert!(
                    errors.iter().any(
                        |e| e.contains(permission.as_str()) && e.contains("sequence::app.t.id")
                    )
                );
            }
        }
        let errors = messages(
            "reader",
            &granting(&[("sequence::app.t.id", &[Permission::Usage])]),
        );
        assert!(
            errors.iter().any(|e| e.contains("schema::app")),
            "{errors:?}"
        );
    }

    #[test]
    fn a_name_the_engine_cannot_hold_is_refused_on_the_role_and_on_its_targets() {
        let long = "n".repeat(crate::MAX_IDENT_BYTES + 1);
        assert!(!messages(&long, &Role::default()).is_empty());
        let mut role = Role::default();
        role.grants.insert(
            GrantTarget::Schema(long.clone()),
            [Permission::Usage].into_iter().collect(),
        );
        assert!(!messages("app_reader", &role).is_empty());
        let mut role = Role::default();
        role.grants.insert(
            GrantTarget::Routine(RoutineId::new(
                pbps_model::ObjectName::new(long, "f".to_owned()),
                vec!["integer".parse::<RoutineArg>().expect("a type name")],
            )),
            [Permission::Execute].into_iter().collect(),
        );
        assert!(!messages("app_reader", &role).is_empty());
    }

    fn exclusion_table(method: IndexMethod, keys: &[(&str, &str)]) -> Table {
        let mut table = gist_table(IndexMethod::Gist, &[("doc", None, None)]);
        table.indexes.clear();
        // The public entry also reads column types, and this model declares no
        // `tsquery`; no exclusion case here keys on it.
        table.columns.shift_remove("q");
        table.exclude.insert(
            "x".into(),
            pbps_model::ExclusionConstraint {
                method,
                keys: keys
                    .iter()
                    .map(|(key, class)| pbps_model::ExclusionKey {
                        key: pbps_model::IndexColumn {
                            key: if table.columns.contains_key(*key) {
                                pbps_model::IndexKey::Column((*key).into())
                            } else {
                                pbps_model::IndexKey::Expression((*key).to_owned())
                            },
                            descending: false,
                            opclass: (!class.is_empty()).then(|| class.parse().unwrap()),
                            collation: None,
                            opclass_parameters: Default::default(),
                        },
                        operator: pbps_model::OperatorRef::symbol("&&").unwrap(),
                    })
                    .collect(),
                include: Vec::new(),
                filter: None,
                storage_parameters: Default::default(),
                timing: pbps_model::ExclusionTiming::Immediate,
            },
        );
        table
    }

    /// An exclusion's keys are an index's, so they are held to the same rules
    /// (the GiST types and classes), and what is its own is the method, a key to
    /// stand on and where it may stand (DEC-2448.3).
    #[test]
    fn an_exclusion_is_held_to_the_index_rules_and_to_its_own() {
        use IndexMethod::{Btree, Gin, Gist};
        // Held: an expression, `inet` under its class, a B-tree over a column.
        for (method, keys) in [
            (Gist, vec![("int4range(n, n + 1)", "")]),
            (Gist, vec![("ip", "inet_ops")]),
            (Gist, vec![("int4range(n, n)", ""), ("ip", "inet_ops")]),
            (Btree, vec![("n", "")]),
        ] {
            assert!(
                entry(&exclusion_table(method, &keys)).is_empty(),
                "{method:?} {keys:?}: {:?}",
                entry(&exclusion_table(method, &keys))
            );
        }
        let said = |table: &Table| entry(table).join("\n");
        // The index rules apply to its keys: no GiST class of the engine's for
        // `integer`, and the package's is written by name (DEC-2448.10).
        assert!(
            said(&exclusion_table(Gist, &[("n", "")])).contains("gist_int4_ops"),
            "{}",
            said(&exclusion_table(Gist, &[("n", "")]))
        );
        // Its own: a method that cannot back one, no keys, a missing column.
        assert!(said(&exclusion_table(Gin, &[("n", "")])).contains("cannot back an exclusion"));
        // BRIN joined the policy table after exclusions did (DEC-2449.1): its row says
        // `exclusion: false`, and the engine agrees ("does not support exclusion
        // constraints"), so an exclusion over it is refused here and not at apply.
        assert!(
            said(&exclusion_table(
                pbps_model::IndexMethod::Brin,
                &[("n", "")]
            ))
            .contains("cannot back an exclusion"),
            "{}",
            said(&exclusion_table(
                pbps_model::IndexMethod::Brin,
                &[("n", "")]
            ))
        );
        assert!(said(&exclusion_table(Btree, &[])).contains("has no keys"));
        // `nope` is read as an expression, as any text that names no column is
        // (the engine then answers for it), so the check here is that it is held.
        assert!(
            entry(&exclusion_table(Btree, &[("nope", "")])).is_empty(),
            "{}",
            said(&exclusion_table(Btree, &[("nope", "")]))
        );
        let mut missing = exclusion_table(Btree, &[("n", "")]);
        missing.exclude.get_mut("x").unwrap().include = vec!["ghost".into()];
        assert!(said(&missing).contains("ghost"), "{}", said(&missing));
        // A partitioned parent holds every partition-key column as a plain key
        // excluded with `=` (DEC-2448.6, measured on 18.6); the engine's own refusal of
        // an expression key, an `INCLUDE` or another operator is the same rule.
        let by = |columns: &[&str]| pbps_model::PartitionBy {
            external: false,
            columns: columns.iter().map(|c| (*c).into()).collect(),
            strategy: Default::default(),
        };
        let equal = |mut table: Table, columns: &[&str]| {
            for x in table.exclude.values_mut() {
                for key in &mut x.keys {
                    key.operator = pbps_model::OperatorRef::symbol("=").unwrap();
                }
            }
            table.partition_by = Some(by(columns));
            table
        };
        let partitioned = equal(exclusion_table(Btree, &[("n", "")]), &["n"]);
        assert!(entry(&partitioned).is_empty(), "{}", said(&partitioned));
        // A key that is an expression over the column, or the column in `include`,
        // does not hold it.
        let cast = equal(exclusion_table(Btree, &[("(n + 0)", "")]), &["n"]);
        assert!(said(&cast).contains("must hold the partition key column `n`"));
        let mut included = equal(exclusion_table(Btree, &[("body", "")]), &["n"]);
        included.exclude.get_mut("x").unwrap().include = vec!["n".into()];
        assert!(said(&included).contains("must hold the partition key column `n`"));
        // Another operator on the column does not either.
        let mut unequal = equal(exclusion_table(Btree, &[("n", "")]), &["n"]);
        unequal.exclude.get_mut("x").unwrap().keys[0].operator =
            pbps_model::OperatorRef::symbol("<>").unwrap();
        assert!(said(&unequal).contains("must hold the partition key column `n`"));
        // Every column of a composite key is asked, and one missing is named.
        let composite = equal(exclusion_table(Btree, &[("n", "")]), &["n", "body"]);
        let composite_said = said(&composite);
        assert!(
            composite_said.contains("column `body`") && !composite_said.contains("column `n`"),
            "{composite_said}"
        );
        let covered = equal(
            exclusion_table(Btree, &[("n", ""), ("body", "")]),
            &["n", "body"],
        );
        assert!(entry(&covered).is_empty(), "{}", said(&covered));
        // A partition's own exclusion is held to its parent's columns by `validate_partition`
        // (DEC-2448.7), which lends them; the table entry has nothing to say of one, as it has
        // nothing to say of a partition's own index. A partition with none is untouched.
        let mut partition = exclusion_table(Btree, &[("n", "")]);
        partition.columns.clear();
        partition.partition_of = Some(pbps_model::PartitionOf {
            parent: "public.p".parse().unwrap(),
            bound: pbps_model::PartitionBound::Default,
            columns: Default::default(),
        });
        assert!(said(&partition).is_empty(), "{}", said(&partition));
        // Negative: lent a column the exclusion does not name, the same exclusion is refused.
        let mut lent = partition.clone();
        lent.partition_of = None;
        lent.columns.insert(
            "other".into(),
            pbps_model::Column::new("integer".parse().unwrap()),
        );
        assert!(
            table_exclusions(&lent, &Default::default())
                .iter()
                .any(|e| e.to_string().contains("`n`")),
            "{:?}",
            table_exclusions(&lent, &Default::default())
        );
        let ordinary_partition = Table {
            partition_of: partition.partition_of.clone(),
            ..Default::default()
        };
        assert!(said(&ordinary_partition).is_empty());
        // A name shared with another constraint of the table is refused.
        let mut shared = exclusion_table(Btree, &[("n", "")]);
        shared.checks.insert(
            "x".into(),
            pbps_model::CheckConstraint {
                expression: "n > 0".into(),
            },
        );
        assert!(
            said(&shared).contains("both named `x`"),
            "{}",
            said(&shared)
        );
    }

    /// A comment cannot hold a NUL (#2729): refused where the file is open, for the table's, a
    /// column's and an index's, rather than as a statement the server rejects. Negative: the same text
    /// without it, and `""`, are accepted.
    #[test]
    fn a_description_with_a_nul_is_refused_and_other_text_is_not() {
        let with_index = |table: &str, column: &str, index: &str| {
            let mut t = Table {
                description: Some(table.into()),
                ..Table::default()
            };
            let mut c = pbps_model::Column::new("integer".parse().unwrap());
            c.description = Some(column.into());
            t.columns.insert("a".into(), c);
            t.part_descriptions
                .indexes
                .insert("ix".into(), index.into());
            table_structure(&t, &Default::default())
                .iter()
                .map(ToString::to_string)
                .filter(|m| m.contains("NUL"))
                .collect::<Vec<_>>()
        };
        let with = |table: &str, column: &str| with_index(table, column, "fine");
        let index = with_index("fine", "fine", "a\0b");
        assert_eq!(index.len(), 1);
        assert!(index[0].contains("index `ix`'s `description`"), "{index:?}");
        // A constraint's, by the words of its kind; the primary key has no name to give.
        let mut t = Table::default();
        t.part_descriptions.primary_key = Some("a\0".into());
        t.part_descriptions
            .foreign_keys
            .insert("fk".into(), "\0b".into());
        let said: Vec<_> = table_structure(&t, &Default::default())
            .iter()
            .map(ToString::to_string)
            .filter(|m| m.contains("NUL"))
            .collect();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[0].contains("primary key's `description`"), "{said:?}");
        assert!(
            said[1].contains("foreign key `fk`'s `description`"),
            "{said:?}"
        );
        assert_eq!(with("a\0b", "fine").len(), 1);
        assert_eq!(with("fine", "a\0b").len(), 1);
        assert_eq!(with("a\0", "\0b").len(), 2);
        assert!(with("fine", "").is_empty());
        assert!(with("", "multi\nline \r\n tab\t").is_empty());
    }

    /// The referenced side of a foreign key is held to the declarations of the table
    /// it names (#3348), through the dialect's own entry point.
    #[test]
    fn a_foreign_key_to_an_undeclared_column_is_refused_through_the_dialect() {
        use pbps_dialect::Dialect;
        use pbps_model::{Column, ForeignKey, Schema, TableName};
        let schema_with = |references: &str| {
            let mut parent = Table::default();
            parent
                .columns
                .insert("id".into(), Column::new("int".parse().unwrap()).not_null());
            let mut child = Table::default();
            child
                .columns
                .insert("pid".into(), Column::new("int".parse().unwrap()));
            child.foreign_keys.insert(
                "fk".into(),
                ForeignKey {
                    columns: vec!["pid".into()],
                    references_table: TableName::new("app", "parent"),
                    references_columns: vec![references.into()],
                    on_delete: Default::default(),
                    on_update: Default::default(),
                },
            );
            let mut schema = Schema::default();
            schema
                .tables
                .insert(TableName::new("app", "parent"), parent);
            schema.tables.insert(TableName::new("app", "child"), child);
            schema
        };
        let found = |references: &str| {
            let schema = schema_with(references);
            let name = TableName::new("app", "child");
            crate::Postgres::new().validate_table_in_schema(
                &name,
                &schema.tables[&name],
                Default::default(),
                &schema,
            )
        };
        let refused = found("gone");
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(
            refused[0].to_string().contains("references `gone` of"),
            "{refused:?}"
        );
        // Negative: a declared column is accepted.
        assert!(found("id").is_empty(), "{:?}", found("id"));
    }
}
