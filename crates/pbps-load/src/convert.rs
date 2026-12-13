//! DTO to domain model, extracting the one-shot intent annotations along the way.
//!
//! Errors are always **collected and returned together**, never aborted on the
//! first one — the user should see everything that needs fixing in one pass
//! instead of fixing one and running again.

use serde_saphyr::Spanned;
use std::str::FromStr;

use pbps_model::object_ref::{ObjectDeps, ObjectRef, Root};
use pbps_model::{
    CheckConstraint, Clustered, Column, ColumnType, DataMode, ForeignKey, GrantTarget, Identity,
    Index, IndexColumn, Intent, Module, ModuleId, ModuleKind, OpClassRef, Permission, PrimaryKey,
    ReplicaIdentity, Role, Row, RowKey, Strategy, Table, TableData, TableName, UniqueConstraint,
    Value,
};

use crate::dto::{
    ClusteredDto, DataDto, DependsOnDto, ModuleDto, PrimaryKeyDto, ReplicaIdentityDto, RoleDto,
    StorageValueDto, SystemTimeDto, TableDto, UniqueDto, ValueDto,
};
use crate::error::{LoadError, SourceFile, to_span};

/// What one file's `depends_on:` says: the edges, and the spelling of each
/// reference as the file wrote it. The merge needs the spellings because a
/// typed spelling can collide with a legacy module name, and the parsed
/// reference no longer says which spelling the user chose (`object::` is the
/// escape that never collides). One value for every kind of file (DEC-2469.8).
#[derive(Debug, Clone, Default)]
pub struct Written {
    pub deps: ObjectDeps,
    pub spelled: Vec<String>,
}

/// Two files say the same thing when their edges are the same. How each
/// reference was spelled does not change that, so a file and its formatted
/// copy are equal.
impl PartialEq for Written {
    fn eq(&self, other: &Self) -> bool {
        self.deps == other.deps
    }
}
impl Eq for Written {}

/// The result of loading one declaration file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedTable {
    pub name: TableName,
    pub table: Table,
    pub intents: Vec<Intent>,
    /// `None` when the file declares no `strategy:` block. Kept out of `table`
    /// so that `Schema` equality stays a question about the database alone.
    pub strategy: Option<Strategy>,
    /// What this file's `depends_on:` says. Kept out of `table` like
    /// `strategy`: creation order is invisible in the database (ADR-0002).
    pub depends_on: Written,
    /// The partitions this file declares under its table (#1170): each a
    /// table of its own, in the parent's schema unless named otherwise.
    pub partitions: Vec<(TableName, Table)>,
}

/// The result of loading one module declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedModule {
    pub id: ModuleId,
    pub module: Module,
    /// Kept out of `module` so that `Schema` equality stays a question about
    /// the database alone: creation order is invisible there (ADR-0002).
    pub depends_on: Written,
    /// Whether the declaration asks for the engine's default `EXECUTE` to
    /// `PUBLIC` to be left standing. Kept out of `module` for the same
    /// reason, from the other side: what `PUBLIC` holds is never compared
    /// (ADR-0010 §5, DECISIONS 371), so a module carrying it would stop
    /// matching the identical module read back from the catalog.
    pub public_execute: bool,
    /// The reason of `revalidate: skip`, kept out of `module` for the same
    /// reason: it says how a plan puts a check back, which the catalog does
    /// not hold (#2563 slice 3).
    pub revalidate_skip: Option<String>,
}

/// The result of loading one role declaration (ADR-0005).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedRole {
    pub name: pbps_model::RoleName,
    pub role: Role,
    /// A `renamed_from:`, extracted rather than stored — the same one-shot
    /// rule tables follow.
    pub intents: Vec<Intent>,
    /// What this file's `depends_on:` says, kept out of `role` like a table's.
    pub depends_on: Written,
}

/// A `depends_on:` as edges: the list form is from the file's own root, and
/// each key of the map form is its own owner (DEC-2469.8).
///
/// This is the one place YAML becomes references, whatever the kind of file;
/// the caller passes its root and the converter knows nothing else about it.
/// `own` is `None` when the file's own name did not parse: its items are
/// still read, so every bad reference is reported in one pass. Whether an
/// owner belongs to this file, and whether a reference is declared, needs the
/// merged project and is asked there.
pub(crate) fn convert_depends_on(
    src: &SourceFile,
    dto: DependsOnDto,
    own: Option<Root>,
    errs: &mut Vec<LoadError>,
) -> Written {
    let mut spelled = Vec::new();
    let mut targets_of = |items: &[Spanned<String>], errs: &mut Vec<LoadError>| {
        let mut targets = std::collections::BTreeSet::new();
        for item in items {
            spelled.push(item.value.clone());
            match parse_at::<ObjectRef>(src, item, "invalid reference in `depends_on`") {
                Ok(target) => {
                    targets.insert(target);
                }
                Err(e) => errs.push(e),
            }
        }
        targets
    };
    let listed = targets_of(&dto.root, errs);
    let mut deps = ObjectDeps::default();
    if let (Some(root), false) = (own, listed.is_empty()) {
        deps.0.push((ObjectRef::whole(root), listed));
    }
    let mut keys = Vec::new();
    for (key, items) in &dto.parts {
        let targets = targets_of(items, errs);
        // A key has no span of its own (`Spanned` keys do not deserialize),
        // so its errors name it instead of pointing at it.
        let owner = match key.parse::<ObjectRef>() {
            Ok(owner) => owner,
            Err(e) => {
                errs.push(LoadError::Yaml {
                    path: std::path::PathBuf::from(&src.name),
                    message: format!("invalid owner in `depends_on`: {e}"),
                });
                continue;
            }
        };
        if deps.0.iter().any(|(seen, _)| *seen == owner) {
            errs.push(LoadError::Yaml {
                path: std::path::PathBuf::from(&src.name),
                message: format!(
                    "`depends_on` names `{}` twice, in two spellings",
                    owner.shown()
                ),
            });
        } else if !targets.is_empty() {
            keys.push(key.clone());
            deps.0.push((owner, targets));
        }
    }
    spelled.extend(keys);
    // One order for one meaning: a file and its formatted copy load alike.
    deps.0.sort();
    Written { deps, spelled }
}

/// DTO to domain model for one role.
///
/// The name is a bare identifier: a role is a database principal, not an
/// object in a schema, so a dot in it is almost certainly a table name typed
/// into the wrong file.
pub fn convert_role(src: &SourceFile, dto: RoleDto) -> Result<LoadedRole, Vec<LoadError>> {
    let mut errs = Vec::new();
    let mut intents = Vec::new();

    // Verbatim, and `trim()` only to ask whether there is a name at all.
    // Measured: SQL Server stores `CREATE ROLE [ app_pad ]` with its padding,
    // `needs_quotes` refuses any scalar that is not its own `trim()` so `pull`
    // writes it back quoted, and YAML hands it here intact — trimming it made
    // a freshly pulled project name a role the database does not have, while
    // the ids file named the one it does (DECISIONS 177).
    let name = dto.role.value.clone();
    // A dot is not refused: a role is not in a schema, but `[app.reader]`
    // is a legal principal name, the emitter quotes it, and `pull` writes
    // it back as it is — refusing it here made a freshly pulled project
    // fail to load.
    if pbps_model::name::is_blank(name.raw()) {
        errs.push(LoadError::semantic(
            src,
            to_span(&dto.role.defined),
            "a role must have a name",
            "empty",
        ));
    }

    if let Some(from) = &dto.renamed_from {
        // The same, for the same reason: this names a role the database has,
        // and a trimmed one asks it to rename a principal that is not there.
        let from = from.value.clone();
        if !pbps_model::name::is_blank(name.raw()) {
            intents.push(Intent::RenameRole {
                from,
                to: name.clone(),
            });
        }
    }

    let depends_on = convert_depends_on(
        src,
        dto.depends_on,
        Some(Root::Role(name.clone())),
        &mut errs,
    );
    let mut role = Role {
        description: dto.description.map(pbps_model::Text::from),
        grants: Default::default(),
    };
    // The spelling each parsed target was first written in: `SCHEMA::dbo`
    // and `schema::dbo` are one target, and the map would keep whichever
    // came last — with the other's permissions gone, and the next connected
    // plan revoking them (DECISIONS 126).
    let mut spelled: std::collections::BTreeMap<GrantTarget, &str> = Default::default();
    for (target, permissions) in &dto.grants {
        let written = target.as_str();
        let target = match GrantTarget::from_str(target) {
            Ok(t) => t,
            Err(e) => {
                errs.push(
                    LoadError::semantic(
                        src,
                        to_span(&dto.role.defined),
                        format!("invalid grant target `{target}`: {e}"),
                        e.to_string(),
                    )
                    .with_help("a target is `schema.object`, `schema::name`, or `sequence::schema.table.column`"),
                );
                continue;
            }
        };
        if let Some(first) = spelled.insert(target.clone(), written) {
            errs.push(
                LoadError::semantic(
                    src,
                    to_span(&dto.role.defined),
                    format!("`{written}` and `{first}` name the same grant target"),
                    "listed twice",
                )
                .with_help("keep one entry per target, with every permission in its list"),
            );
            continue;
        }
        if permissions.is_empty() {
            errs.push(LoadError::semantic(
                src,
                to_span(&dto.role.defined),
                format!("`{}` is listed with no permission", target.shown()),
                "empty list",
            ));
            continue;
        }
        let mut set = std::collections::BTreeSet::new();
        for p in permissions {
            match parse_at::<Permission>(src, p, "invalid permission") {
                Ok(p) => {
                    set.insert(p);
                }
                Err(e) => errs.push(e),
            }
        }
        role.grants.insert(target, set);
    }

    if errs.is_empty() {
        Ok(LoadedRole {
            name,
            role,
            intents,
            depends_on,
        })
    } else {
        Err(errs)
    }
}

/// Parses a `Spanned` string, labelling any failure on that value.
fn parse_at<T>(src: &SourceFile, v: &Spanned<String>, what: &str) -> Result<T, LoadError>
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    T::from_str(&v.value).map_err(|e| {
        LoadError::semantic(
            src,
            to_span(&v.defined),
            format!("{what}: {e}"),
            e.to_string(),
        )
    })
}

pub fn convert(src: &SourceFile, dto: TableDto) -> Result<LoadedTable, Vec<LoadError>> {
    let (table, conflicts) = convert_for_diagnostics(src, dto)?;
    if conflicts.is_empty() {
        Ok(table)
    } else {
        Err(conflicts
            .into_keys()
            .map(|column| LoadError::Yaml {
                path: std::path::PathBuf::from(&src.name),
                message: format!(
                    "column `{}.{column}` can have only one of default, identity, a `serial` type or generated",
                    table.name.shown(),
                    column = column.shown(),
                ),
            })
            .collect())
    }
}

type TableInspection = (
    LoadedTable,
    std::collections::BTreeMap<pbps_model::ColumnName, Vec<pbps_model::ValueSource>>,
);

/// Recovery is confined to diagnostics. The public converter never returns a
/// declaration with a conflicting source; inspectors retain every supplied
/// source beside the recovery tree so the dialect can report all problems.
pub(crate) fn convert_for_diagnostics(
    src: &SourceFile,
    dto: TableDto,
) -> Result<TableInspection, Vec<LoadError>> {
    let mut source_conflicts = std::collections::BTreeMap::new();
    let mut errs = Vec::new();
    let mut intents = Vec::new();

    let name: Option<TableName> = match parse_at(src, &dto.table, "invalid table name") {
        Ok(n) => Some(n),
        Err(e) => {
            errs.push(e.with_help(
                "a table name must have the two parts `schema.table`, e.g. `dbo.customer`",
            ));
            None
        }
    };

    if let (Some(name), Some(from)) = (&name, &dto.renamed_from) {
        match parse_at::<TableName>(src, from, "invalid table name in renamed_from") {
            Ok(from) => intents.push(Intent::RenameTable {
                from,
                to: name.clone(),
            }),
            Err(e) => errs.push(e),
        }
    }

    let mut columns = indexmap::IndexMap::with_capacity(dto.columns.len());
    for (col_name, c) in dto.columns {
        // A column name is a YAML mapping key, never parsed the way `table:`
        // is, so a `.` in it reaches here unchecked. `ColumnRef` joins
        // `schema.table.column` with the same character it splits on to read
        // one back, and a column literally named `a.b` on `dbo.customer`
        // would serialize as `dbo.customer.a.b` — indistinguishable, once
        // written, from a mistyped five-part name (issue #108). Caught here,
        // at the one place this name is minted, rather than left for the ids
        // file or a saved plan to fail on reading its own output back with an
        // error that names neither the column nor this file.
        //
        // Asked before the type, and neither answer stops the other: the two
        // are independent, and a type error that `continue`d first hid a
        // bad name until the next validation cycle (#410).
        let named = pbps_model::check_segment(col_name.raw()).map_err(|e| {
            errs.push(
                LoadError::semantic(
                    src,
                    to_span(&c.ty.defined),
                    format!("column `{col_name}`: {e}", col_name = col_name.shown(),),
                    e.to_string(),
                )
                .with_help(
                    "rename the column without a `.`; pbps uses it to separate schema, table \
                     and column and cannot store one inside a name",
                ),
            );
        });
        let ty = parse_at::<ColumnType>(src, &c.ty, "invalid type").map_err(|e| errs.push(e));
        let (Ok(()), Ok(ty)) = (named, ty) else {
            continue;
        };
        // `serial` and its kin are an integer type and a sequence the column
        // owns and defaults from, which is what the engine makes of them and
        // reads back (#1631, DEC-1631.1). Held as the two, so the model never
        // holds a type the engine does not.
        let (ty, sequence) = match serial_type(&ty) {
            Some(integer) => {
                let given = c.sequence.as_ref();
                (
                    integer,
                    Some(pbps_model::OwnedSequence {
                        start: given.and_then(|s| s.start).unwrap_or(1),
                        increment: given.and_then(|s| s.increment).unwrap_or(1),
                        name: given.and_then(|s| s.name.clone()),
                        options: given.map_or_else(Default::default, |s| {
                            pbps_model::SequenceOptions {
                                min: s.min,
                                max: s.max,
                                cycle: s.cycle,
                                cache: s.cache,
                            }
                        }),
                    }),
                )
            }
            None if c.sequence.is_some() => {
                errs.push(
                    LoadError::semantic(
                        src,
                        to_span(&c.ty.defined),
                        format!(
                            "column `{col_name}` has a `sequence:` on `{ty}`, which is not a \
                             serial type",
                            col_name = col_name.shown(),
                            ty = ty.shown(),
                        ),
                        "`sequence:` beside a type that is not serial".to_owned(),
                    )
                    .with_help(
                        "declare `type: serial`, `bigserial` or `smallserial`, or leave out \
                         `sequence:`",
                    ),
                );
                continue;
            }
            None => (ty, None),
        };
        // A `serial` is NOT NULL, as the engine makes it.
        let nullable = c.nullable.unwrap_or(sequence.is_none());

        if let (Some(table), Some(from)) = (&name, &c.renamed_from) {
            intents.push(Intent::RenameColumn {
                table: table.clone(),
                from: from.value.clone(),
                to: col_name.clone(),
            });
        }

        let mut sources = Vec::new();
        if let Some(default) = c.default {
            sources.push(pbps_model::ValueSource::Default(default));
        }
        match c.identity {
            None => {}
            Some(crate::dto::IdentityDto::Pair([seed, increment])) => {
                sources.push(pbps_model::ValueSource::Identity(Identity::new(
                    seed, increment,
                )));
            }
            Some(crate::dto::IdentityDto::Options(o)) => {
                sources.push(pbps_model::ValueSource::Identity(Identity {
                    seed: o.seed.unwrap_or(1),
                    increment: o.increment.unwrap_or(1),
                    options: pbps_model::SequenceOptions {
                        min: o.min,
                        max: o.max,
                        cycle: o.cycle,
                        cache: o.cache,
                    },
                }));
            }
        }
        if let Some(sequence) = sequence {
            sources.push(pbps_model::ValueSource::Sequence(sequence));
        }
        if let Some(generated) = c.generated {
            sources.push(pbps_model::ValueSource::Generated(pbps_model::Generated {
                expression: generated.expression,
                stored: generated.stored,
            }));
        }
        let value_source = if sources.len() > 1 {
            source_conflicts.insert(col_name.clone(), sources);
            // This recovery column is never returned by the checked loader.
            // The diagnostic visitor receives the full source list above.
            pbps_model::ValueSource::None
        } else {
            sources.pop().unwrap_or(pbps_model::ValueSource::None)
        };
        columns.insert(
            col_name,
            Column {
                ty,
                nullable,
                value_source,
                description: c.description.map(pbps_model::Text::from),
                deprecated: c.deprecated.map(pbps_model::Text::from),
                collation: c.collation.map(pbps_model::Collation::new),
            },
        );
    }

    // A key's and a unique constraint's index is a B-tree (#1442).
    let btree = |n: &str, v: &str| {
        pbps_model::storage::canonical_index(pbps_model::IndexMethod::Btree, n, v)
    };
    let btree_help = "a B-tree index parameter: `fillfactor` or `deduplicate_items`";
    // Beside the definitions, never in them (DEC-2729.2).
    let mut part_descriptions = pbps_model::PartDescriptions::default();
    let primary_key = match dto.primary_key {
        None => None,
        Some(PrimaryKeyDto::Columns(columns)) => Some(PrimaryKey {
            name: None,
            columns,
            storage_parameters: Default::default(),
            filegroup: None,
        }),
        Some(PrimaryKeyDto::Spec(spec)) => {
            part_descriptions.primary_key = spec.description.map(pbps_model::Text::from);
            Some(PrimaryKey {
                name: spec.name,
                columns: spec.columns,
                storage_parameters: storage_parameters_of(
                    src,
                    &spec.storage_parameters,
                    &btree,
                    btree_help,
                    &mut errs,
                ),
                filegroup: spec.filegroup.map(pbps_model::Filegroup::new),
            })
        }
    };

    let mut unique = std::collections::BTreeMap::new();
    for (k, u) in dto.unique {
        let constraint = match u {
            UniqueDto::Columns(columns) => UniqueConstraint {
                columns,
                storage_parameters: Default::default(),
                filegroup: None,
            },
            UniqueDto::Spec(spec) => {
                if let Some(text) = spec.description {
                    part_descriptions.unique.insert(k.clone(), text.into());
                }
                UniqueConstraint {
                    columns: spec.columns,
                    storage_parameters: storage_parameters_of(
                        src,
                        &spec.storage_parameters,
                        &btree,
                        btree_help,
                        &mut errs,
                    ),
                    filegroup: spec.filegroup.map(pbps_model::Filegroup::new),
                }
            }
        };
        unique.insert(k, constraint);
    }

    let foreign_keys = convert_foreign_keys(
        src,
        dto.foreign_keys,
        &mut part_descriptions.foreign_keys,
        &mut errs,
    );
    let checks = convert_checks(dto.checks, &mut part_descriptions.checks);
    let indexes = convert_indexes(src, dto.indexes, &mut part_descriptions.indexes, &mut errs);
    let exclude = convert_exclusions(src, dto.exclude, &mut part_descriptions.exclude, &mut errs);

    let row_security = pbps_model::RowSecurity {
        enabled: dto.row_security.enabled,
        forced: dto.row_security.forced,
    };
    let row_policies: std::collections::BTreeMap<_, _> = dto
        .row_policies
        .into_iter()
        .map(|(name, p)| {
            use crate::dto::{PolicyCommandDto as Command, PolicyRolesDto as Roles};
            let policy = pbps_model::RowPolicy {
                command: match p.command {
                    Command::All => pbps_model::PolicyCommand::All,
                    Command::Select => pbps_model::PolicyCommand::Select,
                    Command::Insert => pbps_model::PolicyCommand::Insert,
                    Command::Update => pbps_model::PolicyCommand::Update,
                    Command::Delete => pbps_model::PolicyCommand::Delete,
                },
                restrictive: p.restrictive,
                to: match p.to {
                    Roles::Public(_) => pbps_model::PolicyRoles::Public,
                    Roles::Roles(roles) => {
                        pbps_model::PolicyRoles::Roles(roles.into_iter().collect())
                    }
                },
                using: p.using.map(pbps_model::Text::from),
                with_check: p.with_check.map(pbps_model::Text::from),
            };
            for problem in policy.problems() {
                errs.push(LoadError::semantic(
                    src,
                    to_span(&dto.table.defined),
                    format!("row policy `{name}`: {problem}"),
                    problem,
                ));
            }
            (name, policy)
        })
        .collect();
    if dto.data.is_some() && (!row_security.is_default() || !row_policies.is_empty()) {
        errs.push(LoadError::semantic(
            src,
            to_span(&dto.table.defined),
            "`data:` cannot be declared with row-security flags or policies, including disabled policies",
            "row-security policies can filter reference-data reads and writes",
        ));
    }

    let data = match dto.data {
        Some(d) => match convert_data(src, d) {
            Ok(d) => Some(d),
            Err(e) => {
                errs.extend(e);
                None
            }
        },
        None => None,
    };

    let storage_parameters = storage_parameters_of(
        src,
        &dto.storage_parameters,
        &|n, v| pbps_model::storage::canonical(n, v),
        "a PostgreSQL heap storage parameter such as `fillfactor: 70` or \
         `autovacuum_enabled: false`; `toast.*` parameters are not declared",
        &mut errs,
    );

    let system_time = dto.system_time.and_then(|st| {
        let SystemTimeDto {
            period: [start, end],
            hidden,
            versioning,
        } = *st;
        let versioning = match versioning {
            None => None,
            Some(v) => {
                let history = TableName::from_str(v.history.value.trim()).map_err(|e| {
                    LoadError::semantic(
                        src,
                        to_span(&v.history.defined),
                        format!("invalid history table: {e}"),
                        "not a `schema.table` name",
                    )
                });
                let retention = v
                    .retention
                    .as_ref()
                    .map(|r| {
                        r.value.parse::<pbps_model::Retention>().map_err(|e| {
                            LoadError::semantic(
                                src,
                                to_span(&r.defined),
                                e.clone(),
                                "not a retention period",
                            )
                        })
                    })
                    .transpose();
                match (history, retention) {
                    (Ok(history), Ok(retention)) => {
                        Some(pbps_model::SystemVersioning { history, retention })
                    }
                    (history, retention) => {
                        errs.extend(history.err());
                        errs.extend(retention.err());
                        return None;
                    }
                }
            }
        };
        Some(pbps_model::SystemTime {
            start,
            end,
            hidden,
            versioning,
        })
    });

    // `partitions: external` (#1533): the parent alone, with no partition
    // declared; any other word is not a setting.
    let (external, declared) = match dto.partitions {
        crate::dto::PartitionsDto::Declared(declared) => (false, declared),
        crate::dto::PartitionsDto::External(word) if word == "external" => {
            (true, indexmap::IndexMap::new())
        }
        crate::dto::PartitionsDto::External(word) => {
            errs.push(LoadError::semantic(
                src,
                to_span(&dto.table.defined),
                format!(
                    "`partitions:` is `{word}`: write `external`, or a mapping of partitions by \
                     name"
                ),
                "not a partitions setting",
            ));
            (false, indexmap::IndexMap::new())
        }
    };
    let partition_by = dto.partition_by.and_then(|by| {
        let (strategy, columns) = match by {
            crate::dto::PartitionByDto::Range(columns) => {
                (pbps_model::PartitionStrategy::Range, columns)
            }
            crate::dto::PartitionByDto::Strategy(crate::dto::PartitionStrategyDto {
                list: Some(columns),
                hash: None,
            }) => (pbps_model::PartitionStrategy::List, columns),
            crate::dto::PartitionByDto::Strategy(crate::dto::PartitionStrategyDto {
                list: None,
                hash: Some(columns),
            }) => (pbps_model::PartitionStrategy::Hash, columns),
            crate::dto::PartitionByDto::Strategy(_) => {
                errs.push(LoadError::semantic(
                    src,
                    to_span(&dto.table.defined),
                    "`partition_by:` is a mapping of neither or both of `list:` and `hash:`: \
                     write one, or a column list for RANGE",
                    "not a partitioning",
                ));
                return None;
            }
        };
        Some(pbps_model::PartitionBy {
            columns,
            external,
            strategy,
        })
    });
    let mut partitions = Vec::new();
    if partition_by.is_none() && external {
        errs.push(LoadError::semantic(
            src,
            to_span(&dto.table.defined),
            "`partitions: external` is declared without `partition_by:`",
            "external partitions need their parent's key",
        ));
    }
    if partition_by.is_none() && !declared.is_empty() {
        errs.push(LoadError::semantic(
            src,
            to_span(&dto.table.defined),
            "`partitions:` is declared without `partition_by:`",
            "a partition needs its parent's key",
        ));
    }
    if let Some(parent) = &name {
        for (child, partition) in declared {
            let child_name = if child.contains('.') {
                match TableName::from_str(&child) {
                    Ok(n) => n,
                    Err(e) => {
                        errs.push(LoadError::semantic(
                            src,
                            to_span(&dto.table.defined),
                            format!("invalid partition name `{child}`: {e}"),
                            "not a partition name",
                        ));
                        continue;
                    }
                }
            } else {
                TableName::new(parent.schema.clone(), child.clone())
            };
            let datum = |v: crate::dto::BoundValueDto| match v {
                crate::dto::BoundValueDto::Text(t) => pbps_model::BoundDatum::declared(&t),
                crate::dto::BoundValueDto::Int(i) => pbps_model::BoundDatum::Value(i.to_string()),
            };
            let (bound, own, columns) = match partition {
                crate::dto::PartitionDto::Default(word) if word.eq_ignore_ascii_case("default") => {
                    (
                        pbps_model::PartitionBound::Default,
                        Table::default(),
                        Default::default(),
                    )
                }
                crate::dto::PartitionDto::Default(word) => {
                    errs.push(LoadError::semantic(
                        src,
                        to_span(&dto.table.defined),
                        format!(
                            "partition `{child}` is `{word}`: write `default`, or a mapping of \
                             `from:` and `to:`"
                        ),
                        "not a partition bound",
                    ));
                    continue;
                }
                crate::dto::PartitionDto::Entry(e) => {
                    let listed = |v: crate::dto::ListValueDto| match v {
                        crate::dto::ListValueDto::Text(t) => pbps_model::ListDatum::Value(t),
                        crate::dto::ListValueDto::Int(i) => {
                            pbps_model::ListDatum::Value(i.to_string())
                        }
                        // As the engine spells a boolean key's value.
                        crate::dto::ListValueDto::Bool(b) => {
                            pbps_model::ListDatum::Value(b.to_string())
                        }
                        crate::dto::ListValueDto::Null => pbps_model::ListDatum::Null,
                    };
                    let other = e.values.is_some() || e.modulus.is_some() || e.remainder.is_some();
                    let bound = match (e.default, e.from, e.to) {
                        (false, Some(from), Some(to)) if !other => {
                            pbps_model::PartitionBound::Range {
                                from: from.into_iter().map(datum).collect(),
                                to: to.into_iter().map(datum).collect(),
                            }
                        }
                        (true, None, None) if !other => pbps_model::PartitionBound::Default,
                        // A LIST or a HASH bound, alone (#1632).
                        (false, None, None) if other => match (e.values, e.modulus, e.remainder) {
                            (Some(values), None, None) => pbps_model::PartitionBound::List {
                                values: values.into_iter().map(listed).collect(),
                            },
                            (None, Some(modulus), Some(remainder)) => {
                                pbps_model::PartitionBound::Hash { modulus, remainder }
                            }
                            _ => {
                                errs.push(LoadError::semantic(
                                    src,
                                    to_span(&dto.table.defined),
                                    format!(
                                        "partition `{child}` needs `in:` alone, or `modulus:` \
                                         and `remainder:` both"
                                    ),
                                    "not a partition bound",
                                ));
                                continue;
                            }
                        },
                        (default, from, to) if other => {
                            errs.push(LoadError::semantic(
                                src,
                                to_span(&dto.table.defined),
                                format!(
                                    "partition `{child}` has {} beside `in:`, `modulus:` or \
                                     `remainder:`: give one bound",
                                    if default {
                                        "`default: true`"
                                    } else if from.is_some() || to.is_some() {
                                        "`from:` or `to:`"
                                    } else {
                                        "another bound"
                                    }
                                ),
                                "not a partition bound",
                            ));
                            continue;
                        }
                        (default, ..) => {
                            errs.push(LoadError::semantic(
                                src,
                                to_span(&dto.table.defined),
                                if default {
                                    format!(
                                        "partition `{child}` is `default: true` and also has \
                                         `from:` or `to:`"
                                    )
                                } else {
                                    format!(
                                        "partition `{child}` needs both `from:` and `to:`, or \
                                         `default: true`"
                                    )
                                },
                                "not a partition bound",
                            ));
                            continue;
                        }
                    };
                    let mut own_descriptions = pbps_model::PartDescriptions::default();
                    let own = Table {
                        checks: convert_checks(e.checks, &mut own_descriptions.checks),
                        indexes: convert_indexes(
                            src,
                            e.indexes,
                            &mut own_descriptions.indexes,
                            &mut errs,
                        ),
                        // Its own, as a table's, beside its parent's clones (#2448).
                        exclude: convert_exclusions(
                            src,
                            e.exclude,
                            &mut own_descriptions.exclude,
                            &mut errs,
                        ),
                        // Its own, beside its parent's clones (#1632).
                        foreign_keys: convert_foreign_keys(
                            src,
                            e.foreign_keys,
                            &mut own_descriptions.foreign_keys,
                            &mut errs,
                        ),
                        part_descriptions: own_descriptions,
                        // Its own, as a table's, spelled by the same rule
                        // (#1580).
                        storage_parameters: storage_parameters_of(
                            src,
                            &e.storage_parameters,
                            &|n, v| pbps_model::storage::canonical(n, v),
                            "a PostgreSQL heap storage parameter such as `fillfactor: 70` or \
                             `autovacuum_enabled: false`; `toast.*` parameters are not declared",
                            &mut errs,
                        ),
                        unlogged: e.unlogged,
                        description: e.description.map(pbps_model::Text::from),
                        ..Default::default()
                    };
                    let mut columns = std::collections::BTreeMap::new();
                    for (column, c) in e.columns {
                        // The engine refuses a partition dropping a NOT NULL
                        // its parent's column has, and `nullable: true` is
                        // otherwise the parent's, which is not an override.
                        if c.nullable == Some(true) {
                            errs.push(LoadError::semantic(
                                src,
                                to_span(&dto.table.defined),
                                format!(
                                    "partition `{child}` column `{column}` is `nullable: true`: \
                                     a partition takes its parent's nullability or adds NOT \
                                     NULL, so write `nullable: false` or nothing",
                                    column = column.shown(),
                                ),
                                "not a partition column",
                            ));
                            continue;
                        }
                        let own = pbps_model::PartitionColumn {
                            default: c.default,
                            not_null: c.nullable == Some(false),
                        };
                        if own == pbps_model::PartitionColumn::default() {
                            errs.push(LoadError::semantic(
                                src,
                                to_span(&dto.table.defined),
                                format!(
                                    "partition `{child}` column `{column}` declares nothing of \
                                     its own: write its `default:` or `nullable: false`, or \
                                     leave it out",
                                    column = column.shown(),
                                ),
                                "not a partition column",
                            ));
                            continue;
                        }
                        columns.insert(column, own);
                    }
                    (bound, own, columns)
                }
            };
            partitions.push((
                child_name,
                Table {
                    partition_of: Some(pbps_model::PartitionOf {
                        parent: parent.clone(),
                        bound,
                        columns,
                    }),
                    ..own
                },
            ));
        }
    }

    let depends_on = convert_depends_on(
        src,
        dto.depends_on,
        name.clone().map(Root::Table),
        &mut errs,
    );
    match (name, errs.is_empty()) {
        (Some(name), true) => Ok((
            LoadedTable {
                name,
                table: Table {
                    description: dto.description.map(pbps_model::Text::from),
                    columns,
                    computed: dto
                        .computed
                        .into_iter()
                        .map(|(name, c)| {
                            (
                                name,
                                pbps_model::ComputedColumn {
                                    expression: c.expression,
                                    persisted: c.persisted,
                                    not_null: c.not_null,
                                },
                            )
                        })
                        .collect(),
                    part_descriptions,
                    primary_key,
                    unique,
                    foreign_keys,
                    checks,
                    indexes,
                    exclude,
                    data,
                    filegroup: dto.filegroup.map(pbps_model::Filegroup::new),
                    clustered: dto.clustered.map(|c| match c {
                        ClusteredDto::Heap => Clustered::Heap,
                        ClusteredDto::Unique(name) => Clustered::Unique(name),
                        ClusteredDto::Index(name) => Clustered::Index(name),
                    }),
                    replica_identity: dto.replica_identity.map(|r| match r {
                        ReplicaIdentityDto::Full => ReplicaIdentity::Full,
                        ReplicaIdentityDto::Nothing => ReplicaIdentity::Nothing,
                        ReplicaIdentityDto::PrimaryKey => ReplicaIdentity::PrimaryKey,
                        ReplicaIdentityDto::Unique(name) => ReplicaIdentity::Unique(name),
                        ReplicaIdentityDto::Index(name) => ReplicaIdentity::Index(name),
                    }),
                    storage_parameters,
                    unlogged: dto.unlogged,
                    row_security,
                    row_policies,
                    system_time,
                    partition_by,
                    partition_of: None,
                },
                intents,
                strategy: dto.strategy.map(|s| Strategy {
                    online: s.online,
                    ..Strategy::default()
                }),
                depends_on,
                partitions,
            },
            source_conflicts,
        )),
        _ => Err(errs),
    }
}

/// The `data:` block (ADR-0004).
///
/// Every problem is collected, like everywhere else here: a lookup table's
/// block is the one place a user writes dozens of similar lines, and reporting
/// the first bad one at a time would be the worst possible place to do it.
fn convert_data(src: &SourceFile, dto: DataDto) -> Result<TableData, Vec<LoadError>> {
    let mut errs = Vec::new();

    // The `mode:` scalar is the only spanned thing in the block, so it is also
    // where the cell diagnostics below point. They name the row and column in
    // the message; the span gets the reader to the right block.
    let at = to_span(&dto.mode.defined);

    let mode = match dto.mode.value.as_str() {
        "exact" => Some(DataMode::Exact),
        "ensure" => Some(DataMode::Ensure),
        other => {
            errs.push(
                LoadError::semantic(
                    src,
                    at,
                    format!("unknown data mode `{other}`"),
                    "not a mode",
                )
                .with_help(
                    "`exact` means the declared rows are the whole table and an undeclared row is deleted; \
                     `ensure` means they must exist and anything else is left alone",
                ),
            );
            None
        }
    };

    let mut rows = std::collections::BTreeMap::new();
    for (key, cells) in dto.rows {
        let mut row = std::collections::BTreeMap::new();
        for (column, cell) in cells {
            match convert_value(cell) {
                Ok(v) => {
                    row.insert(column, v);
                }
                // The message deliberately does not echo the number back.
                // It has already been through `f64` by the time it gets here,
                // so echoing it would print `1.5` at a user who wrote `1.50` —
                // demonstrating the bug in the middle of explaining it.
                Err(FloatCell) => errs.push(
                    LoadError::semantic(
                        src,
                        at,
                        format!("row `{key}`, column `{column}`: an unquoted decimal",
                            column = column.shown(),
                        ),
                        "quote it",
                    )
                    .with_help(
                        "the exact form written is the literal that reaches the column, and reading it \
                         as a floating-point number would not give it back — `'1.50'` stays 1.50",
                    ),
                ),
            }
        }
        rows.insert(RowKey::from(key), Row(row));
    }

    match (mode, errs.is_empty()) {
        (Some(mode), true) => Ok(TableData { mode, rows }),
        _ => Err(errs),
    }
}

/// A YAML float, which the loader refuses.
struct FloatCell;

fn convert_value(dto: ValueDto) -> Result<Value, FloatCell> {
    Ok(match dto {
        ValueDto::Null => Value::Null,
        ValueDto::Bool(b) => Value::Bool(b),
        ValueDto::Int(i) => Value::Int(i),
        ValueDto::Float(_) => return Err(FloatCell),
        ValueDto::Text(t) => Value::Text(t),
    })
}

/// `dbo.region(region_id)` / `dbo.region(a, b)` into a table name and a column
/// list.
fn parse_reference(
    src: &SourceFile,
    v: &Spanned<String>,
) -> Result<(TableName, Vec<pbps_model::ColumnName>), LoadError> {
    let bad = |msg: &str| {
        LoadError::semantic(
            src,
            to_span(&v.defined),
            format!("invalid foreign key target: {msg}"),
            msg,
        )
        .with_help("the format is `schema.table(column)`; separate multiple columns with commas")
    };

    let s = v.value.trim();
    let open = s.find('(').ok_or_else(|| bad("missing `(`"))?;
    let close = s.rfind(')').ok_or_else(|| bad("missing `)`"))?;
    if close < open || !s[close + 1..].trim().is_empty() {
        return Err(bad("the parentheses are misplaced"));
    }

    let table = TableName::from_str(s[..open].trim()).map_err(|e| bad(&e.to_string()))?;

    let mut columns = Vec::new();
    for raw in s[open + 1..close].split(',') {
        let c = raw.trim();
        if c.is_empty() {
            return Err(bad("the column list has an empty entry"));
        }
        columns.push(c.into());
    }
    Ok((table, columns))
}

/// A table's checks, or a partition's own: the same entry under either.
pub(crate) fn convert_checks(
    dtos: std::collections::BTreeMap<pbps_model::ObjectLocalName, crate::dto::CheckDto>,
    descriptions: &mut std::collections::BTreeMap<pbps_model::ObjectLocalName, pbps_model::Text>,
) -> std::collections::BTreeMap<pbps_model::ObjectLocalName, CheckConstraint> {
    dtos.into_iter()
        .map(|(name, check)| {
            let expression = match check {
                crate::dto::CheckDto::Expression(expression) => expression,
                crate::dto::CheckDto::Spec(spec) => {
                    if let Some(text) = spec.description {
                        descriptions.insert(name.clone(), text.into());
                    }
                    spec.expression
                }
            };
            (name, CheckConstraint { expression })
        })
        .collect()
}

/// A table's or a partition's `indexes:` (#1577), each error pushed to `errs`
/// and its index left out.
/// A table's foreign keys, or a partition's own (#1632): the same entry
/// under either.
fn convert_foreign_keys(
    src: &SourceFile,
    dtos: std::collections::BTreeMap<pbps_model::ObjectLocalName, crate::dto::ForeignKeyDto>,
    descriptions: &mut std::collections::BTreeMap<pbps_model::ObjectLocalName, pbps_model::Text>,
    errs: &mut Vec<LoadError>,
) -> std::collections::BTreeMap<pbps_model::ObjectLocalName, ForeignKey> {
    let mut foreign_keys = std::collections::BTreeMap::new();
    for (k, fk) in dtos {
        if let Some(text) = fk.description {
            descriptions.insert(k.clone(), text.into());
        }
        match parse_reference(src, &fk.references) {
            Ok((references_table, references_columns)) => {
                foreign_keys.insert(
                    k,
                    ForeignKey {
                        columns: fk.columns,
                        references_table,
                        references_columns,
                        on_delete: fk.on_delete,
                        on_update: fk.on_update,
                    },
                );
            }
            Err(e) => errs.push(e),
        }
    }
    foreign_keys
}

fn convert_indexes(
    src: &SourceFile,
    dtos: std::collections::BTreeMap<pbps_model::ObjectLocalName, crate::dto::IndexDto>,
    descriptions: &mut std::collections::BTreeMap<pbps_model::ObjectLocalName, pbps_model::Text>,
    errs: &mut Vec<LoadError>,
) -> std::collections::BTreeMap<pbps_model::ObjectLocalName, Index> {
    let mut indexes = std::collections::BTreeMap::new();
    for (k, ix) in dtos {
        if let Some(d) = ix.description {
            descriptions.insert(k.clone(), d.into());
        }
        let method = ix.method;
        let mut cols = Vec::with_capacity(ix.columns.len() + ix.keys.len());
        let mut ok = true;
        // One list or the other (DEC-1169.2): two would leave the order of
        // their keys unsaid, and the order is the index.
        if !ix.columns.is_empty() && !ix.keys.is_empty() {
            errs.push(LoadError::semantic(
                src,
                to_span(&ix.keys[0].defined),
                format!(
                    "index `{k}` names its keys under both `columns:` and `keys:`",
                    k = k.shown(),
                ),
                "one list or the other",
            ));
            ok = false;
        }
        for c in &ix.columns {
            match parse_index_column(src, c) {
                Ok(v) => cols.push(v),
                Err(e) => {
                    errs.push(e);
                    ok = false;
                }
            }
        }
        for c in &ix.keys {
            match parse_index_key(src, c, method) {
                Ok(v) => cols.push(v),
                Err(e) => {
                    errs.push(e);
                    ok = false;
                }
            }
        }
        let storage_parameters = storage_parameters_of(
            src,
            &ix.storage_parameters,
            &|n, v| pbps_model::storage::canonical_index(method, n, v),
            "a B-tree index takes `fillfactor` and `deduplicate_items`, a GIN index \
             `fastupdate` and `gin_pending_list_limit`",
            errs,
        );
        if ok {
            indexes.insert(
                k,
                Index {
                    columns: cols,
                    include: ix.include,
                    unique: ix.unique,
                    filter: ix.filter,
                    method,
                    storage_parameters,
                    filegroup: ix.filegroup.map(pbps_model::Filegroup::new),
                },
            );
        }
    }
    indexes
}

/// A table's `exclude:` (DEC-2448.3), each error pushed to `errs`. The keys
/// are index keys, read by the one reader an index's `keys:` use, and each also
/// names its operator; the timing is the three states the engine has, so
/// `deferrable: false` with `initially: deferred` is an error here and never a
/// value.
fn convert_exclusions(
    src: &SourceFile,
    dtos: std::collections::BTreeMap<pbps_model::ObjectLocalName, crate::dto::ExclusionDto>,
    descriptions: &mut std::collections::BTreeMap<pbps_model::ObjectLocalName, pbps_model::Text>,
    errs: &mut Vec<LoadError>,
) -> std::collections::BTreeMap<pbps_model::ObjectLocalName, pbps_model::ExclusionConstraint> {
    use crate::dto::InitiallyDto;
    let mut out = std::collections::BTreeMap::new();
    for (name, x) in dtos {
        if let Some(text) = x.description {
            descriptions.insert(name.clone(), text.into());
        }
        let mut keys = Vec::with_capacity(x.keys.len());
        let mut ok = true;
        if x.keys.is_empty() {
            errs.push(LoadError::semantic(
                src,
                // No span of its own: the constraint has no keys to point at.
                to_span(&serde_saphyr::Location::UNKNOWN),
                format!("exclusion constraint `{}` has no keys", name.shown()),
                "an exclusion constraint needs at least one key",
            ));
            ok = false;
        }
        for key in &x.keys {
            let e = &key.value;
            let as_index = crate::dto::IndexKeyDto {
                column: e.column.clone(),
                expression: e.expression.clone(),
                opclass: e.opclass.clone(),
                collation: e.collation.clone(),
                order: e.order,
                // An exclusion key has no class parameters to declare.
                opclass_parameters: Default::default(),
            };
            let spanned = Spanned {
                value: as_index,
                defined: key.defined,
                referenced: key.referenced,
            };
            let column = parse_index_key(src, &spanned, x.method);
            let operator = e.operator.parse::<pbps_model::OperatorRef>();
            match (column, operator) {
                (Ok(key), Ok(operator)) => keys.push(pbps_model::ExclusionKey { key, operator }),
                (column, operator) => {
                    ok = false;
                    errs.extend(column.err());
                    if let Err(why) = operator {
                        errs.push(
                            LoadError::semantic(
                                src,
                                to_span(&key.defined),
                                format!("invalid exclusion operator: {why}"),
                                "here",
                            )
                            .with_help(
                                "write the operator as its symbol, such as `&&`, `=` or `-|-`",
                            ),
                        );
                    }
                }
            }
        }
        let method = x.method;
        let storage_parameters = storage_parameters_of(
            src,
            &x.storage_parameters,
            &|n, v| pbps_model::storage::canonical_index(method, n, v),
            "a B-tree takes `fillfactor` and `deduplicate_items`, a GiST index `buffering` \
             and `fillfactor`",
            errs,
        );
        let timing = match (x.deferrable, x.initially) {
            (false, None | Some(InitiallyDto::Immediate)) => pbps_model::ExclusionTiming::Immediate,
            (true, None | Some(InitiallyDto::Immediate)) => {
                pbps_model::ExclusionTiming::DeferrableImmediate
            }
            (true, Some(InitiallyDto::Deferred)) => pbps_model::ExclusionTiming::DeferrableDeferred,
            (false, Some(InitiallyDto::Deferred)) => {
                errs.push(LoadError::semantic(
                    src,
                    to_span(
                        &x.keys
                            .first()
                            .map_or(serde_saphyr::Location::UNKNOWN, |k| k.defined),
                    ),
                    format!(
                        "exclusion constraint `{}` is `initially: deferred` but not deferrable",
                        name.shown()
                    ),
                    "the engine refuses a constraint declared INITIALLY DEFERRED that is not DEFERRABLE",
                ));
                ok = false;
                pbps_model::ExclusionTiming::Immediate
            }
        };
        if ok {
            out.insert(
                name,
                pbps_model::ExclusionConstraint {
                    method,
                    keys,
                    include: x.include,
                    filter: x.filter,
                    storage_parameters,
                    timing,
                },
            );
        }
    }
    out
}

/// `created_at`, `created_at desc`, `body jsonb_path_ops`, or all three
/// parts: PostgreSQL's own order, the operator class before the direction.
///
/// A second part that is a direction is the direction; anything else there is
/// an operator class, which has to be a plain identifier. Whether the dialect
/// accepts that class for that column is its validator's question (DEC-1169.1).
fn parse_index_column(src: &SourceFile, v: &Spanned<String>) -> Result<IndexColumn, LoadError> {
    let parts: Vec<&str> = v.value.split_whitespace().collect();
    let bad = |msg: &str| {
        LoadError::semantic(
            src,
            to_span(&v.defined),
            format!("invalid index column: {msg}"),
            msg,
        )
        .with_help("the format is `column`, then an optional operator class, then an optional `asc` or `desc`")
    };
    let direction = |d: &str| {
        if d.eq_ignore_ascii_case("desc") {
            Some(true)
        } else if d.eq_ignore_ascii_case("asc") {
            Some(false)
        } else {
            None
        }
    };
    let opclass = |o: &str| opclass_ref(o).map_err(|why: String| bad(&why));
    let column = |name: &str, opclass: Option<OpClassRef>, descending: bool| IndexColumn {
        key: pbps_model::IndexKey::Column(name.into()),
        descending,
        opclass,
        collation: None,
        opclass_parameters: Default::default(),
    };

    match parts.as_slice() {
        [name] => Ok(column(name, None, false)),
        [name, second] => match direction(second) {
            Some(descending) => Ok(column(name, None, descending)),
            None => Ok(column(name, Some(opclass(second)?), false)),
        },
        [name, class, dir] => match direction(dir) {
            Some(descending) => Ok(column(name, Some(opclass(class)?), descending)),
            None => Err(bad(&format!("`{dir}` is not asc or desc"))),
        },
        _ => Err(bad("wrong number of parts")),
    }
}

/// An operator class as written: a plain identifier, the engine's own class,
/// or a schema-qualified name, which parses and is held for the dialect to
/// refuse until a provider vouches for it (DEC-2448.1). `pg_catalog.x` is the
/// bare `x`.
fn opclass_ref(o: &str) -> Result<OpClassRef, String> {
    if !o.contains(['.', '"']) && !is_opclass_name(o) {
        return Err(format!("`{o}` is not an operator class name"));
    }
    o.parse::<OpClassRef>()
        .map_err(|e| format!("`{o}` is not an operator class name: {e}"))
}

/// A plain identifier, the one shape of bare operator class name this tool accepts.
fn is_opclass_name(o: &str) -> bool {
    let mut chars = o.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `{column: id}` or `{expression: "lower(email)"}`, each with optional
/// `opclass:` and `order:`. An expression is kept verbatim, as a filter is:
/// whether it is one the engine accepts is the dialect's and then the
/// engine's question (DEC-1169.2); here it is only never the empty string.
/// Not "blank" by Rust's whitespace class: PostgreSQL reads a non-breaking
/// space as part of an identifier, so which texts hold no expression is the
/// dialect's lexis to say (DECISIONS 504), and its validator asks it.
/// Storage parameters as written, each in its canonical spelling by
/// `canonical`, and an error for each it refuses (#1441, #1442).
fn storage_parameters_of(
    src: &SourceFile,
    written: &std::collections::BTreeMap<String, Spanned<StorageValueDto>>,
    canonical: &dyn Fn(&str, &str) -> Result<String, String>,
    help: &str,
    errs: &mut Vec<LoadError>,
) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for (parameter, value) in written {
        // A number as it is written in the file, not as YAML read it: the
        // engine reads the spelling, and an `f64` can have lost it (a bare
        // `1e-400` is already 0, which the engine refuses, #1477 review).
        let spelled = || {
            let span = to_span(&value.defined);
            src.text
                .get(span.offset()..span.offset() + span.len())
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        };
        let text = match &value.value {
            StorageValueDto::Bool(b) => b.to_string(),
            StorageValueDto::Int(i) => spelled().unwrap_or_else(|| i.to_string()),
            StorageValueDto::Real(r) => spelled().unwrap_or_else(|| r.to_string()),
            StorageValueDto::Text(t) => t.clone(),
        };
        match canonical(parameter, &text) {
            Ok(spelled) => {
                out.insert(parameter.clone(), spelled);
            }
            Err(why) => errs.push(
                LoadError::semantic(
                    src,
                    to_span(&value.defined),
                    format!("invalid storage parameter: {why}"),
                    "here",
                )
                .with_help(help.to_owned()),
            ),
        }
    }
    out
}

fn parse_index_key(
    src: &SourceFile,
    v: &Spanned<crate::dto::IndexKeyDto>,
    method: pbps_model::IndexMethod,
) -> Result<IndexColumn, LoadError> {
    let bad = |msg: &str| {
        LoadError::semantic(
            src,
            to_span(&v.defined),
            format!("invalid index key: {msg}"),
            msg,
        )
        .with_help(
            "the format is `{column: <name>}` or `{expression: \"...\"}`, with optional \
             `opclass:`, `opclass_parameters:`, `collation:` and `order: asc|desc`",
        )
    };
    let e = &v.value;
    let key = match (&e.column, &e.expression) {
        (Some(column), None) => pbps_model::IndexKey::Column(column.clone()),
        (None, Some(expression)) if expression.is_empty() => {
            return Err(bad("the expression is empty"));
        }
        (None, Some(expression)) => pbps_model::IndexKey::Expression(expression.clone()),
        (Some(_), Some(_)) => return Err(bad("a key names a column or an expression, not both")),
        (None, None) => return Err(bad("a key names a column or an expression")),
    };
    let opclass = e
        .opclass
        .as_deref()
        .map(opclass_ref)
        .transpose()
        .map_err(|why: String| bad(&why))?;
    let collation = e
        .collation
        .as_deref()
        .map(key_collation)
        .transpose()
        .map_err(|why: String| bad(&why))?;
    // A parameter belongs to a class: which ones exist, and their bounds, are the
    // class's family's (DEC-2449.2), so a key with parameters and no class has no
    // family to read them against.
    let mut problems = Vec::new();
    let opclass_parameters = match &opclass {
        Some(class) => storage_parameters_of(
            src,
            &e.opclass_parameters,
            &|n, v| method.policy().canonical_class_parameter(class, n, v),
            "a minmax-multi class takes `values_per_range`, a Bloom class \
             `n_distinct_per_range` and `false_positive_rate`",
            &mut problems,
        ),
        None if e.opclass_parameters.is_empty() => Default::default(),
        None => {
            return Err(bad(
                "`opclass_parameters:` belong to an operator class, so the key names its \
                 `opclass:`",
            ));
        }
    };
    if let Some(first) = problems.into_iter().next() {
        return Err(first);
    }
    Ok(IndexColumn {
        key,
        descending: e.order == Some(crate::dto::IndexOrder::Desc),
        opclass,
        collation,
        opclass_parameters,
    })
}

/// A key's collation as the model holds it: the bare name of a `pg_catalog`
/// collation, with `pg_catalog.` accepted and dropped (DEC-2448.2). A
/// collation of another schema is an object this tool does not manage, so a
/// scratch could lack it, and `default` is what a key already has, so one
/// index has one spelling. Whether the column can be collated at all is the
/// dialect's question.
fn key_collation(text: &str) -> Result<String, String> {
    let name = text.strip_prefix("pg_catalog.").unwrap_or(text);
    if name.is_empty() || name.contains(['.', '"', '\0']) {
        return Err(format!(
            "`collation: {text}` is not the name of a `pg_catalog` collation; a collation of \
             another schema is not supported"
        ));
    }
    if name == "default" {
        return Err("`collation: default` is the collation a key already has; leave it out".into());
    }
    Ok(name.to_owned())
}

/// DTO to domain model for one module.
pub fn convert_module(src: &SourceFile, dto: ModuleDto) -> Result<LoadedModule, Vec<LoadError>> {
    let mut errs = Vec::new();

    // Exactly one leading key names the object, and it is also the kind. Two of
    // them is not a file the tool can guess its way through: which one is the
    // object and which one a stray line is precisely what it cannot know.
    let named: Vec<(ModuleKind, &Spanned<String>)> = [
        (ModuleKind::View, &dto.view),
        (ModuleKind::Procedure, &dto.procedure),
        (ModuleKind::Function, &dto.function),
        (ModuleKind::Trigger, &dto.trigger),
    ]
    .into_iter()
    .filter_map(|(kind, v)| v.as_ref().map(|v| (kind, v)))
    .collect();

    let (kind, name_value) = match named.as_slice() {
        [one] => *one,
        [] => {
            return Err(vec![LoadError::Yaml {
                path: std::path::PathBuf::from(&src.name),
                message: "a declaration file starts with `table:`, `view:`, `procedure:`, \
                          `function:` or `trigger:`"
                    .to_owned(),
            }]);
        }
        many => {
            let kinds: Vec<&str> = many.iter().map(|(k, _)| k.as_str()).collect();
            return Err(vec![LoadError::semantic(
                src,
                to_span(&many[0].1.defined),
                format!(
                    "this file declares {} objects at once: {}",
                    many.len(),
                    kinds.join(", ")
                ),
                "one object per file",
            )]);
        }
    };

    // The declared name, by shape alone: `app.v`, `app.f(int, text)` or, for a
    // trigger, the two-part name that goes with an `on:`. Which shapes this
    // engine allows for this kind is the dialect's answer, checked once the
    // whole schema is loaded (`pbps_dialect::check_module_names`).
    let declared: Option<ModuleId> = match parse_at(src, name_value, "invalid object name") {
        Ok(n) => Some(n),
        Err(e) => {
            errs.push(e.with_help(
                "an object name has the two parts `schema.object`, e.g. `dbo.active_customer`; a \
                 function or procedure may carry its argument types, e.g. `app.f(int, text)`",
            ));
            None
        }
    };

    let mut on = None;
    if let Some(v) = &dto.on {
        match parse_at::<TableName>(src, v, "invalid table name in `on`") {
            Ok(t) => on = Some(t),
            Err(e) => errs.push(e),
        }
    }
    if on.is_some() && kind != ModuleKind::Trigger {
        errs.push(LoadError::semantic(
            src,
            to_span(&name_value.defined),
            format!("a {kind} cannot be `on:` a table; only a trigger names one"),
            "remove the `on:` line",
        ));
    }

    // A trigger's identity is its table plus its own name (ADR-0009 §1,
    // measured: `DROP TRIGGER audit` is a syntax error on PostgreSQL). The
    // file keeps its two lines — `trigger: app.audit` and `on: app.orders` —
    // and they fold into one id here.
    let id: Option<ModuleId> = match (kind, declared, &on) {
        (ModuleKind::Trigger, Some(ModuleId::Named(name)), Some(table)) => {
            // The trigger's schema is not its own: SQL Server puts it in its
            // table's, and PostgreSQL gives it none. Two spellings that
            // disagree are a declaration whose halves mean different things,
            // and dropping one silently is how a trigger ends up managed on a
            // table nobody named.
            if name.schema != table.schema {
                errs.push(LoadError::semantic(
                    src,
                    to_span(&name_value.defined),
                    format!(
                        "trigger `{name}` is on `{table}`, which is in schema `{}`; a trigger \
                         lives in the schema of the table it is on",
                        table.schema,
                        name = name.shown(),
                        table = table.shown()
                    ),
                    format!("name it `{}.{}`", table.schema, name.name),
                ));
                None
            } else {
                Some(ModuleId::Trigger {
                    on: table.clone(),
                    name: name.name,
                })
            }
        }
        (ModuleKind::Trigger, Some(_), None) => {
            errs.push(LoadError::semantic(
                src,
                to_span(&name_value.defined),
                format!(
                    "trigger `{}` does not say which table it is on",
                    name_value.value
                ),
                "add `on: schema.table`",
            ));
            None
        }
        (ModuleKind::Trigger, Some(other), Some(_)) => {
            errs.push(LoadError::semantic(
                src,
                to_span(&name_value.defined),
                format!("`{other}` is not a trigger name", other = other.shown()),
                "a trigger is named `schema.trigger`, with its table in `on:`",
            ));
            None
        }
        (_, Some(ModuleId::Trigger { .. }), _) => {
            errs.push(LoadError::semantic(
                src,
                to_span(&name_value.defined),
                format!("a {kind} name has the two parts `schema.object`"),
                "only a trigger is named for the table it is on",
            ));
            None
        }
        (_, declared, _) => declared,
    };

    let depends_on =
        convert_depends_on(src, dto.depends_on, id.clone().map(Root::Module), &mut errs);

    // Only a routine has an `EXECUTE` privilege to leave standing: a view is
    // selected from and a trigger is not invoked by anyone at all, so the key
    // on either is a decision that would never be acted on. Refused rather
    // than ignored — a line a reader takes for a security control and the
    // tool takes for nothing is the worst of the three readings.
    let public_execute = match &dto.public_execute {
        Some(v) if !matches!(kind, ModuleKind::Procedure | ModuleKind::Function) => {
            errs.push(LoadError::semantic(
                src,
                to_span(&v.defined),
                format!("`public_execute:` is meaningless on a {kind}"),
                "only a procedure or a function has an `EXECUTE` privilege; remove the key",
            ));
            false
        }
        Some(v) => v.value,
        None => false,
    };

    // Only a routine is rebuilt under a check that calls it, and the reason
    // is what the plan shows beside each check left `NOT VALID`, so an empty
    // one is refused rather than shown as nothing (#2563 slice 3).
    let revalidate_skip = match &dto.revalidate {
        Some(r) if !matches!(kind, ModuleKind::Procedure | ModuleKind::Function) => {
            errs.push(LoadError::semantic(
                src,
                to_span(&r.skip.defined),
                format!("`revalidate:` is meaningless on a {kind}"),
                "only a routine's rebuild puts checks back; remove the key",
            ));
            None
        }
        Some(r) if r.skip.value.trim().is_empty() => {
            errs.push(LoadError::semantic(
                src,
                to_span(&r.skip.defined),
                "`revalidate: skip` needs a reason",
                "say why the rows already there need not be checked again",
            ));
            None
        }
        Some(r) => Some(r.skip.value.clone()),
        None => None,
    };

    // Refused rather than ignored, like `public_execute:` above: a line a
    // reader takes for a guarantee and the tool takes for nothing is the
    // worst of the readings. A function's header is the user's text, so the
    // option is written there (DEC-2329.1).
    let schemabinding = match &dto.schemabinding {
        Some(v) if kind != ModuleKind::View => {
            errs.push(LoadError::semantic(
                src,
                to_span(&v.defined),
                format!("`schemabinding:` is meaningless on a {kind}"),
                if kind == ModuleKind::Function {
                    "write `WITH SCHEMABINDING` in the function's own header and remove the key"
                } else {
                    "only a view has the option as a key; remove it"
                },
            ));
            false
        }
        Some(v) => v.value,
        None => false,
    };

    // The same refusal for the indexes of an indexed view: only a view has
    // them, and the dialect decides whether they are valid (DEC-2329.3).
    if kind != ModuleKind::View && (!dto.indexes.is_empty() || dto.clustered.is_some()) {
        errs.push(LoadError::semantic(
            src,
            to_span(&name_value.defined),
            format!("`indexes:` and `clustered:` are meaningless on a {kind}"),
            "only a view can be indexed; remove the keys",
        ));
    }
    let mut index_descriptions = std::collections::BTreeMap::new();
    let indexes = convert_indexes(src, dto.indexes, &mut index_descriptions, &mut errs);
    // A view's index has no place to hold one: refused, never dropped.
    if !index_descriptions.is_empty() {
        errs.push(LoadError::semantic(
            src,
            to_span(&name_value.defined),
            "`description:` on a view's index is not held",
            "only a table's indexes are; remove the key",
        ));
    }

    match (id, errs.is_empty()) {
        (Some(id), true) => Ok(LoadedModule {
            id,
            module: Module {
                kind,
                description: dto.description.map(pbps_model::Text::from),
                options: pbps_model::ModuleOptions {
                    schemabinding,
                    indexes,
                    clustered: dto.clustered,
                },
                definition: dto.definition,
            },
            depends_on,
            public_execute,
            revalidate_skip,
        }),
        _ => Err(errs),
    }
}

/// The integer type a `serial` spelling stands for, or `None` for any other
/// type: PostgreSQL's three and their numbered aliases, bare.
fn serial_type(ty: &ColumnType) -> Option<ColumnType> {
    if ty.is_array() || !ty.args.is_empty() {
        return None;
    }
    let integer = match ty.base.to_ascii_lowercase().as_str() {
        "smallserial" | "serial2" => "smallint",
        "serial" | "serial4" => "integer",
        "bigserial" | "serial8" => "bigint",
        _ => return None,
    };
    Some(ColumnType::new(integer, Vec::new()))
}
