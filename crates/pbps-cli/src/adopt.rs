//! What an adoption writes, and what it leaves out because `validate` would
//! refuse it (#902).
//!
//! `pull` and `init --from` turn a catalog read into declaration files. The
//! reader and the validator are two separate answers to "can a declaration say
//! this?", and wherever they disagree the adoption used to write a project its
//! very next command refused: a PostgreSQL identity whose increment outruns its
//! type (#504), a table or a grant in a schema named `$user` (#705). Teaching
//! the reader each rule the validator has would keep the two in step only
//! until the next rule; asking the validator itself keeps them in step by
//! construction. So an object the validator refuses is left out and named,
//! the way the reader already names what it cannot express, and what is
//! written is then loaded back and put through the same
//! [`crate::declaration_problems`] every other command uses (DECISIONS 141,
//! DEC-902.1).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Context as _;
use pbps_db::catalog::{Limitation, LimitationTarget, Pulled, Unexpressible, UnmanagedModule};
use pbps_dialect::Dialect;
use pbps_model::{ModuleId, ModuleKind, Role, Schema, TableName};

use crate::declaration_file;

/// Catalog presence cannot select code packages for management (DEC-2447.3).
/// Read declarations as well as identities: a hand-authored package is explicit
/// selection even before its first pull has minted an identity. An unreadable
/// project cannot safely be treated as asking for no packages, even with force.
pub(crate) fn extension_scope(
    dir: &Path,
    ids: Option<&pbps_model::IdsFile>,
    named: &[String],
    protected: &[PathBuf],
) -> anyhow::Result<BTreeSet<pbps_model::ObjectLocalName>> {
    let mut scope: BTreeSet<_> = named.iter().map(|name| name.as_str().into()).collect();
    if let Some(ids) = ids {
        scope.extend(ids.extensions.values().cloned());
    }
    match std::fs::symlink_metadata(dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("cannot read existing extension selection"),
        Ok(_) => {
            let root = crate::paths::absolute(dir)?;
            // Force may replace duplicate ordinary declarations/aliases. Read
            // each kind independently instead of requiring a merged old model.
            for path in
                pbps_load::schema_files(dir).context("cannot list existing extension selection")?
            {
                // Proven foreign paths are refused, not parsed or counted as
                // absent selection. Genuine unreadable history still refuses.
                crate::paths::refuse_declaration_path(&path, &root, protected)?;
                let declared = pbps_load::load_file(&path).map_err(|errors| {
                    anyhow::anyhow!(
                        "cannot read existing extension selection:\n{}",
                        errors
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("\n")
                    )
                })?;
                if let pbps_load::LoadedFile::Extension(extension) = declared {
                    scope.insert(extension.name);
                }
            }
        }
    }
    Ok(scope)
}

/// Keep the strict full read, then select declarations before identity minting
/// and publication. Missing selections refuse rather than silently retiring ids.
pub(crate) fn select_extensions(
    schema: &mut Schema,
    scope: &BTreeSet<pbps_model::ObjectLocalName>,
) -> anyhow::Result<Vec<String>> {
    for name in scope {
        anyhow::ensure!(
            schema.extensions.contains_key(name),
            "extension `{}` selected for management is not installed; pull cannot adopt or retire it in the read-only extension phase",
            name.shown()
        );
    }
    let unmanaged: Vec<_> = schema
        .extensions
        .iter()
        .filter(|(name, _)| !scope.contains(*name))
        .map(|(name, definition)| {
            format!(
                "{} {}",
                name.shown(),
                pbps_model::escape::Escaped(&definition.version)
            )
        })
        .collect();
    let notices = match schema.extensions.keys().find(|name| !scope.contains(*name)) {
        Some(name) => {
            let argument = crate::report::shell_arg(name.raw())
                .unwrap_or_else(|| crate::report::placeholder("extension name"));
            vec![
                format!("Installed but not managed: {}", unmanaged.join(", ")),
                format!("To manage one: pbps pull --extension {argument}"),
            ]
        }
        None => Vec::new(),
    };
    schema.extensions.retain(|name, _| scope.contains(name));
    Ok(notices)
}

/// Leaves out a table whose column is of a base type a package provides when
/// that package is not one the pull manages (DEC-2447.12). Reading it would
/// hand a declaration to `plan` that names a type nobody opted in, and `plan`
/// refuses it by name; the pull says the same thing earlier and names the
/// command that opts the package in.
///
/// Run **before** [`leave_out_what_validate_refuses`], with the packages the
/// run manages: a table left out here is then an ordinary left-out table, and
/// that function's cleanup of what hung off it (its triggers, the grants of
/// roles) runs afterwards for it as for any other. Run after it, the
/// triggers stayed behind and the staged check refused the whole write.
pub(crate) fn leave_out_unmanaged_providers(
    pulled: &mut Pulled,
    managed: &BTreeSet<pbps_model::ObjectLocalName>,
    taken_out: &mut TakenOut,
) {
    let mut left: Vec<(TableName, String, String, String)> = Vec::new();
    // No type an extension provides: no column walk to learn it.
    let tables = pulled.schema.tables.iter();
    for (name, table) in tables.filter(|_| !pulled.provided_types.is_empty()) {
        for (column, spec) in &table.columns {
            if let Some(reference) = spec.ty.type_ref()
                && let Some(extension) = pulled.provided_types.get(reference)
                && !managed.contains(extension)
            {
                left.push((
                    name.clone(),
                    column.shown().to_string(),
                    reference.shown().to_string(),
                    extension.raw().to_owned(),
                ));
                break;
            }
        }
    }
    leave_out_unmanaged_classes(pulled, managed);
    for (name, column, ty, extension) in left {
        pulled.schema.tables.remove(&name);
        note_left_out_table(
            &mut pulled.limitations,
            taken_out,
            &name,
            &format!(
                "column `{column}` is of the type `{ty}`, which an unmanaged extension provides"
            ),
        );
        let argument = crate::report::shell_arg(&extension)
            .unwrap_or_else(|| crate::report::placeholder("extension name"));
        pulled.warnings.push(format!(
            "table `{table}` was left out: column `{column}` is of the type `{ty}`, which the \
             extension `{extension}` provides and this project does not manage. To manage it: \
             pbps pull --extension {argument}",
            table = name.shown(),
            extension = pbps_model::escape::Escaped(&extension),
        ));
    }
}

/// What a read of a managed database leaves out for the packages: what `pull`
/// leaves out of the tables it holds (DEC-3286.1). Keeping it recorded an index
/// no declaration has, and the next plan proposed to drop it (#3286).
///
/// Only an index or an exclusion, and only on a table `ids` holds. `pull` leaves
/// a whole table out for a provided type, and such a table has no identity. A
/// partition another tool made has none either, and what it holds of its own
/// must still reach the cut that refuses it (#1533).
pub(crate) fn leave_out_unmanaged_classes_held_by(pulled: &mut Pulled, ids: &pbps_model::IdsFile) {
    if pulled.provided_classes.is_empty() {
        return;
    }
    // Once: every managed read comes here, each staged checkpoint's included.
    let held: BTreeSet<&pbps_model::TableName> = ids.tables.values().collect();
    pulled
        .provided_classes
        .retain(|(table, _), _| held.contains(table));
    leave_out_unmanaged_classes(pulled, &ids.extensions.values().cloned().collect());
}

/// What a left-out part's line says after the part's name, which is how a
/// command knows to say each such line once, whatever the id it travels under.
const LEFT_OUT_PART: &str = "was left out: it uses an operator class or operator";

/// Whether `message` is the line of a part a read left out for an unmanaged
/// package ([`leave_out_unmanaged_classes_held_by`]).
pub(crate) fn is_left_out_part_warning(message: &str) -> bool {
    message.contains(LEFT_OUT_PART)
}

/// The steps that manage `packages` for a part a read leaves out: `pull` opts
/// them in and `baseline` records the part. Without the second, the next read
/// still cuts the part by the recorded identities, which do not name them, and
/// the declaration `pull` wrote reads as an added one (DEC-3286.1).
pub(crate) fn manage_packages_command<'a>(packages: impl IntoIterator<Item = &'a str>) -> String {
    let arguments: Vec<String> = packages
        .into_iter()
        .map(|extension| {
            let argument = crate::report::shell_arg(extension)
                .unwrap_or_else(|| crate::report::placeholder("extension name"));
            format!("--extension {argument}")
        })
        .collect();
    format!(
        "pbps pull {}, then record it with `pbps baseline --reason ...`",
        arguments.join(" ")
    )
}

/// An index, or an exclusion constraint, under a class or operator of a package
/// that is not among `managed` is left out alone and named: the table stands,
/// and `plan` would refuse the declaration that names the class (DEC-2447.14).
fn leave_out_unmanaged_classes(
    pulled: &mut Pulled,
    managed: &BTreeSet<pbps_model::ObjectLocalName>,
) {
    let unmanaged: Vec<_> = pulled
        .provided_classes
        .iter()
        .filter_map(|((table, name), packages)| {
            let missing: Vec<_> = packages
                .iter()
                .filter(|package| !managed.contains(*package))
                .cloned()
                .collect();
            (!missing.is_empty()).then(|| (table.clone(), name.clone(), missing))
        })
        .collect();
    for (table, name, missing) in unmanaged {
        let Some(held) = pulled.schema.tables.get_mut(&table) else {
            continue;
        };
        // Named as what it is: an operator looks the object up by its kind.
        let kind = if held.indexes.remove(&name).is_some() {
            "index"
        } else if held.exclude.remove(&name).is_some() {
            "exclusion constraint"
        } else {
            continue;
        };
        // Its comment is held beside the definition, and would otherwise be
        // recorded for a part the record does not have.
        held.part_descriptions.indexes.remove(&name);
        held.part_descriptions.exclude.remove(&name);
        // Every unmanaged package, so one pull with all of them manages the index.
        let command = manage_packages_command(missing.iter().map(|e| e.raw()));
        let packages: Vec<_> = missing.iter().map(|e| format!("`{}`", e.shown())).collect();
        pulled.warnings.push(format!(
            "{kind} `{index}` on `{table}` {LEFT_OUT_PART} that the extension {packages} \
             provides and this project does not manage. To manage it: {command}",
            index = name.shown(),
            table = table.shown(),
            packages = packages.join(", "),
        ));
    }
}

/// Declares `partitions: external` (#1533) on the parents another tool
/// creates partitions of, and leaves those partitions out of what is written.
///
/// The catalog cannot say who made a partition, so the parents come from
/// two places (DEC-1533.1): pg_partman's own catalog, read here, and the
/// ones the operator names (`pull --partitions-external`). pg_partman's
/// template tables go too: it makes them beside its catalog and outside the
/// extension, and they are its own. Run before the other leave-outs, so a
/// role's grants are narrowed to the tables actually written.
///
/// A partition with parts of its own is refused by name, as `plan` would
/// refuse it: pbps holds an external partition only as its parent makes it.
/// pg_partman installed with its catalog unreadable is an error, not "no
/// parent is pg_partman's".
pub(crate) async fn hand_over_external_partitions(
    conn: &mut pbps_db::Conn,
    pulled: &mut Pulled,
    named: &[pbps_model::TableName],
    taken_out: &mut TakenOut,
) -> anyhow::Result<()> {
    use std::collections::BTreeMap;

    // No engine branch here: SQL Server has no partitioned table in this
    // model, so a named parent is refused below as one pull does not keep,
    // and the maintenance inventory answers that nothing is maintained.
    let parent = |schema: &Schema, name: &pbps_model::TableName| {
        schema
            .tables
            .get(name)
            .is_some_and(|t| t.partition_by.is_some() && t.partition_of.is_none())
    };
    // By parent, why it is external.
    let mut external: BTreeMap<pbps_model::TableName, String> = BTreeMap::new();
    for name in named {
        if !parent(&pulled.schema, name) {
            anyhow::bail!(
                "--partitions-external {name}: this database has no partitioned parent by that \
                 name that pull keeps",
                name = name.shown()
            );
        }
        external.insert(name.clone(), "named with --partitions-external".to_owned());
    }
    let selected = crate::engine::apply_session::selected(conn.driver());
    let maintained = pbps_cli::with_plan_dialect!(&selected, |session| {
        crate::engine::features::partition_maintenance::maintained_partitions(session, conn).await?
    });
    for m in maintained {
        if let Some(template) = &m.template
            && pulled.schema.tables.remove(template).is_some()
        {
            note_left_out_table(
                &mut pulled.limitations,
                taken_out,
                template,
                "it is pg_partman's template table",
            );
            pulled.onboarding_notices.push(format!(
                "table `{template}` was left out: it is pg_partman's template for `{}`",
                m.parent.shown(),
                template = template.shown()
            ));
        }
        if parent(&pulled.schema, &m.parent) {
            external
                .entry(m.parent.clone())
                .or_insert_with(|| "pg_partman maintains it".to_owned());
        } else {
            pulled.warnings.push(format!(
                "pg_partman maintains `{}`, which this pull does not keep as a \
                 partitioned parent; its partitions are not declared external",
                m.parent.shown()
            ));
        }
    }
    let mut refused = Vec::new();
    for (name, why) in &external {
        let partitions: Vec<pbps_model::TableName> = pulled
            .schema
            .tables
            .iter()
            .filter(|(_, t)| t.partition_of.as_ref().is_some_and(|of| &of.parent == name))
            .map(|(n, _)| n.clone())
            .collect();
        for partition in &partitions {
            let own = pbps_diff::own_parts(&pulled.schema.tables[partition]);
            if !own.is_empty() {
                refused.push(format!(
                    "  {partition}, a partition of {name}, holds {} of its own",
                    own.join(", "),
                    partition = partition.shown(),
                    name = name.shown()
                ));
            }
            // What the read could not take in is a part of its own the list
            // above cannot see: a hash index, say (#1833 review).
            for limitation in &pulled.limitations {
                if matches!(&limitation.target,
                    LimitationTarget::Relation(t) if t == partition)
                {
                    refused.push(format!(
                        "  {partition}, a partition of {name}: {}",
                        limitation.detail,
                        partition = partition.shown(),
                        name = name.shown()
                    ));
                }
            }
        }
        // Recorded like any table a pass takes out; only the ones the user NAMED may leave
        // a recorded identity without the refusal. One answer and one reason for the
        // parent, not one for each of its partitions.
        let requested = named.contains(name);
        let reason = format!(
            "it is a partition of `{}`, whose partitions are external ({why})",
            name.shown()
        );
        for partition in &partitions {
            pulled.schema.tables.remove(partition);
            taken_out.leave_out(partition, &reason, requested);
        }
        if let Some(by) = pulled
            .schema
            .tables
            .get_mut(name)
            .and_then(|t| t.partition_by.as_mut())
        {
            by.external = true;
        }
        pulled.onboarding_notices.push(format!(
            "table `{name}`: its partitions are external ({why}), so its {} partition(s) are not \
             declared",
            partitions.len(),
            name = name.shown()
        ));
    }
    if !refused.is_empty() {
        anyhow::bail!(
            "these partitions of parents whose partitions are external hold parts of their own, \
             which pbps would neither compare nor keep; drop them from the partitions, or pull \
             without declaring the parent's partitions external:\n{}",
            refused.join("\n")
        );
    }
    Ok(())
}

/// Records why a table is no longer in `pulled.schema`, where a recorded identity of it is
/// read: `pull` refuses to publish the absence of a table that exists and was left out, as
/// it would a dropped one (DEC-3498.2). Warnings and notices stay each pass's own.
///
/// The one deliberate exception is the loop of [`hand_over_external_partitions`] that takes a
/// parent's partitions out: there the user asked, in the open, for them to leave the
/// declarations (`--partitions-external`), and a partition the project holds is then a drop
/// decision to be recorded (DEC-1533.1), not a table hidden from the pull.
fn note_left_out_table(
    limitations: &mut Vec<Limitation>,
    taken_out: &mut TakenOut,
    name: &TableName,
    why: &str,
) {
    limitations.push(Limitation {
        target: LimitationTarget::Relation(name.clone()),
        detail: why.to_owned(),
    });
    taken_out.leave_out(name, why, false);
}

/// Why a pass took a table out of the pull, and whether the user asked for it by name.
#[derive(Debug)]
struct Gone {
    why: String,
    /// Handed over by `--partitions-external <parent>`: the user asked, in the open, for the
    /// partitions to leave the declarations, so a recorded one is a drop decision to be
    /// recorded (DEC-1533.1), not a table hidden from the pull. Carried as that fact, never
    /// inferred from the absence of a limitation.
    requested: bool,
}

/// Every table an adoption pass took out of the pull, with why, recorded at the site that
/// records it (DEC-3498.2): never read back out of the reason's text. What
/// [`name_keys_to_left_out_tables`] and the refusal of a recorded identity both answer from, so
/// a key to a table the READER did not hand over is never this pass's to judge. Filled by
/// [`note_left_out_table`] and the loop that takes partitions out by request. The reason is
/// carried because not every table has a warning of its own, so the key's warning says it
/// itself.
#[derive(Debug, Default)]
pub(crate) struct TakenOut {
    gone: BTreeMap<TableName, Gone>,
}

impl TakenOut {
    /// The ONE record of a table a pass took out: what the refusal of a recorded identity of
    /// it (DEC-3498.2) and the key warning both answer from, so no pass has to remember to
    /// feed two places.
    fn leave_out(&mut self, name: &TableName, why: &str, requested: bool) {
        let why = why.to_owned();
        self.gone.insert(name.clone(), Gone { why, requested });
    }
}

/// What the pull left out of a name that has a recorded identity, each with its reason:
/// hidden, not absent (DEC-3498.2). The candidates are found first, by what the pull itself
/// holds; the recorded names and the module names are indexed only when there is a
/// candidate to look up, and then once, so neither the ordinary repeat pull nor a
/// limitation on a table the pull holds (an index it could not express) costs an index.
pub(crate) fn left_out_of_recorded(
    pulled: &Pulled,
    ids: &pbps_model::ids::IdsFile,
    taken_out: &TakenOut,
) -> pbps_diff::LeftOut {
    let mut left_out = pbps_diff::LeftOut::default();
    let mut types = Vec::new();
    let mut tables = Vec::new();
    for limitation in &pulled.limitations {
        match &limitation.target {
            LimitationTarget::Type(target) if !ids.types.is_empty() => {
                types.push((target, &limitation.detail));
            }
            // A READER's omission only: a table a pass took out is answered from the one
            // record below, whether or not the pass also wrote a limitation. And only of
            // the whole table: a limitation on a table the pull holds names a part of it,
            // which leaves nothing out to refuse.
            LimitationTarget::Relation(table)
                if !ids.tables.is_empty()
                    && !pulled.schema.tables.contains_key(table)
                    && !taken_out.gone.contains_key(table) =>
            {
                tables.push((table, &limitation.detail));
            }
            LimitationTarget::Type(_)
            | LimitationTarget::Relation(_)
            | LimitationTarget::Search(_)
            | LimitationTarget::SharedModule(_)
            | LimitationTarget::Module(_)
            | LimitationTarget::UnnameableModule(_) => {}
        }
    }
    // Every table a pass took out, except the ones the user handed over by name.
    let gone: Vec<_> = (taken_out.gone.iter())
        .filter(|(_, gone)| !gone.requested && !ids.tables.is_empty())
        .collect();
    let said = |why: &mut String, detail: &str| {
        if !why.is_empty() {
            why.push_str("; ");
        }
        why.push_str(detail);
    };
    if !types.is_empty() {
        let recorded: BTreeMap<(&str, &str), &pbps_model::TypeRef> = ids
            .types
            .values()
            .map(|name| ((name.schema(), name.name()), name))
            .collect();
        for (target, detail) in types {
            if let Some(name) = recorded.get(&(target.schema.as_str(), target.name.as_str())) {
                said(left_out.types.entry((*name).clone()).or_default(), detail);
            }
        }
    }
    if !tables.is_empty() || !gone.is_empty() {
        let recorded: BTreeSet<&TableName> = ids.tables.values().collect();
        let modules = module_names(pulled);
        let refused = |table: &TableName| recorded.contains(table) && !modules.contains(table);
        for (table, detail) in tables {
            if refused(table) {
                said(left_out.tables.entry(table.clone()).or_default(), detail);
            }
        }
        for (table, gone) in gone {
            if refused(table) {
                left_out.tables.insert(table.clone(), gone.why.clone());
            }
        }
    }
    left_out
}

/// Relations share one namespace, so a `Relation` limitation speaks of a left-out TABLE
/// exactly when no module of that name is known to the pull: held (`schema.modules`, as
/// `Named`: a routine or trigger is in no relation namespace) or unmanaged
/// (`unmanaged_modules`). A view, which a recorded table's name may have been handed to, is
/// then never taken for the table it replaced (DEC-3498.2). Built once per pull.
fn module_names(pulled: &Pulled) -> BTreeSet<TableName> {
    let held = pulled.schema.modules.keys().filter_map(|id| match id {
        ModuleId::Named(name) => Some(name.clone()),
        ModuleId::Routine(_) | ModuleId::Trigger { .. } => None,
    });
    let unmanaged = pulled
        .unmanaged_modules
        .iter()
        .filter_map(|m| match &m.target {
            LimitationTarget::Relation(name) | LimitationTarget::SharedModule(name) => {
                Some(name.clone())
            }
            LimitationTarget::Type(_)
            | LimitationTarget::Search(_)
            | LimitationTarget::Module(_)
            | LimitationTarget::UnnameableModule(_) => None,
        });
    held.chain(unmanaged).collect()
}

/// Leaves out a type the dialect refuses, and what cannot stand without it: a domain
/// over it, a table with a column of it, and what those carry in turn (#3498). Named
/// with the type each one needed (DEC-3498.1).
///
/// First, so that a table left out here is an ordinary left-out table: the passes
/// after this one take what hung off it (a partition, a trigger, a role's grants).
/// Writing the dependents with a type that is not declared would be refused by the
/// staged check, and so would the whole pull.
fn leave_out_refused_types(pulled: &mut Pulled, dialect: &dyn Dialect, taken_out: &mut TakenOut) {
    let schema = &mut pulled.schema;
    // Each type left out, with what made it so.
    let mut gone = BTreeMap::new();
    for (name, definition) in &schema.types {
        let why = rendered(dialect.validate_type(name, definition));
        if !why.is_empty() {
            gone.insert(
                name.clone(),
                format!(
                    "`pbps validate` refuses its declaration — {}",
                    why.join("; ")
                ),
            );
        }
    }
    if gone.is_empty() {
        return; // the usual pull: no domain index, no walk over every column
    }
    // The domains next, walked from each type left out through the domains over it (an
    // index from a base type to them, built once), so that a domain over a domain is as
    // dependent as the first, whichever order its names sort in, and the work is one visit
    // per domain however long the chain is.
    let mut over: BTreeMap<&pbps_model::TypeRef, Vec<&pbps_model::TypeRef>> = BTreeMap::new();
    for (name, definition) in &schema.types {
        if let pbps_model::ManagedType::Domain { base, .. } = definition
            && let Some(base) = base.type_ref()
        {
            over.entry(base).or_default().push(name);
        }
    }
    let mut queue: Vec<pbps_model::TypeRef> = gone.keys().cloned().collect();
    let mut dependents = BTreeMap::new();
    while let Some(needed) = queue.pop() {
        for name in over.get(&needed).into_iter().flatten() {
            if gone.contains_key(*name) || dependents.contains_key(*name) {
                continue;
            }
            dependents.insert(
                (*name).clone(),
                format!(
                    "it is a domain over the type `{}`, which was left out",
                    needed.shown()
                ),
            );
            queue.push((*name).clone());
        }
    }
    gone.extend(dependents);
    let left: Vec<_> = schema
        .tables
        .iter()
        .filter_map(|(name, table)| {
            table.columns.iter().find_map(|(column, spec)| {
                let needed = spec
                    .ty
                    .type_ref()
                    .filter(|needed| gone.contains_key(*needed))?;
                Some((
                    name.clone(),
                    format!(
                        "column `{}` is of the type `{}`, which was left out",
                        column.shown(),
                        needed.shown()
                    ),
                ))
            })
        })
        .collect();
    for (name, why) in gone {
        schema.types.remove(&name);
        schema.type_descriptions.remove(&name);
        pulled
            .warnings
            .push(format!("type `{}` was left out: {why}", name.shown()));
        // Where a type the catalog could not read is recorded, so a recorded identity of
        // it is refused with this reason and not read as an absence (DEC-3498.1).
        pulled.limitations.push(Limitation {
            target: LimitationTarget::Type(TableName::new(name.schema(), name.name())),
            detail: why,
        });
    }
    for (name, why) in left {
        schema.tables.remove(&name);
        note_left_out_table(&mut pulled.limitations, taken_out, &name, &why);
        pulled
            .warnings
            .push(format!("table `{}` was left out: {why}", name.shown()));
    }
}

/// Takes out of `pulled.schema` every object the dialect's validation
/// refuses, and records each one where the adoption already reports what it
/// left behind: a table in `warnings`, a module in `unmanaged_modules`, a
/// grant in `unexpressible`, a role in `warnings`.
///
/// Per object, not per schema, because the alternative is what `init --from`
/// did: refuse the whole adoption over one table in a schema nobody uses. An
/// object left out is one the operator can see and settle; an adoption that
/// wrote nothing is one they cannot start from.
///
/// Only the questions one object can answer are asked here. The whole-schema
/// ones — two names that collide, a dependency on a missing module — have no
/// single object to blame, so they stay with [`check_staged`], which refuses
/// the write instead.
pub(crate) fn leave_out_what_validate_refuses(
    pulled: &mut Pulled,
    dialect: &dyn Dialect,
    taken_out: &mut TakenOut,
) {
    let schema = &mut pulled.schema;
    // No `..`: a new kind must say here whether `validate` can refuse it (#2878). Witness
    // only: the passes below read the kinds through `schema`, which they also mutate.
    let Schema {
        // Used below.
        tables: _,
        sequences: _,
        modules: _,
        roles: _,
        types: _,
        // Not asked here today.
        search: _,
        extensions: _,
        // A type's comment goes with its type (below).
        type_descriptions: _,
    } = &*schema;
    leave_out_refused_types(pulled, dialect, taken_out);
    let schema = &mut pulled.schema;

    let refused: Vec<_> = schema
        .tables
        .iter()
        .filter_map(|(name, table)| {
            let why =
                rendered(dialect.validate_table_in_schema(name, table, Default::default(), schema));
            (!why.is_empty()).then(|| (name.clone(), why))
        })
        .collect();
    for (name, why) in refused {
        schema.tables.remove(&name);
        note_left_out_table(
            &mut pulled.limitations,
            taken_out,
            &name,
            &format!(
                "`pbps validate` refuses its declaration — {}",
                why.join("; ")
            ),
        );
        pulled.warnings.push(format!(
            "table `{name}` was left out: `pbps validate` refuses its declaration — {}",
            why.join("; "),
            name = name.shown()
        ));
    }
    // A standalone sequence is its own object (#2721): the one whose declaration `validate`
    // would refuse, an increment beyond its span say, is left out alone and named.
    let refused_sequences: Vec<_> = schema
        .sequences
        .iter()
        .filter_map(|(name, sequence)| {
            let why = rendered(dialect.validate_sequence(name, sequence, schema));
            (!why.is_empty()).then(|| (name.clone(), why))
        })
        .collect();
    for (name, why) in refused_sequences {
        schema.sequences.remove(&name);
        pulled.warnings.push(format!(
            "sequence `{name}` was left out: `pbps validate` refuses its declaration — {}; a \
             table default that calls it now names an object the declarations do not hold",
            why.join("; "),
            name = name.shown()
        ));
    }
    // A partition whose own checks or indexes `validate` refuses takes its
    // whole tree: a tree is read whole or not at all (#1170), and a parent
    // written without one of its partitions would refuse that partition as
    // undeclared on the next plan (#1577).
    let refused_partitions: Vec<_> = schema
        .tables
        .iter()
        .filter_map(|(name, table)| {
            let of = table.partition_of.as_ref()?;
            let parent = schema.tables.get(&of.parent)?;
            let why = rendered(dialect.validate_partition(name, table, parent));
            (!why.is_empty()).then(|| (name.clone(), of.parent.clone(), why))
        })
        .collect();
    for (name, parent, why) in refused_partitions {
        if schema.tables.remove(&parent).is_some() {
            note_left_out_table(
                &mut pulled.limitations,
                taken_out,
                &parent,
                &format!("`pbps validate` refuses its partition `{}`", name.shown()),
            );
            pulled.warnings.push(format!(
                "table `{parent}` was left out with its partitions: `pbps validate` refuses its \
                 partition `{name}` — {}",
                why.join("; "),
                parent = parent.shown(),
                name = name.shown()
            ));
        }
    }
    // A partition the read could not take all of its own in, such as a `DEFERRABLE`
    // foreign key or a hash index, does not take its tree out (DEC-3285.1, which
    // replaces DEC-2072.1): the reader named the part and left it out, and the
    // limitation on the partition refuses the later commands by name, as one on a
    // plain table does. Leaving the tree out instead deleted the declarations of a
    // managed tree for one part it cannot hold, and `pull` then asked for a
    // `drop-table` the database never had.
    // A partition goes with its parent (#1170): written alone it would name
    // a parent the declarations do not have, which the whole-schema check
    // refuses for the whole write.
    let orphans: Vec<_> = schema
        .tables
        .iter()
        .filter_map(|(name, table)| {
            let of = table.partition_of.as_ref()?;
            (!schema.tables.contains_key(&of.parent)).then(|| (name.clone(), of.parent.clone()))
        })
        .collect();
    for (name, parent) in orphans {
        schema.tables.remove(&name);
        note_left_out_table(
            &mut pulled.limitations,
            taken_out,
            &name,
            &format!(
                "it is a partition of `{}`, which was left out",
                parent.shown()
            ),
        );
        pulled.warnings.push(format!(
            "table `{name}` was left out: it is a partition of `{parent}`, which was left out",
            name = name.shown(),
            parent = parent.shown()
        ));
    }

    // Every table is out that will be: what hangs off one is settled once, here, whichever
    // pass took it (a pass before this function, or one above).
    name_keys_to_left_out_tables(pulled, taken_out);
    let schema = &mut pulled.schema;

    let refused: Vec<_> = schema
        .modules
        .iter()
        .filter_map(|(id, module)| {
            // In the schema, as `validate` asks: a SQLite trigger is also held
            // to what it is on (DEC-3093.7), and one that fails there is this
            // module's alone to leave out.
            let why = rendered(dialect.validate_module_in_schema(id, module, schema));
            (!why.is_empty()).then(|| (id.clone(), module.kind, why.join("; ")))
        })
        .collect();
    for (id, kind, why) in refused {
        schema.modules.remove(&id);
        pulled.unmanaged_modules.push(UnmanagedModule {
            kind: kind.as_str(),
            target: LimitationTarget::module(id),
            why: format!("`pbps validate` refuses its declaration — {why}"),
        });
    }

    // A trigger whose table is not among the declarations is refused by
    // `module::check_names`, and the table leaving is the usual way one gets
    // there: its trigger goes with it, rather than stopping the whole write.
    let orphaned: Vec<_> = schema
        .modules
        .iter()
        .filter_map(|(id, module)| match id {
            ModuleId::Trigger { on, .. }
                if module.kind == ModuleKind::Trigger && !a_trigger_target(schema, on) =>
            {
                Some((id.clone(), on.clone()))
            }
            ModuleId::Trigger { .. } | ModuleId::Named(_) | ModuleId::Routine(_) => None,
        })
        .collect();
    for (id, on) in orphaned {
        schema.modules.remove(&id);
        pulled.unmanaged_modules.push(UnmanagedModule {
            kind: ModuleKind::Trigger.as_str(),
            target: LimitationTarget::module(id),
            why: format!(
                "its table `{on}` is not among the declarations this adoption wrote",
                on = on.shown()
            ),
        });
    }

    // Roles last: which grants survive depends on which objects did.
    let mut probe = schema.clone();
    probe.roles.clear();
    let names: Vec<pbps_model::RoleName> = schema.roles.keys().cloned().collect();
    for name in names {
        let role = schema.roles.get_mut(&name).expect("listed above");
        // Validation judges the declaration pull writes, not its internal ACL
        // marker. Removing a whole target here would also lose its INSERT.
        role.grants = role
            .declarable_grants()
            .map(|(target, permissions)| (target.clone(), permissions))
            .collect();
        let (left_out, whole) = narrow_role(&name, role, &mut probe, dialect);
        pulled.unexpressible.extend(left_out);
        if let Some(why) = whole {
            schema.roles.remove(&name);
            pulled.warnings.push(format!(
                "role `{name}` was left out: `pbps validate` refuses its declaration — {why}",
                name = name.shown(),
            ));
        }
    }
}

/// Names, on the table that stays, each foreign key to a table an adoption pass took out. The
/// key itself is KEPT as the database holds it (#3498 rounds 6 and 7, DEC-3498.3).
///
/// An adoption pass is a decision of this pull alone: `baseline`, `plan` and every other
/// command read the catalog again and know nothing of it. Leaving a whole table out is safe
/// for all of them (an undeclared, unrecorded table is simply unmanaged); editing a table that
/// STAYS is not, since that table is managed and the other reads still see the key, so the
/// baseline would record it and the next `plan` would propose to drop a live constraint
/// nobody asked to drop (measured). A reader's own omission is consistent because the reader
/// drops the key in every read. So the key stays, and the pull says what follows from it.
///
/// Only keys to the tables the passes took out, recorded where a table is taken out
/// (`taken_out.gone`), not read off the schema: a key the reader kept to a table it never
/// handed over is none of this pass's. The record is one a pass makes anyway to refuse a
/// recorded identity of the table (DEC-3498.2), so a future pass is covered by recording its
/// reason; a snapshot of the names on entry would miss the passes before the one holding this
/// call. After the last pass that takes a table out, beside the triggers and grants of the
/// same kind.
fn name_keys_to_left_out_tables(pulled: &mut Pulled, taken_out: &TakenOut) {
    if taken_out.gone.is_empty() {
        return;
    }
    let mut named = Vec::new();
    for (name, table) in &pulled.schema.tables {
        for (key, foreign) in &table.foreign_keys {
            let target = &foreign.references_table;
            if let Some(Gone { why, .. }) = taken_out.gone.get(target)
                && !pulled.schema.tables.contains_key(target)
            {
                named.push((
                    name.clone(),
                    format!(
                        "foreign key `{}` on `{}` references the table `{}`, which this pull \
                         left out ({why}). The key is kept as the database holds it, so these \
                         declarations cannot be built on an empty database until it can be \
                         declared.",
                        key.shown(),
                        name.shown(),
                        target.shown(),
                    ),
                ));
            }
        }
    }
    // A notice, not a warning: the key is KEPT, so nothing was left out for it, and the summary
    // counts what could not be expressed (the table itself was counted, once, by its pass).
    for (name, detail) in named {
        pulled.onboarding_notices.push(detail.clone());
        pulled.limitations.push(Limitation {
            target: LimitationTarget::Relation(name),
            detail,
        });
    }
}

/// Leaves out a cluster role this database grants nothing to, on a dialect
/// that does not manage roles (#690).
///
/// A PostgreSQL role is a cluster object: pbps manages what it is granted in
/// *this* database, never whether it exists (ADR-0010 §3, DECISIONS 211).
/// Introspection reads every role in the cluster, so an adoption kept them
/// all, each as a grantless declaration with a uid of its own. Measured on
/// the live 18.6 server, an empty database pulled thousands of them. Each one
/// then became a declared role the next `plan --db` requires to exist, so an
/// unrelated `DROP ROLE` elsewhere in the cluster refused a project that never
/// chose to manage it.
///
/// The line is `bootstrap`'s: `dialect.manages_roles() ||
/// !role.grants.is_empty()`. A role left out stays unmanaged, where a later
/// declaration can still take it over deliberately (DECISIONS 377, 421). Run
/// after [`leave_out_what_validate_refuses`], so a role whose every grant was
/// left out as unexpressible goes too.
pub(crate) fn leave_out_cluster_roles_without_grants(pulled: &mut Pulled, dialect: &dyn Dialect) {
    if dialect.manages_roles() {
        return;
    }
    pulled
        .schema
        .roles
        .retain(|_, role| !role.grants.is_empty());
}

/// Whether a trigger on `on` has somewhere to be: the rule
/// `module::check_names` applies, a table or a view.
fn a_trigger_target(schema: &Schema, on: &pbps_model::ObjectName) -> bool {
    schema.tables.contains_key(on)
        || schema
            .modules
            .iter()
            .any(|(id, m)| m.kind == ModuleKind::View && id.referenced_name().as_ref() == Some(on))
}

/// Takes out of `role` the grants that carry its problems, one at a time,
/// and returns them as unexpressible permissions — plus the reason the role
/// itself is refused, if it still is with every grant gone.
///
/// A grant is judged by what removing it fixes, not by validating it alone:
/// some rules are about the grants together — PostgreSQL's "a grant in a
/// schema needs `usage` on it" — and a grant validated on its own would fail
/// that rule for want of the `usage` its role does hold.
fn narrow_role(
    name: &pbps_model::RoleName,
    role: &mut Role,
    probe: &mut Schema,
    dialect: &dyn Dialect,
) -> (Vec<Unexpressible>, Option<String>) {
    let mut left_out = Vec::new();
    let mut problems = role_problems(name, role, probe, dialect);
    // Repeated until a pass changes nothing: a grant whose removal fixes
    // nothing on the first pass can be the one left carrying a problem once
    // another has gone.
    loop {
        if problems.is_empty() {
            return (left_out, None);
        }
        let mut changed = false;
        let targets: Vec<_> = role.grants.keys().cloned().collect();
        for target in targets {
            let permissions = role.grants.remove(&target).expect("listed above");
            let after = role_problems(name, role, probe, dialect);
            if after.len() < problems.len() {
                let fixed: Vec<&str> = problems
                    .iter()
                    .filter(|p| !after.contains(p))
                    .map(String::as_str)
                    .collect();
                let words: Vec<&str> = permissions.iter().map(|p| p.as_str()).collect();
                left_out.push(Unexpressible {
                    role: name.to_owned(),
                    target: Some(target.clone()),
                    what: format!(
                        "role `{name}`: {} on `{target}` was left out: `pbps validate` refuses \
                         it — {}",
                        words.join(", "),
                        fixed.join("; "),
                        target = target.shown(),
                        name = name.shown(),
                    ),
                });
                problems = after;
                changed = true;
                if problems.is_empty() {
                    return (left_out, None);
                }
            } else {
                role.grants.insert(target, permissions);
            }
        }
        if !changed {
            break;
        }
    }
    // No single grant carries what is left. If the role is refused with none
    // at all, the role is the problem; otherwise it is a combination this
    // cannot attribute, and the staged check refuses the write over it.
    let bare = Role {
        description: role.description.clone(),
        grants: Default::default(),
    };
    let own = role_problems(name, &bare, probe, dialect);
    if own.is_empty() {
        return (left_out, None);
    }
    for (target, permissions) in std::mem::take(&mut role.grants) {
        let words: Vec<&str> = permissions.iter().map(|p| p.as_str()).collect();
        left_out.push(Unexpressible {
            role: name.to_owned(),
            what: format!(
                "role `{name}`: {} on `{target}` was left out with the role",
                words.join(", "),
                target = target.shown(),
                name = name.shown(),
            ),
            target: Some(target),
        });
    }
    (left_out, Some(own.join("; ")))
}

/// Every problem `declaration_problems` would report about this one role:
/// the dialect's rules and the model's grant-target rule, which needs the
/// schema's tables and modules but none of its other roles.
fn role_problems(
    name: &pbps_model::RoleName,
    role: &Role,
    probe: &mut Schema,
    dialect: &dyn Dialect,
) -> Vec<String> {
    let mut out = rendered(dialect.validate_role(name, role, probe));
    probe.roles.insert(name.to_owned(), role.clone());
    out.extend(pbps_model::role::check(probe));
    probe.roles.clear();
    out
}

/// How the closing line of a pull counts one kind of object.
///
/// Answered once per kind and walked with [`pbps_model::each_kind!`], so a kind added to
/// `Schema` does not compile until it says whether the line names it: the line once counted
/// four kinds of seven, and said so of a pull that had written a sequence, a text search
/// object and a role (#2878, #3498).
trait Counted: pbps_model::kinds::SchemaKind {
    /// What the line calls the objects of the kind.
    const NOUN: &'static str;
    /// The place of a kind the line has always named, which it names even at none; `None`
    /// for a kind it names only when the pull wrote one, after those, in the order of the
    /// kind list.
    const ALWAYS: Option<u8>;
}

impl Counted for pbps_model::kinds::Tables {
    const NOUN: &'static str = "table(s)";
    const ALWAYS: Option<u8> = Some(0);
}

impl Counted for pbps_model::kinds::Modules {
    const NOUN: &'static str = "module(s)";
    const ALWAYS: Option<u8> = Some(1);
}

impl Counted for pbps_model::kinds::Types {
    const NOUN: &'static str = "type(s)";
    const ALWAYS: Option<u8> = Some(2);
}

impl Counted for pbps_model::kinds::Extensions {
    const NOUN: &'static str = "extension(s)";
    const ALWAYS: Option<u8> = Some(3);
}

// A kind a pull rarely writes is named only when it wrote one: "0 role(s)" in the line of
// every pull of tables would be noise beside the four the line has always counted.
impl Counted for pbps_model::kinds::Search {
    const NOUN: &'static str = "text search object(s)";
    const ALWAYS: Option<u8> = None;
}

impl Counted for pbps_model::kinds::Sequences {
    const NOUN: &'static str = "sequence(s)";
    const ALWAYS: Option<u8> = None;
}

impl Counted for pbps_model::kinds::Roles {
    const NOUN: &'static str = "role(s)";
    const ALWAYS: Option<u8> = None;
}

/// The line `pull` ends its report of what it wrote with: every kind the pull wrote, counted
/// from the schema that was written. A pull of tables, modules, types and extensions alone
/// reads as it always did.
pub(crate) fn pulled_line(schema: &Schema, dir: &Path) -> String {
    let mut counted: Vec<(u8, String)> = Vec::new();
    pbps_model::each_kind!(|K| {
        let objects = <K as pbps_model::kinds::SchemaKind>::of(schema).len();
        if objects > 0 || <K as Counted>::ALWAYS.is_some() {
            // The sort is stable: the kinds that are named only when written keep the order of
            // the kind list, after the four that always are.
            counted.push((
                <K as Counted>::ALWAYS.unwrap_or(u8::MAX),
                format!("{objects} {}", <K as Counted>::NOUN),
            ));
        }
    });
    counted.sort_by_key(|(place, _)| *place);
    let mut names: Vec<String> = counted.into_iter().map(|(_, text)| text).collect();
    // `names` is never empty: four kinds are named at none.
    let last = names.pop().unwrap_or_default();
    format!(
        "Pulled {} and {last} into `{}`.",
        names.join(", "),
        dir.display()
    )
}

fn rendered(errors: Vec<pbps_dialect::DialectError>) -> Vec<String> {
    errors.iter().map(ToString::to_string).collect()
}

/// Writes `schema` into `dir` as declaration files, one per object, and
/// returns the paths written. `dir` must exist.
///
/// One writer for `pull`, for its staged check, and for `init`'s staging:
/// the files a check loaded have to be the files the command writes.
pub(crate) fn write_declarations(
    dir: &Path,
    schema: &Schema,
    public_execute: &pbps_model::PublicExecute,
) -> anyhow::Result<BTreeSet<PathBuf>> {
    write_declarations_with_deps(dir, schema, public_execute, &Default::default())
}

/// Historical exports also retain the ordering annotations recorded beside
/// the schema. Pull has no such annotations and continues to pass none.
///
/// Each file gets the edges whose owner it declares, the same rule the loader
/// holds a file to, so what is written loads back to what was exported
/// (DEC-2469.8). An owner no declaration holds has no file to go in: that is
/// refused by name, never written as if there were nothing to write.
pub(crate) fn write_declarations_with_deps(
    dir: &Path,
    schema: &Schema,
    public_execute: &pbps_model::PublicExecute,
    deps: &pbps_model::object_ref::ObjectDeps,
) -> anyhow::Result<BTreeSet<PathBuf>> {
    use pbps_load::SpelledDeps;
    use pbps_model::diagnostic::Declaration;
    use pbps_model::object_ref::{ObjectDeps, Registry};
    // No `..`: a new kind must say here that it is written to a file (#2878).
    let Schema {
        tables,
        types,
        type_descriptions,
        search,
        sequences,
        extensions,
        modules,
        roles,
    } = schema;
    let registry = Registry::new(schema);
    let mut owned: BTreeMap<Declaration, ObjectDeps> = BTreeMap::new();
    for (owner, targets) in &deps.0 {
        let declaration = registry
            .declaration(owner)
            .map_err(|problem| anyhow::anyhow!("an annotation cannot be written: {problem}"))?;
        owned
            .entry(declaration.clone())
            .or_default()
            .0
            .push((owner.clone(), targets.clone()));
    }
    let none = ObjectDeps::default();
    // Spelled against this schema, which is the whole project being written:
    // what loads back from these files must be the reference that was written.
    let of = |declaration: &Declaration| {
        SpelledDeps::new(&registry, owned.get(declaration).unwrap_or(&none))
    };
    // Before the first file: two declarations whose names differ only in case
    // encode to filenames that differ only in case, and a filesystem that
    // ignores case would keep one of each — the second silently written over
    // the first, with the identity file naming both (DECISIONS 135).
    declaration_file::refuse_folded_paths(&declaration_file::paths_of(dir, schema)?)?;
    let mut written = BTreeSet::new();
    if !extensions.is_empty() {
        std::fs::create_dir_all(dir.join("extensions"))?;
    }
    for (name, definition) in extensions {
        let path = declaration_file::extension_path(dir, name);
        std::fs::write(&path, pbps_load::render_extension(name, definition))
            .with_context(|| format!("cannot write `{}`", path.display()))?;
        written.insert(path);
    }
    for (name, definition) in types {
        let path = declaration_file::type_path(dir, name)?;
        std::fs::write(
            &path,
            pbps_load::render_type_with_value_renames(
                name,
                definition,
                &[],
                &BTreeMap::new(),
                &of(&Declaration::Type(name.clone())),
                &type_descriptions.get(name).cloned().unwrap_or_default(),
            ),
        )
        .with_context(|| format!("cannot write `{}`", path.display()))?;
        written.insert(path);
    }
    for (name, definition) in search {
        let path = declaration_file::search_path(dir, name)?;
        std::fs::write(&path, pbps_load::render_search(name, definition, &[]))
            .with_context(|| format!("cannot write `{}`", path.display()))?;
        written.insert(path);
    }
    for (name, definition) in sequences {
        let path = declaration_file::sequence_path(dir, name)?;
        std::fs::write(&path, pbps_load::render_sequence(name, definition))
            .with_context(|| format!("cannot write `{}`", path.display()))?;
        written.insert(path);
    }
    for (name, table) in tables {
        // A partition is written in its parent's file (#1170).
        if table.partition_of.is_some() {
            continue;
        }
        let partitions: Vec<(&pbps_model::TableName, &pbps_model::Table)> = tables
            .iter()
            .filter(|(_, t)| t.partition_of.as_ref().is_some_and(|p| &p.parent == name))
            .collect();
        let path = declaration_file::path(dir, name, None)?;
        // The parent's file also holds the edges its partitions own (#1170).
        let mut own = owned
            .get(&Declaration::Table(name.clone()))
            .unwrap_or(&none)
            .clone();
        for (child, _) in &partitions {
            let child = Declaration::Table((*child).clone());
            own.0
                .extend(owned.get(&child).unwrap_or(&none).0.iter().cloned());
        }
        let own = SpelledDeps::new(&registry, &own);
        std::fs::write(
            &path,
            pbps_load::render_partitioned(name, table, &partitions, &[], None, &own),
        )
        .with_context(|| format!("cannot write `{}`", path.display()))?;
        written.insert(path);
    }
    // Modules go into files of their own, named for the kind as well as the
    // object: a view and a table cannot collide in the database, so they must
    // not collide on disk either (ADR-0002).
    for (id, module) in modules {
        let path = declaration_file::module_path(dir, id, module.kind)?;
        std::fs::write(
            &path,
            pbps_load::render_module(
                id,
                module,
                &of(&Declaration::Module(id.clone())),
                public_execute.contains(id),
                // A pull reads the catalog, which holds no such answer.
                None,
            ),
        )
        .with_context(|| format!("cannot write `{}`", path.display()))?;
        written.insert(path);
    }
    // Roles (ADR-0005), one file each, with the grants the catalog holds on
    // objects pbps can express.
    for (name, role) in roles {
        let path = declaration_file::role_path(dir, name)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create `{}`", parent.display()))?;
        }
        std::fs::write(
            &path,
            pbps_load::render_role(name, role, &[], &of(&Declaration::Role(name.clone()))),
        )
        .with_context(|| format!("cannot write `{}`", path.display()))?;
        written.insert(path);
    }
    Ok(written)
}

/// Loads the declarations staged in `dir` and refuses them if `validate`
/// would: from the serialized files, not the values that produced them, so a
/// renderer that drifted from the loader is caught before anything appears
/// in the project.
///
/// What reaches this has been through [`leave_out_what_validate_refuses`], so
/// a problem here is one no single object carries — or a validator rule that
/// function does not ask. Either way the project the command would leave
/// behind is one its next command refuses, and writing nothing is the honest
/// outcome.
pub(crate) fn check_staged(dir: &Path, dialect: &dyn Dialect) -> anyhow::Result<pbps_load::Loaded> {
    let loaded = pbps_load::load_schema_dir(dir).map_err(|errors| {
        anyhow::anyhow!(
            "the staged declarations have {} problem(s):\n  {}",
            errors.len(),
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n  ")
        )
    })?;
    let problems: Vec<String> = crate::declaration_problems(&loaded, dialect)
        .into_iter()
        .map(|(_, problem)| problem)
        .collect();
    if !problems.is_empty() {
        anyhow::bail!(
            "the staged declarations are not valid for {}:\n  {}",
            dialect.name(),
            problems.join("\n  ")
        );
    }
    Ok(loaded)
}

/// The project's declaration policies over what an adoption is about to
/// write: every rule `validate` evaluates, with its type spelling, context and
/// suppressions (ADR-0008). A finding at `error` refuses the write, since the
/// next `validate` would refuse the project; the rest are returned for the
/// caller to print.
///
/// Refused rather than left out, unlike [`leave_out_what_validate_refuses`]:
/// a rule is the project's own choice about names and sizes, not something
/// the engine cannot do, and its remedy — a suppression with a reason, a
/// different severity — is a line in `pbps.yml` the operator writes, not an
/// object to settle by hand. Leaving the table out would silently narrow the
/// adoption to what the project's rules happen to like (DECISIONS 114).
///
/// A `policies:` block that is itself invalid refuses the adoption, naming
/// each problem as `validate` does, and evaluates nothing: it is not read as
/// "no finding". `pull` refuses it earlier still, before it connects, so this
/// is the guarantee of the function and not a second user-facing check (`init`
/// writes the `pbps.yml` itself, which has no `policies:` block, so it cannot
/// reach it); a caller added later gets the refusal rather than an empty list
/// (DEC-1983.1).
///
/// The evaluation is [`crate::declaration_policy_findings`], the one function
/// `validate` and `partitions extend` call, so a rule sees the same spelling of
/// the types and the same context in all three (DEC-1983.1).
pub(crate) fn refuse_policy_errors(
    project: &pbps_config::Project,
    loaded: &pbps_load::Loaded,
    dialect: &dyn Dialect,
) -> anyhow::Result<Vec<crate::output::Finding>> {
    crate::refuse_invalid_policies(project, "the declarations about to be written")?;
    let (errors, rest): (Vec<_>, Vec<_>) = crate::declaration_policy_findings(
        project,
        dialect,
        &loaded.schema,
        None,
        crate::unix_seconds(),
    )
    .into_iter()
    .partition(|f| f.severity == crate::output::Severity::Error);
    if !errors.is_empty() {
        anyhow::bail!(
            "these declarations break a rule `pbps.yml` sets to `error`:\n  {}\n\
             Nothing was written. Suppress the rule for the object with a reason, lower its \
             severity, or change its parameters; a table over `data.max-rows` can also be \
             pulled without `--data`.",
            errors
                .iter()
                .map(|f| format!("{}: {}", f.id, f.message))
                .collect::<Vec<_>>()
                .join("\n  ")
        );
    }
    Ok(rest)
}

/// A scratch directory for staged declarations, removed when dropped.
///
/// Under the system's temporary directory, not the project: a project whose
/// `schema_dir` is its root would otherwise list the stage as declarations
/// of its own if the process died before the guard ran.
pub(crate) struct Stage(PathBuf);

impl Stage {
    pub(crate) fn new(what: &str) -> anyhow::Result<Self> {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self::read_at(what, nonce)
    }

    /// The stage for one reading of the clock. Apart from [`Stage::new`] so
    /// that a test can give two stages the same reading.
    fn read_at(what: &str, nonce: u128) -> anyhow::Result<Self> {
        // The clock alone does not tell two stages of one process apart: two
        // calls within its resolution read the same value (#3121).
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        Self::create(std::env::temp_dir().join(format!(
            "pbps-{what}-stage-{}-{nonce}-{serial}",
            std::process::id()
        )))
    }

    /// Makes `path` this stage's own directory, or refuses.
    ///
    /// `create_dir` for the leaf, because `create_dir_all` accepts a directory
    /// that is already there, and the guard would then share it and remove it.
    /// A taken name fails rather than moving on to the next serial: the serial
    /// already separates this process's stages, so what holds the name is not
    /// ours (a leftover after pid reuse, or something planted), and it is left
    /// for the operator to see. Running the command again names a new one.
    fn create(path: PathBuf) -> anyhow::Result<Self> {
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::create_dir(&path))
            .with_context(|| format!("cannot create staging directory `{}`", path.display()))?;
        Ok(Self(path))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    /// A table whose column is of a type a package provides is left out when
    /// the package is not one the pull manages, with the command that opts it in;
    /// one whose package is managed, and one with no such column, stay
    /// (DEC-2447.12).
    #[test]
    fn a_table_of_an_unmanaged_packages_type_is_left_out_with_the_command() {
        use pbps_model::{Column, ColumnType, Extension, Table, TableName, TypeRef};
        let table_with = |ty: ColumnType| {
            let mut table = Table::default();
            table.columns.insert("c".into(), Column::new(ty));
            table
        };
        let citext: TypeRef = "ext.citext".parse().unwrap();
        let mut pulled = Pulled::default();
        pulled.schema.tables.insert(
            TableName::new("app", "uses"),
            table_with(ColumnType::reference(citext.clone())),
        );
        pulled.schema.tables.insert(
            TableName::new("app", "array"),
            table_with(ColumnType::reference(citext.clone()).into_array()),
        );
        pulled.schema.tables.insert(
            TableName::new("app", "plain"),
            table_with("text".parse().unwrap()),
        );
        pulled
            .provided_types
            .insert(citext.clone(), "citext".into());
        // The package is not managed: both tables of its type go.
        leave_out_unmanaged_providers(&mut pulled, &BTreeSet::new(), &mut TakenOut::default());
        assert_eq!(pulled.schema.tables.len(), 1);
        assert!(
            pulled
                .schema
                .tables
                .contains_key(&TableName::new("app", "plain"))
        );
        assert_eq!(pulled.warnings.len(), 2, "{:?}", pulled.warnings);
        assert!(
            pulled
                .warnings
                .iter()
                .all(|w| w.contains("pbps pull --extension citext")),
            "{:?}",
            pulled.warnings
        );
        // Negative: with the package managed nothing is left out.
        let mut managed = Pulled::default();
        managed.schema.tables.insert(
            TableName::new("app", "uses"),
            table_with(ColumnType::reference(citext.clone())),
        );
        managed.provided_types.insert(citext, "citext".into());
        managed.schema.extensions.insert(
            "citext".into(),
            Extension {
                schema: "ext".into(),
                version: "1.6".into(),
            },
        );
        leave_out_unmanaged_providers(
            &mut managed,
            &BTreeSet::from(["citext".into()]),
            &mut TakenOut::default(),
        );
        assert_eq!(managed.schema.tables.len(), 1);
        assert!(managed.warnings.is_empty());
    }

    /// An index, or an exclusion constraint, under a class or operator of a package the run
    /// does not manage is left out alone and named with the command; the table stands. With the
    /// package managed nothing is left out, and an index under no package's class is untouched
    /// (DEC-2447.14).
    #[test]
    fn an_index_under_an_unmanaged_packages_class_is_left_out_alone_and_named() {
        use pbps_model::{Index, IndexColumn, IndexKey, IndexMethod, OpClassRef};
        let index = |class: Option<OpClassRef>| Index {
            columns: vec![IndexColumn {
                key: IndexKey::Column("body".into()),
                descending: false,
                opclass: class,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: Vec::new(),
            unique: false,
            filter: None,
            method: IndexMethod::Gin,
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let docs = TableName::new("app", "docs");
        let build = || {
            let mut pulled = Pulled::default();
            let mut table = Table::default();
            table.indexes.insert(
                "docs_trgm".into(),
                index(Some(OpClassRef::in_schema("ext", "gin_trgm_ops"))),
            );
            table.indexes.insert("docs_plain".into(), index(None));
            pulled.schema.tables.insert(docs.clone(), table);
            pulled.provided_classes.insert(
                (docs.clone(), "docs_trgm".into()),
                BTreeSet::from(["pg_trgm".into()]),
            );
            pulled
        };
        let mut pulled = build();
        leave_out_unmanaged_providers(&mut pulled, &BTreeSet::new(), &mut TakenOut::default());
        let table = &pulled.schema.tables[&docs];
        assert!(
            !table.indexes.contains_key("docs_trgm") && table.indexes.contains_key("docs_plain")
        );
        assert_eq!(pulled.warnings.len(), 1, "{:?}", pulled.warnings);
        assert!(
            pulled.warnings[0].contains("docs_trgm")
                && pulled.warnings[0].contains("pbps pull --extension pg_trgm"),
            "{:?}",
            pulled.warnings
        );
        // Negative: the package managed leaves both indexes and says nothing.
        let mut managed = build();
        leave_out_unmanaged_providers(
            &mut managed,
            &BTreeSet::from(["pg_trgm".into()]),
            &mut TakenOut::default(),
        );
        assert_eq!(managed.schema.tables[&docs].indexes.len(), 2);
        assert!(managed.warnings.is_empty());
    }

    /// An index (or an exclusion constraint) whose keys use classes of two packages is held
    /// only when BOTH are managed, and is left out naming every package that is not
    /// (DEC-2447.14). One package per index, overwritten by the last key, kept it beside an
    /// unmanaged package.
    #[test]
    fn an_index_on_two_packages_is_held_only_when_both_are_managed() {
        use pbps_model::{ExclusionConstraint, ExclusionTiming};
        let docs = TableName::new("app", "docs");
        let build = || {
            let mut pulled = Pulled::default();
            let mut table = Table::default();
            let mut index = |name: &str| {
                table.indexes.insert(
                    name.into(),
                    pbps_model::Index {
                        columns: vec![],
                        include: Vec::new(),
                        unique: false,
                        filter: None,
                        method: pbps_model::IndexMethod::Gin,
                        storage_parameters: Default::default(),
                        filegroup: None,
                    },
                );
            };
            index("both");
            table.exclude.insert(
                "ex".into(),
                ExclusionConstraint {
                    method: pbps_model::IndexMethod::Gist,
                    keys: vec![],
                    include: vec![],
                    filter: None,
                    storage_parameters: Default::default(),
                    timing: ExclusionTiming::Immediate,
                },
            );
            pulled.schema.tables.insert(docs.clone(), table);
            for name in ["both", "ex"] {
                // Two keys, two packages: recorded as a union.
                let packages = pulled
                    .provided_classes
                    .entry((docs.clone(), name.into()))
                    .or_default();
                packages.insert("btree_gin".into());
                packages.insert("pg_trgm".into());
            }
            pulled
        };
        // One of the two managed: both left out, each naming the other package only.
        let mut one = build();
        leave_out_unmanaged_providers(
            &mut one,
            &BTreeSet::from(["pg_trgm".into()]),
            &mut TakenOut::default(),
        );
        let held = &one.schema.tables[&docs];
        assert!(held.indexes.is_empty() && held.exclude.is_empty());
        assert_eq!(one.warnings.len(), 2, "{:?}", one.warnings);
        assert!(
            one.warnings.iter().all(|w| w.contains("btree_gin")
                && w.contains("--extension btree_gin")
                && !w.contains("--extension pg_trgm")),
            "{:?}",
            one.warnings
        );
        // Neither managed: every package is named.
        let mut none = build();
        leave_out_unmanaged_providers(&mut none, &BTreeSet::new(), &mut TakenOut::default());
        assert!(
            none.warnings
                .iter()
                .all(|w| w.contains("btree_gin") && w.contains("pg_trgm")),
            "{:?}",
            none.warnings
        );
        // Negative: both managed holds both and says nothing.
        let mut both = build();
        leave_out_unmanaged_providers(
            &mut both,
            &BTreeSet::from(["btree_gin".into(), "pg_trgm".into()]),
            &mut TakenOut::default(),
        );
        let held = &both.schema.tables[&docs];
        assert!(held.indexes.contains_key("both") && held.exclude.contains_key("ex"));
        assert!(both.warnings.is_empty());
    }

    /// A read of a managed database leaves out what `pull` leaves out of the
    /// tables the project holds (DEC-3286.1), and nothing of any other table:
    /// a partition another tool made must still show what it holds of its own.
    #[test]
    fn a_managed_read_leaves_out_unmanaged_classes_only_on_tables_it_holds() {
        use pbps_model::{ExclusionConstraint, ExclusionTiming, IdsFile};
        let docs = TableName::new("app", "docs");
        let more = TableName::new("app", "more");
        let other = TableName::new("app", "other");
        let build = || {
            let mut pulled = Pulled::default();
            for name in [&docs, &more, &other] {
                let mut table = Table::default();
                for index in ["fuzzy", "plain"] {
                    table.indexes.insert(
                        index.into(),
                        pbps_model::Index {
                            columns: vec![],
                            include: Vec::new(),
                            unique: false,
                            filter: None,
                            method: pbps_model::IndexMethod::Gist,
                            storage_parameters: Default::default(),
                            filegroup: None,
                        },
                    );
                }
                table.exclude.insert(
                    "ex".into(),
                    ExclusionConstraint {
                        method: pbps_model::IndexMethod::Gist,
                        keys: vec![],
                        include: vec![],
                        filter: None,
                        storage_parameters: Default::default(),
                        timing: ExclusionTiming::Immediate,
                    },
                );
                for index in ["fuzzy", "plain"] {
                    let descriptions = &mut table.part_descriptions.indexes;
                    descriptions.insert(index.into(), index.into());
                }
                table
                    .part_descriptions
                    .exclude
                    .insert("ex".into(), "ex".into());
                pulled.schema.tables.insert(name.clone(), table);
                for part in ["fuzzy", "ex"] {
                    pulled.provided_classes.insert(
                        (name.clone(), part.into()),
                        BTreeSet::from(["pg_trgm".into()]),
                    );
                }
            }
            pulled
        };
        let mut ids = IdsFile::default();
        ids.tables.insert("t_aaaaaa".parse().unwrap(), docs.clone());
        ids.tables.insert("t_bbbbbb".parse().unwrap(), more.clone());

        let mut pulled = build();
        leave_out_unmanaged_classes_held_by(&mut pulled, &ids);
        for name in [&docs, &more] {
            let held = &pulled.schema.tables[name];
            assert!(held.indexes.contains_key("plain") && !held.indexes.contains_key("fuzzy"));
            assert!(held.exclude.is_empty());
            // A part's comment leaves with it; a held part's stays.
            let described: Vec<_> = held.part_descriptions.indexes.keys().collect();
            assert_eq!(described, [&pbps_model::ObjectLocalName::from("plain")]);
            assert!(held.part_descriptions.exclude.is_empty());
        }
        assert_eq!(pulled.schema.tables[&other], build().schema.tables[&other]);
        assert_eq!(pulled.warnings.len(), 4, "{:?}", pulled.warnings);
        // Each part is named as what it is: the exclusion constraint is no
        // index, and the index is no exclusion constraint.
        for name in [&docs, &more] {
            let said = |kind: &str, part: &str| {
                let line = format!("{kind} `{part}` on `{}` was left out", name.shown());
                pulled.warnings.iter().any(|w| w.starts_with(&line))
            };
            assert!(said("exclusion constraint", "ex") && said("index", "fuzzy"));
            assert!(!said("index", "ex") && !said("exclusion constraint", "fuzzy"));
        }
        assert!(
            pulled
                .warnings
                .iter()
                .all(|w| !w.contains("`app.other`") && w.contains("--extension pg_trgm")),
            "{:?}",
            pulled.warnings
        );

        // Negative: the identity file holds the package, so both stay.
        ids.extensions
            .insert("e_aaaaaa".parse().unwrap(), "pg_trgm".into());
        let mut managed = build();
        leave_out_unmanaged_classes_held_by(&mut managed, &ids);
        assert_eq!(managed.schema, build().schema);
        assert!(managed.warnings.is_empty(), "{:?}", managed.warnings);
    }

    use super::*;
    use pbps_model::{Column, Identity, Module, Permission, PrimaryKey, Table, TableName};

    fn table(ty: &str, identity: Option<Identity>) -> Table {
        let mut t = Table::default();
        let mut id = Column::new(ty.parse().unwrap()).not_null();
        id.value_source = identity.map_or(
            pbps_model::ValueSource::None,
            pbps_model::ValueSource::Identity,
        );
        t.columns.insert("id".into(), id);
        t.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        t
    }

    fn role(grants: &[(&str, Permission)]) -> Role {
        let mut r = Role::default();
        for (target, p) in grants {
            r.grants
                .entry(target.parse().unwrap())
                .or_default()
                .insert(*p);
        }
        r
    }

    fn pg() -> Box<dyn Dialect> {
        Box::new(pbps_pg::Postgres::new())
    }

    /// A trigger `validate` refuses only against the schema, here an
    /// `UPDATE OF` a column its table lacks, is left out alone, as any refused
    /// module is: it does not reach `check_staged` and refuse the whole
    /// adoption (DEC-3093.7).
    #[test]
    fn a_trigger_refused_against_its_table_is_left_out_alone_and_named() {
        let trigger = |name: &str, definition: &str| {
            (
                pbps_model::ModuleId::Trigger {
                    on: pbps_model::ObjectName::new("main", "t"),
                    name: name.into(),
                },
                pbps_model::Module {
                    kind: pbps_model::ModuleKind::Trigger,
                    description: None,
                    options: Default::default(),
                    definition: definition.to_owned(),
                },
            )
        };
        let mut t = pbps_model::Table::default();
        t.columns.insert(
            "a".into(),
            pbps_model::Column::new("integer".parse().expect("a type")),
        );
        let mut pulled = Pulled::default();
        pulled.schema.tables.insert(TableName::new("main", "t"), t);
        for (id, module) in [
            trigger("kept", "AFTER UPDATE OF a ON t BEGIN SELECT 1; END"),
            trigger("watches", "AFTER UPDATE OF zz ON t BEGIN SELECT 1; END"),
        ] {
            pulled.schema.modules.insert(id, module);
        }
        leave_out_what_validate_refuses(
            &mut pulled,
            &pbps_sqlite::dialect::Sqlite::default(),
            &mut TakenOut::default(),
        );
        let names: Vec<&str> = pulled.schema.modules.keys().map(|id| id.name()).collect();
        assert_eq!(names, ["kept"]);
        assert_eq!(pulled.schema.tables.len(), 1);
        let [left] = pulled.unmanaged_modules.as_slice() else {
            panic!("{:?}", pulled.unmanaged_modules);
        };
        assert!(
            left.why.contains("main.t.watches") && left.why.contains("UPDATE OF zz"),
            "{}",
            left.why
        );
    }

    #[test]
    fn adoption_prose_keeps_shown_names_beside_escaped_validation_errors() {
        for (part, shown) in [
            (
                "a\nb\r\u{1b}[31m\\c\u{200b}",
                r"a\nb\r\u{1b}[31m\\c\u{200b}",
            ),
            ("名前_ünï", "名前_ünï"),
        ] {
            let mut invalid = table("int", Some(Identity::new(1, 0)));
            let column = invalid.columns.shift_remove("id").unwrap();
            invalid.columns.insert(part.into(), column);
            invalid.primary_key.as_mut().unwrap().columns = vec![part.into()];
            let mut pulled = Pulled::default();
            pulled
                .schema
                .tables
                .insert(TableName::new("app", part), invalid);
            leave_out_what_validate_refuses(
                &mut pulled,
                &pbps_mssql::Mssql,
                &mut TakenOut::default(),
            );
            assert!(pulled.schema.tables.is_empty());
            assert_eq!(
                pulled.warnings,
                [format!(
                    "table `app.{shown}` was left out: `pbps validate` refuses its declaration — mssql: column `{shown}` has an IDENTITY increment of 0, which never advances"
                )]
            );
        }
    }

    /// The two shapes #504 and #705 found: the reader expresses them, the
    /// validator refuses them. Each is left out and named; its neighbours —
    /// including the exact-span identity the validator accepts — stay.
    #[test]
    fn a_table_validate_refuses_is_left_out_and_named_and_its_neighbours_stay() {
        let mut pulled = Pulled::default();
        let s = &mut pulled.schema;
        s.tables
            .insert(TableName::new("app", "t"), table("integer", None));
        s.tables
            .insert(TableName::new("$user", "mine"), table("integer", None));
        let over = Identity {
            seed: 1,
            increment: 40000,
            options: Default::default(),
        };
        s.tables
            .insert(TableName::new("app", "big"), table("smallint", Some(over)));
        // The directional span is accepted exactly: 1..=32767 upward, and
        // -1 down to -32768 for a descending sequence.
        for (name, seed, increment) in [("edge", 1, 32766), ("down", -1, -32767)] {
            let at = Identity {
                seed,
                increment,
                options: Default::default(),
            };
            s.tables
                .insert(TableName::new("app", name), table("smallint", Some(at)));
        }

        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());

        let kept: Vec<String> = pulled
            .schema
            .tables
            .keys()
            .map(|n| n.raw().to_string())
            .collect();
        assert_eq!(kept, ["app.down", "app.edge", "app.t"]);
        let warned = pulled.warnings.join("\n");
        assert!(
            warned.contains("table `$user.mine` was left out"),
            "{warned}"
        );
        // The actual identity is in the reason, not a rounded one.
        assert!(
            warned.contains("table `app.big` was left out") && warned.contains("40000"),
            "{warned}"
        );
        assert_eq!(pulled.warnings.len(), 2, "{warned}");
    }

    /// A pulled sequence `validate` would refuse is left out alone, with a warning that says
    /// why; the ones it accepts are kept (#2721).
    #[test]
    fn a_pulled_sequence_that_validate_refuses_is_left_out_alone_and_named() {
        let mut pulled = Pulled::default();
        let sequence = |ty: &str, increment: i64| pbps_model::Sequence {
            ty: pbps_model::ColumnType::simple(ty),
            start: 1,
            increment,
            options: Default::default(),
        };
        pulled
            .schema
            .sequences
            .insert("app.ok".parse().unwrap(), sequence("bigint", 1));
        pulled.schema.sequences.insert(
            pbps_model::ObjectName::new("app", "a.b"),
            sequence("smallint", 1),
        );
        // The step beyond a type's span, which the engine accepts, is kept (it validates).
        pulled
            .schema
            .sequences
            .insert("app.stride".parse().unwrap(), sequence("smallint", 40_000));
        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());
        let kept: Vec<String> = pulled
            .schema
            .sequences
            .keys()
            .map(|n| n.raw().to_string())
            .collect();
        assert_eq!(kept, ["app.ok", "app.stride"]);
        let warned = pulled.warnings.join("\n");
        assert!(
            warned.contains("sequence `app.a.b` was left out") && warned.contains("`.`"),
            "{warned}"
        );
        // Negative: the kept one raises nothing.
        assert!(!warned.contains("app.ok"), "{warned}");
    }

    /// A table keyed by a declared enum is held, and one keyed by a type the
    /// pull did not declare is left out, as `validate` would refuse it
    /// (DEC-2346.1).
    #[test]
    fn a_table_partitioned_by_a_declared_enum_is_kept_and_by_any_other_type_is_left_out() {
        for declared in [true, false] {
            let mut pulled = Pulled::default();
            let s = &mut pulled.schema;
            let mut keyed = table("integer", None);
            keyed.columns.insert(
                "m".into(),
                pbps_model::Column::new("app.mood".parse().unwrap()).not_null(),
            );
            keyed.primary_key.as_mut().unwrap().columns.push("m".into());
            keyed.partition_by = Some(pbps_model::PartitionBy {
                strategy: pbps_model::PartitionStrategy::List,
                columns: vec!["m".into()],
                external: false,
            });
            s.tables.insert(TableName::new("app", "ev"), keyed);
            if declared {
                s.types.insert(
                    "app.mood".parse().unwrap(),
                    pbps_model::ManagedType::Enum {
                        values: vec!["sad".into()],
                    },
                );
            }
            leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());
            assert_eq!(
                pulled.schema.tables.len(),
                usize::from(declared),
                "{:?}",
                pulled.warnings
            );
            let warned = pulled.warnings.join("\n");
            assert_eq!(
                warned.contains("table `app.ev` was left out") && warned.contains("partition key"),
                !declared,
                "{warned}"
            );
        }
    }

    /// A chain of domains is followed to its end whichever order its names sort in, and
    /// each is left out once: the walk goes from the type left out through the domains
    /// over it (DEC-3498.1), not over every type again per level.
    #[test]
    fn a_long_domain_chain_over_a_refused_type_is_left_out_whole_in_any_order() {
        use pbps_model::ManagedType;
        let mut pulled = Pulled::default();
        let domain = |base: &str| ManagedType::Domain {
            base: base.parse().unwrap(),
            not_null: false,
            default: None,
            checks: Default::default(),
            collation: None,
        };
        pulled
            .schema
            .types
            .insert("app.z_bit".parse().unwrap(), domain("bit(3)"));
        // d00 over z_bit, d01 over d00, ...: each sorts before the one it needs, bar the first.
        let mut base = "app.z_bit".to_owned();
        for k in 0..60 {
            let name = format!("app.d{:02}", 59 - k);
            pulled
                .schema
                .types
                .insert(name.parse().unwrap(), domain(&base));
            base = name;
        }
        pulled
            .schema
            .types
            .insert("app.keep".parse().unwrap(), domain("integer"));
        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());
        let kept: Vec<_> = pulled
            .schema
            .types
            .keys()
            .map(|t| t.shown().to_string())
            .collect();
        assert_eq!(kept, ["app.keep"]);
        assert_eq!(
            pulled
                .limitations
                .iter()
                .filter(|l| matches!(l.target, LimitationTarget::Type(_)))
                .count(),
            61,
            "each type is recorded once"
        );
    }

    /// Relations share one namespace: a `Relation` limitation is a left-out TABLE's only where
    /// no module of that name is known to the pull (DEC-3498.2). A recorded table replaced by
    /// an unsupported view (an unmanaged module, mirrored) or by a view the pull holds (with a
    /// limitation of its own) is dropped, not hidden. **Negative**: the same limitation on a
    /// name no module has is the table's, and a routine of that name is in no relation
    /// namespace, so it hides nothing.
    #[test]
    fn a_relation_limitation_is_a_tables_only_where_no_module_has_the_name() {
        use pbps_model::{ModuleKind, ids::IdsFile};
        let mut ids = IdsFile::default();
        for (k, name) in ["app.gone_view", "app.held_view", "app.cut", "app.f"]
            .iter()
            .enumerate()
        {
            ids.tables.insert(
                format!("t_00000{k}").parse().unwrap(),
                name.parse().unwrap(),
            );
        }
        let relation = |name: &str| LimitationTarget::Relation(name.parse().unwrap());
        let mut pulled = Pulled::default();
        // A view the model does not hold: the unmanaged inventory and the limitation together.
        pulled.unmanaged_modules.push(UnmanagedModule {
            kind: "materialized view",
            target: relation("app.gone_view"),
            why: "not held".into(),
        });
        for name in ["app.gone_view", "app.held_view", "app.cut", "app.f"] {
            pulled.limitations.push(Limitation {
                target: relation(name),
                detail: format!("about {name}"),
            });
        }
        // A view the pull holds, with a limitation of its own and no unmanaged entry.
        pulled.schema.modules.insert(
            ModuleId::Named("app.held_view".parse().unwrap()),
            Module {
                kind: ModuleKind::View,
                description: None,
                options: Default::default(),
                definition: "SELECT 1".into(),
            },
        );
        // A routine named like a recorded table: another namespace.
        pulled.schema.modules.insert(
            ModuleId::Routine(pbps_model::RoutineId::new(
                "app.f".parse().unwrap(),
                Vec::new(),
            )),
            Module {
                kind: ModuleKind::Function,
                description: None,
                options: Default::default(),
                definition: "()".into(),
            },
        );
        let left_out = left_out_of_recorded(&pulled, &ids, &TakenOut::default());
        let hidden: Vec<_> = left_out
            .tables
            .keys()
            .map(|t| t.shown().to_string())
            .collect();
        assert_eq!(hidden, ["app.cut", "app.f"]);
        assert_eq!(left_out.tables.values().next().unwrap(), "about app.cut");
    }

    /// A type `validate` refuses is left out and named, with a domain over it, a table
    /// with a column of it (an array of it too) and what depends on those in turn
    /// (DEC-3498.1); its comment goes with it, and what does not need it stays.
    #[test]
    fn a_refused_type_is_left_out_with_what_needs_it_and_the_rest_stays() {
        use pbps_model::ManagedType;
        let build = |with_bit: bool| {
            let mut pulled = Pulled::default();
            let s = &mut pulled.schema;
            let domain = |base: &str| ManagedType::Domain {
                base: base.parse().unwrap(),
                not_null: false,
                default: None,
                checks: Default::default(),
                collation: None,
            };
            s.types.insert(
                "app.mood".parse().unwrap(),
                ManagedType::Enum {
                    values: vec!["sad".into()],
                },
            );
            s.types
                .insert("app.d_ok".parse().unwrap(), domain("integer"));
            s.types
                .insert("app.d_ok2".parse().unwrap(), domain("app.d_ok"));
            let mut uses = |name: &str, ty: pbps_model::ColumnType| {
                let mut t = table("integer", None);
                t.columns.insert("v".into(), Column::new(ty));
                s.tables.insert(name.parse().unwrap(), t);
            };
            uses("app.plain", "app.d_ok2".parse().unwrap());
            if with_bit {
                uses(
                    "app.arr",
                    "app.d_bit"
                        .parse::<pbps_model::ColumnType>()
                        .unwrap()
                        .into_array(),
                );
                uses("app.chain", "app.d_chain".parse().unwrap());
                s.types
                    .insert("app.d_bit".parse().unwrap(), domain("bit(3)"));
                s.types
                    .insert("app.d_chain".parse().unwrap(), domain("app.d_bit"));
                // Sorted before the type it needs: the chain is followed to its end
                // whichever order the names sort in.
                s.types
                    .insert("app.a_top".parse().unwrap(), domain("app.d_chain"));
                s.type_descriptions
                    .insert("app.d_bit".parse().unwrap(), Default::default());
            }
            pulled
        };
        let mut pulled = build(true);
        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());
        let kept = |p: &Pulled| -> Vec<String> {
            p.schema
                .types
                .keys()
                .map(|t| t.shown().to_string())
                .collect()
        };
        assert_eq!(kept(&pulled), ["app.d_ok", "app.d_ok2", "app.mood"]);
        let tables: Vec<_> = pulled
            .schema
            .tables
            .keys()
            .map(|t| t.shown().to_string())
            .collect();
        assert_eq!(tables, ["app.plain"]);
        assert!(pulled.schema.type_descriptions.is_empty());
        // Each is named with the type it needed.
        for line in [
            "type `app.d_bit` was left out: `pbps validate` refuses its declaration",
            "type `app.d_chain` was left out: it is a domain over the type `app.d_bit`, which was left out",
            "table `app.arr` was left out: column `v` is of the type `app.d_bit`, which was left out",
            "table `app.chain` was left out: column `v` is of the type `app.d_chain`, which was left out",
        ] {
            assert!(
                pulled.warnings.iter().any(|w| w.contains(line)),
                "{line}: {:?}",
                pulled.warnings
            );
        }
        assert!(
            pulled.warnings.iter().any(|w| w.contains(
                "type `app.a_top` was left out: it is a domain over the type `app.d_chain`"
            )),
            "{:?}",
            pulled.warnings
        );
        assert_eq!(pulled.warnings.len(), 5, "{:?}", pulled.warnings);
        // What was left out is a limitation on it with its reason, which is what a recorded
        // identity of it is refused with instead of being read as an absence.
        let on = |wanted: fn(&LimitationTarget) -> Option<String>| -> Vec<String> {
            pulled
                .limitations
                .iter()
                .filter_map(|l| wanted(&l.target))
                .collect()
        };
        let types = on(|t| {
            let LimitationTarget::Type(n) = t else {
                return None;
            };
            Some(n.shown().to_string())
        });
        assert_eq!(types, ["app.a_top", "app.d_bit", "app.d_chain"]);
        let tables = on(|t| {
            let LimitationTarget::Relation(n) = t else {
                return None;
            };
            Some(n.shown().to_string())
        });
        assert_eq!(tables, ["app.arr", "app.chain"]);
        // Negative: where every type is fine nothing is left out or said.
        let mut clean = build(false);
        let before = clean.schema.clone();
        leave_out_what_validate_refuses(&mut clean, pg().as_ref(), &mut TakenOut::default());
        assert_eq!(clean.schema, before);
        assert!(clean.warnings.is_empty(), "{:?}", clean.warnings);
        assert!(clean.limitations.is_empty());
    }

    /// The refusal of a recorded table a pass took out answers from ONE record (round 10 of
    /// #3511): every table in it is refused, whether or not its pass also wrote a limitation,
    /// except those the user handed over by name (`--partitions-external`), which are a drop
    /// decision. **Negative**: the named one, a table nobody recorded, and a view that took a
    /// recorded table's name are not refused.
    #[test]
    fn a_recorded_table_a_pass_took_out_is_refused_unless_the_user_named_its_parent() {
        use pbps_model::ids::IdsFile;
        let mut taken_out = TakenOut::default();
        let reason = "it is a partition of `app.ev`, whose partitions are external (x)";
        // No limitation is written for any of them: the record alone decides.
        taken_out.leave_out(&"app.found".parse().unwrap(), reason, false);
        taken_out.leave_out(&"app.named".parse().unwrap(), reason, true);
        taken_out.leave_out(&"app.unrecorded".parse().unwrap(), reason, false);
        taken_out.leave_out(&"app.view".parse().unwrap(), reason, false);
        let mut pulled = Pulled::default();
        pulled.schema.modules.insert(
            ModuleId::Named("app.view".parse().unwrap()),
            Module {
                kind: ModuleKind::View,
                description: None,
                options: Default::default(),
                definition: "SELECT 1".into(),
            },
        );
        let mut ids = IdsFile::default();
        for (k, name) in ["app.found", "app.named", "app.view"].iter().enumerate() {
            ids.tables.insert(
                format!("t_00000{k}").parse().unwrap(),
                name.parse().unwrap(),
            );
        }
        let left_out = left_out_of_recorded(&pulled, &ids, &taken_out);
        let refused: Vec<_> = left_out
            .tables
            .keys()
            .map(|t| t.shown().to_string())
            .collect();
        assert_eq!(refused, ["app.found"]);
        assert_eq!(left_out.tables[&"app.found".parse().unwrap()], reason);
    }

    /// A limitation on a table the pull still holds names a part of it, not the table:
    /// nothing is left out, so nothing is carried to the resolver (an empty `LeftOut`
    /// costs nothing downstream). **Negative**: the same limitation on a recorded table
    /// the pull does not hold is carried with the reader's words.
    #[test]
    fn a_limitation_on_a_table_the_pull_holds_leaves_nothing_out() {
        use pbps_model::ids::IdsFile;
        let mut pulled = Pulled::default();
        pulled
            .schema
            .tables
            .insert(TableName::new("app", "held"), table("integer", None));
        for name in ["held", "absent"] {
            pulled.limitations.push(Limitation {
                target: LimitationTarget::Relation(TableName::new("app", name)),
                detail: "an index it could not express".into(),
            });
        }
        let mut ids = IdsFile::default();
        for (k, name) in ["app.held", "app.absent"].iter().enumerate() {
            ids.tables.insert(
                format!("t_00000{k}").parse().unwrap(),
                name.parse().unwrap(),
            );
        }
        let left_out = left_out_of_recorded(&pulled, &ids, &TakenOut::default());
        let carried: Vec<_> = left_out
            .tables
            .iter()
            .map(|(t, why)| (t.shown().to_string(), why.as_str()))
            .collect();
        assert_eq!(
            carried,
            [("app.absent".to_string(), "an index it could not express")]
        );
    }

    /// Each left-out table is refused with the reason its own pass recorded (DEC-3498.2): a
    /// table whose provider is not managed says so, its partition says it went with it, one
    /// `validate` refuses says that, and a reader's own omission keeps the reader's words.
    /// **Negative**: the table of a managed provider is left out by nothing.
    #[test]
    fn each_left_out_table_carries_the_reason_its_pass_recorded() {
        use pbps_model::{Column, ColumnType, Table, TypeRef, ids::IdsFile};
        let citext: TypeRef = "ext.citext".parse().unwrap();
        let mut pulled = Pulled::default();
        let mut parent = table("integer", None);
        parent.columns.insert(
            "c".into(),
            Column::new(ColumnType::reference(citext.clone())),
        );
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["id".into()],
            strategy: Default::default(),
        });
        pulled
            .schema
            .tables
            .insert(TableName::new("app", "uses"), parent);
        pulled.schema.tables.insert(
            TableName::new("app", "uses_rest"),
            Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: TableName::new("app", "uses"),
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Default::default()
            },
        );
        pulled
            .schema
            .tables
            .insert(TableName::new("$user", "mine"), table("integer", None));
        pulled.provided_types.insert(citext, "citext".into());
        // A reader's own limitation on a table it left out of the schema.
        pulled.limitations.push(Limitation {
            target: LimitationTarget::Relation(TableName::new("app", "inherits")),
            detail: "a table that inherits from another".into(),
        });
        let mut ids = IdsFile::default();
        for (k, name) in ["app.uses", "app.uses_rest", "$user.mine", "app.inherits"]
            .iter()
            .enumerate()
        {
            ids.tables.insert(
                format!("t_00000{k}").parse().unwrap(),
                name.parse().unwrap(),
            );
        }
        let mut taken_out = TakenOut::default();
        leave_out_unmanaged_providers(&mut pulled, &BTreeSet::new(), &mut taken_out);
        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut taken_out);
        let left_out = left_out_of_recorded(&pulled, &ids, &taken_out);
        let why = |name: &str| {
            left_out
                .tables
                .get(&name.parse::<TableName>().unwrap())
                .cloned()
                .unwrap_or_else(|| panic!("`{name}` is not left out: {:?}", left_out.tables))
        };
        assert!(
            why("app.uses").contains("column `c`"),
            "{}",
            why("app.uses")
        );
        assert!(why("app.uses").contains("unmanaged extension"));
        assert!(why("app.uses_rest").contains("a partition of `app.uses`, which was left out"));
        assert!(why("$user.mine").contains("`pbps validate` refuses its declaration"));
        assert_eq!(why("app.inherits"), "a table that inherits from another");
        // Negative: with the provider managed the table is not left out.
        let mut managed = Pulled::default();
        managed.schema.tables.insert(
            TableName::new("app", "uses"),
            Table {
                columns: [(
                    "c".into(),
                    Column::new(ColumnType::reference("ext.citext".parse().unwrap())),
                )]
                .into(),
                ..Default::default()
            },
        );
        managed
            .provided_types
            .insert("ext.citext".parse().unwrap(), "citext".into());
        let mut taken_out = TakenOut::default();
        leave_out_unmanaged_providers(
            &mut managed,
            &BTreeSet::from(["citext".into()]),
            &mut taken_out,
        );
        assert!(
            managed
                .schema
                .tables
                .contains_key(&TableName::new("app", "uses"))
        );
        assert!(
            left_out_of_recorded(&managed, &ids, &taken_out)
                .tables
                .is_empty()
        );
    }

    /// A partition goes with a parent validation refuses, named, rather than
    /// being written alone and refused with every other file (#1170).
    #[test]
    fn a_partition_is_left_out_with_its_parent() {
        let mut pulled = Pulled::default();
        let s = &mut pulled.schema;
        let mut parent = table("integer", None);
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["id".into()],
            strategy: Default::default(),
        });
        s.tables
            .insert(TableName::new("$user", "p"), parent.clone());
        s.tables.insert(TableName::new("app", "kept"), parent);
        for (name, of) in [("p_rest", ("$user", "p")), ("kept_rest", ("app", "kept"))] {
            s.tables.insert(
                TableName::new("app", name),
                pbps_model::Table {
                    partition_of: Some(pbps_model::PartitionOf {
                        parent: TableName::new(of.0, of.1),
                        bound: pbps_model::PartitionBound::Default,
                        columns: Default::default(),
                    }),
                    ..Default::default()
                },
            );
        }

        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());

        let kept: Vec<String> = pulled
            .schema
            .tables
            .keys()
            .map(|n| n.raw().to_string())
            .collect();
        assert_eq!(kept, ["app.kept", "app.kept_rest"]);
        let warned = pulled.warnings.join("\n");
        assert!(
            warned.contains("table `app.p_rest` was left out: it is a partition of `$user.p`"),
            "{warned}"
        );
    }

    /// What a left-out table's incoming foreign key does is one answer for every pass that
    /// leaves a table out (#3498 round 7, DEC-3498.3): the key is KEPT, since the table that
    /// stays is managed and every other read still sees it, and the pull names it, with a
    /// limitation on that table. Each site, by the way it takes the table out:
    /// an unmanaged provider's type, a refused domain, a declaration `validate` refuses and a
    /// partition tree `validate` refuses. **Negative**: a key to a table that stays is kept, and
    /// so is one to a table no pass took out (the reader's to judge); nothing is said of either.
    #[test]
    fn a_foreign_key_to_a_table_an_adoption_pass_leaves_out_is_kept_and_named() {
        use pbps_model::{Column, ColumnType, ForeignKey, ManagedType, PartitionBy};
        let key = |to: &str| ForeignKey {
            columns: vec!["pid".into()],
            references_table: to.parse().unwrap(),
            references_columns: vec!["id".into()],
            on_delete: Default::default(),
            on_update: Default::default(),
        };
        let child = |to: &str| {
            let mut t = table("integer", None);
            t.columns
                .insert("pid".into(), Column::new("integer".parse().unwrap()));
            t.foreign_keys.insert("fk_pid".into(), key(to));
            t
        };
        let site = |at: &str| -> Pulled {
            let mut pulled = Pulled::default();
            let mut parent = table("integer", None);
            match at {
                "provider" => {
                    let citext: pbps_model::TypeRef = "ext.citext".parse().unwrap();
                    parent.columns.insert(
                        "c".into(),
                        Column::new(ColumnType::reference(citext.clone())),
                    );
                    pulled.provided_types.insert(citext, "citext".into());
                }
                "type" => {
                    pulled.schema.types.insert(
                        "app.d_bit".parse().unwrap(),
                        ManagedType::Domain {
                            base: "bit(3)".parse().unwrap(),
                            not_null: false,
                            default: None,
                            checks: Default::default(),
                            collation: None,
                        },
                    );
                    parent.columns.insert(
                        "b".into(),
                        Column::new("app.d_bit".parse::<ColumnType>().unwrap()),
                    );
                }
                "declaration" => {
                    parent = table(
                        "smallint",
                        Some(Identity {
                            seed: 1,
                            increment: 40000,
                            options: Default::default(),
                        }),
                    );
                }
                "partition" => {
                    parent.partition_by = Some(PartitionBy {
                        external: false,
                        columns: vec!["id".into()],
                        strategy: Default::default(),
                    });
                    let mut part = pbps_model::Table {
                        partition_of: Some(pbps_model::PartitionOf {
                            parent: TableName::new("app", "p"),
                            bound: pbps_model::PartitionBound::Default,
                            columns: Default::default(),
                        }),
                        ..Default::default()
                    };
                    part.indexes.insert(
                        "p_1_ix".into(),
                        pbps_model::Index {
                            columns: vec![pbps_model::IndexColumn {
                                key: pbps_model::IndexKey::Column("nope".into()),
                                descending: false,
                                opclass: None,
                                collation: None,
                                opclass_parameters: Default::default(),
                            }],
                            include: Vec::new(),
                            unique: false,
                            filter: None,
                            method: Default::default(),
                            storage_parameters: Default::default(),
                            filegroup: None,
                        },
                    );
                    pulled
                        .schema
                        .tables
                        .insert(TableName::new("app", "p_1"), part);
                }
                other => unreachable!("{other}"),
            }
            pulled
                .schema
                .tables
                .insert(TableName::new("app", "p"), parent);
            pulled
                .schema
                .tables
                .insert(TableName::new("app", "keep"), table("integer", None));
            pulled
                .schema
                .tables
                .insert(TableName::new("app", "c"), child("app.p"));
            pulled
                .schema
                .tables
                .insert(TableName::new("app", "c_keep"), child("app.keep"));
            // A key the reader kept to a table it never handed over: no pass took that table
            // out, so the key is not this pass's to judge.
            pulled
                .schema
                .tables
                .insert(TableName::new("app", "c_far"), child("other.far"));
            pulled
        };
        for at in ["provider", "type", "declaration", "partition"] {
            let mut pulled = site(at);
            let taken_out = &mut TakenOut::default();
            leave_out_unmanaged_providers(&mut pulled, &BTreeSet::new(), taken_out);
            leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), taken_out);
            let tables = &pulled.schema.tables;
            assert!(!tables.contains_key(&TableName::new("app", "p")), "{at}");
            assert_eq!(
                tables[&TableName::new("app", "c")].foreign_keys.len(),
                1,
                "{at}: the key of the child is kept as the database holds it"
            );
            // A notice, not a warning: a kept key is not an omission, and the summary counts
            // the warnings (the table, once, by its own pass; never one per key).
            let warned = pulled.onboarding_notices.join("\n");
            assert!(
                !pulled.warnings.iter().any(|w| w.contains("fk_pid")),
                "{at}: {:?}",
                pulled.warnings
            );
            // The warning says WHY the table was left out itself: not every table has a
            // warning of its own (a partition handed over by request has none).
            let reason = match at {
                "provider" => "an unmanaged extension provides",
                "type" => "which was left out",
                "declaration" => "`pbps validate` refuses its declaration",
                _ => "`pbps validate` refuses its partition `app.p_1`",
            };
            assert!(
                warned.contains(
                    "foreign key `fk_pid` on `app.c` references the table `app.p`, which this \
                     pull left out ("
                ) && warned.contains("). The key is kept as the database holds it")
                    && !warned.contains("The key was")
                    && !warned.contains("its own warning"),
                "{at}: {warned}"
            );
            let said = warned
                .lines()
                .find(|l| l.contains("foreign key `fk_pid`"))
                .unwrap_or_default();
            assert!(said.contains(reason), "{at}: {said}");
            assert!(
                pulled.limitations.iter().any(|l| l.target
                    == LimitationTarget::Relation(TableName::new("app", "c"))
                    && l.detail.contains("fk_pid")),
                "{at}: {:?}",
                pulled.limitations
            );
            // The negative: a key to a table that stays is kept, and not mentioned.
            assert_eq!(
                tables[&TableName::new("app", "c_keep")].foreign_keys.len(),
                1,
                "{at}"
            );
            assert!(!warned.contains("app.c_keep"), "{at}: {warned}");
            assert_eq!(
                tables[&TableName::new("app", "c_far")].foreign_keys.len(),
                1,
                "{at}"
            );
            assert!(!warned.contains("other.far"), "{at}: {warned}");
        }
    }

    /// What the pull's summary counts as left out is the warnings, so a kept key must not be
    /// one: a table left out with two incoming keys is ONE omission and two notices (round 13 of
    /// #3511). **Negative**: omissions with no key to them are counted one each, as before.
    #[test]
    fn a_kept_key_is_a_notice_and_never_an_omission() {
        use pbps_model::{Column, ColumnType, ForeignKey};
        let citext: pbps_model::TypeRef = "ext.citext".parse().unwrap();
        let referring = |to: &str| {
            let mut t = table("integer", None);
            t.columns
                .insert("pid".into(), Column::new("integer".parse().unwrap()));
            t.foreign_keys.insert(
                "fk_pid".into(),
                ForeignKey {
                    columns: vec!["pid".into()],
                    references_table: to.parse().unwrap(),
                    references_columns: vec!["id".into()],
                    on_delete: Default::default(),
                    on_update: Default::default(),
                },
            );
            t
        };
        let mut pulled = Pulled::default();
        pulled
            .provided_types
            .insert(citext.clone(), "citext".into());
        for name in ["p", "q"] {
            let mut t = table("integer", None);
            t.columns.insert(
                "c".into(),
                Column::new(ColumnType::reference(citext.clone())),
            );
            pulled.schema.tables.insert(TableName::new("app", name), t);
        }
        for name in ["c1", "c2"] {
            pulled
                .schema
                .tables
                .insert(TableName::new("app", name), referring("app.p"));
        }
        let mut taken_out = TakenOut::default();
        leave_out_unmanaged_providers(&mut pulled, &BTreeSet::new(), &mut taken_out);
        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut taken_out);
        // Two tables left out: two omissions. Two keys kept to one of them: two notices.
        assert_eq!(pulled.warnings.len(), 2, "{:?}", pulled.warnings);
        assert_eq!(
            pulled.onboarding_notices.len(),
            2,
            "{:?}",
            pulled.onboarding_notices
        );
        assert!(
            pulled
                .onboarding_notices
                .iter()
                .all(|n| n.contains("fk_pid"))
        );
        // Negative: with no key to a left-out table, nothing is noticed and each omission counts.
        let mut plain = Pulled::default();
        plain.provided_types.insert(citext.clone(), "citext".into());
        let mut t = table("integer", None);
        t.columns
            .insert("c".into(), Column::new(ColumnType::reference(citext)));
        plain.schema.tables.insert(TableName::new("app", "p"), t);
        let mut taken_out = TakenOut::default();
        leave_out_unmanaged_providers(&mut plain, &BTreeSet::new(), &mut taken_out);
        leave_out_what_validate_refuses(&mut plain, pg().as_ref(), &mut taken_out);
        assert_eq!(plain.warnings.len(), 1);
        assert!(plain.onboarding_notices.is_empty());
    }

    /// A partition whose own checks or indexes validation refuses takes its
    /// whole tree out, named, as a tree is read whole or not at all (#1577);
    /// a tree whose partitions' own are accepted stays as read.
    #[test]
    fn a_partition_whose_own_index_is_refused_takes_its_tree_out() {
        let mut pulled = Pulled::default();
        let s = &mut pulled.schema;
        let mut parent = table("integer", None);
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["id".into()],
            strategy: Default::default(),
        });
        s.tables
            .insert(TableName::new("app", "bad"), parent.clone());
        s.tables.insert(TableName::new("app", "good"), parent);
        let index = |column: &str| pbps_model::Index {
            columns: vec![pbps_model::IndexColumn {
                key: pbps_model::IndexKey::Column(column.into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: Vec::new(),
            unique: false,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        };
        for (name, of, column) in [
            ("bad_1", "bad", "nope"),
            ("bad_2", "bad", "id"),
            ("good_1", "good", "id"),
        ] {
            let mut partition = pbps_model::Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: TableName::new("app", of),
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Default::default()
            };
            partition
                .indexes
                .insert(format!("{name}_ix").into(), index(column));
            s.tables.insert(TableName::new("app", name), partition);
        }

        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());

        let kept: Vec<String> = pulled
            .schema
            .tables
            .keys()
            .map(|n| n.raw().to_string())
            .collect();
        assert_eq!(kept, ["app.good", "app.good_1"]);
        let warned = pulled.warnings.join("\n");
        assert!(
            warned.contains(
                "table `app.bad` was left out with its partitions: `pbps validate` refuses its \
                 partition `app.bad_1`"
            ) && warned.contains("`nope`"),
            "{warned}"
        );
        assert!(
            warned.contains("table `app.bad_2` was left out: it is a partition of `app.bad`"),
            "{warned}"
        );
    }

    /// A partition the read could not take all of its own in keeps its tree:
    /// the reader named the part and left it out, and the limitation refuses
    /// the later commands (#3285). Negative: a partition `validate` refuses
    /// still takes its tree out, which no limitation can mend.
    #[test]
    fn a_partition_with_a_limitation_keeps_its_tree() {
        let mut pulled = Pulled::default();
        let s = &mut pulled.schema;
        let mut parent = table("integer", None);
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["id".into()],
            strategy: Default::default(),
        });
        s.tables
            .insert(TableName::new("app", "bad"), parent.clone());
        s.tables.insert(TableName::new("app", "good"), parent);
        s.tables
            .insert(TableName::new("app", "plain"), table("integer", None));
        for (name, of) in [("bad_1", "bad"), ("bad_2", "bad"), ("good_1", "good")] {
            let partition = pbps_model::Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: TableName::new("app", of),
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Default::default()
            };
            s.tables.insert(TableName::new("app", name), partition);
        }
        for on in ["bad_2", "good_1", "plain"] {
            pulled.limitations.push(pbps_db::catalog::Limitation {
                target: LimitationTarget::Relation(TableName::new("app", on)),
                detail: format!("foreign key `k` on `app.{on}` is `DEFERRABLE`"),
            });
        }

        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());

        let kept: Vec<String> = pulled
            .schema
            .tables
            .keys()
            .map(|n| n.raw().to_string())
            .collect();
        assert_eq!(
            kept,
            [
                "app.bad",
                "app.bad_1",
                "app.bad_2",
                "app.good",
                "app.good_1",
                "app.plain"
            ]
        );
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
        // The limitations stay where the commands read them.
        assert_eq!(pulled.limitations.len(), 3);
    }

    /// A grant is judged by what removing it fixes. Validated on its own,
    /// `select` on `app.t` would fail PostgreSQL's "a grant in a schema needs
    /// `usage` on it" rule even where its role holds that `usage`.
    #[test]
    fn a_grant_is_left_out_only_when_it_carries_a_problem() {
        let mut pulled = Pulled::default();
        let s = &mut pulled.schema;
        s.tables
            .insert(TableName::new("app", "t"), table("integer", None));
        s.tables
            .insert(TableName::new("$user", "mine"), table("integer", None));
        s.tables
            .insert(TableName::new("other", "u"), table("integer", None));
        s.roles.insert(
            "reader".into(),
            role(&[
                ("schema::app", Permission::Usage),
                ("app.t", Permission::Select),
                ("schema::$user", Permission::Usage),
                ("$user.mine", Permission::Select),
                // No `usage` on `other`: the one this role cannot use.
                ("other.u", Permission::Select),
            ]),
        );

        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());

        let kept: Vec<String> = pulled.schema.roles["reader"]
            .grants
            .keys()
            .map(|target| target.raw().to_string())
            .collect();
        assert_eq!(kept, ["app.t", "schema::app"]);
        let mut left: Vec<String> = pulled
            .unexpressible
            .iter()
            .map(|u| {
                assert_eq!(u.role, ("reader").into());
                u.target.as_ref().unwrap().raw().to_string()
            })
            .collect();
        left.sort();
        assert_eq!(left, ["$user.mine", "other.u", "schema::$user"]);
        // The reason is the validator's own sentence.
        let other = pulled
            .unexpressible
            .iter()
            .find(|u| u.what.contains("`other.u`"))
            .unwrap();
        assert!(other.what.contains("no `usage`"), "{}", other.what);
        assert!(
            pulled.warnings.len() == 1,
            "only the table: {:?}",
            pulled.warnings
        );
        assert!(pbps_model::role::check(&pulled.schema).is_empty());
    }

    /// A role nothing but its name makes invalid is left out whole, and every
    /// grant it held is named with it.
    #[test]
    fn a_role_refused_by_name_is_left_out_with_its_grants() {
        let mut pulled = Pulled::default();
        let s = &mut pulled.schema;
        s.tables
            .insert(TableName::new("dbo", "t"), table("int", None));
        s.roles
            .insert("db_owner".into(), role(&[("dbo.t", Permission::Select)]));
        s.roles
            .insert("app_reader".into(), role(&[("dbo.t", Permission::Select)]));

        leave_out_what_validate_refuses(&mut pulled, &pbps_mssql::Mssql, &mut TakenOut::default());

        assert!(pulled.schema.roles.contains_key("app_reader"));
        assert!(!pulled.schema.roles.contains_key("db_owner"));
        assert!(
            pulled
                .warnings
                .iter()
                .any(|w| w.contains("role `db_owner` was left out")),
            "{:?}",
            pulled.warnings
        );
        assert_eq!(pulled.unexpressible.len(), 1, "{:?}", pulled.unexpressible);
        assert!(
            pulled.unexpressible[0]
                .what
                .contains("left out with the role")
        );
    }

    /// A module the validator refuses goes to the inventory of what is left
    /// alone, and so does a trigger whose table did not make it.
    #[test]
    fn a_refused_module_and_a_trigger_whose_table_left_are_inventoried() {
        let mut pulled = Pulled::default();
        let s = &mut pulled.schema;
        s.tables
            .insert(TableName::new("app", "t"), table("integer", None));
        let view = |sql: &str| Module {
            kind: ModuleKind::View,
            description: None,
            definition: sql.into(),
            options: Default::default(),
        };
        s.modules
            .insert("$user.v".parse().unwrap(), view("SELECT 1 AS x"));
        s.modules
            .insert("app.v".parse().unwrap(), view("SELECT 1 AS x"));
        let trigger = Module {
            kind: ModuleKind::Trigger,
            description: None,
            definition: "AFTER INSERT ON {} FOR EACH ROW EXECUTE FUNCTION app.f()".into(),
            options: Default::default(),
        };
        let on = |t: &str| Module {
            definition: trigger.definition.replace("{}", t),
            ..trigger.clone()
        };
        // The ledger's table is never pulled; the trigger on it was (#891).
        s.modules
            .insert("app.gone.audit".parse().unwrap(), on("app.gone"));
        s.modules
            .insert("app.t.audit".parse().unwrap(), on("app.t"));

        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());

        let mut kept: Vec<String> = pulled
            .schema
            .modules
            .keys()
            .map(|id| id.raw().to_string())
            .collect();
        kept.sort();
        assert_eq!(kept, ["app.t.audit", "app.v"]);
        let mut left: Vec<String> = pulled
            .unmanaged_modules
            .iter()
            .map(|m| format!("{} {}", m.kind, m.target))
            .collect();
        left.sort();
        assert_eq!(left, ["trigger app.gone.audit", "view $user.v"]);
        assert!(pbps_model::module::check_names(&pulled.schema).is_empty());
    }

    /// Nothing refused, nothing moved: the common case is untouched.
    #[test]
    fn pull_keeps_insert_while_removing_the_internal_serial_marker() {
        let mut pulled = Pulled::default();
        pulled
            .schema
            .tables
            .insert(TableName::new("app", "t"), table("integer", None));
        pulled.schema.roles.insert(
            "writer".into(),
            role(&[
                ("schema::app", Permission::Usage),
                ("app.t", Permission::Insert),
                ("app.t", Permission::SerialSequences),
                ("app.marker_only", Permission::SerialSequences),
            ]),
        );
        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());
        assert!(
            pulled.unexpressible.is_empty(),
            "{:?}",
            pulled.unexpressible
        );
        let grants = &pulled.schema.roles["writer"].grants;
        assert_eq!(
            grants[&"app.t".parse().unwrap()],
            [Permission::Insert].into()
        );
        assert!(!grants.contains_key(&"app.marker_only".parse().unwrap()));
        let written = pbps_load::render_role(
            &pbps_model::RoleName::from("writer"),
            &pulled.schema.roles["writer"],
            &[],
            &Default::default(),
        );
        assert!(!written.contains("serial-sequences"), "{written}");
        assert!(written.contains("insert"), "{written}");
    }

    #[test]
    fn a_pull_validate_accepts_is_left_exactly_as_read() {
        let mut pulled = Pulled::default();
        pulled
            .schema
            .tables
            .insert(TableName::new("app", "t"), table("integer", None));
        pulled.schema.roles.insert(
            "reader".into(),
            role(&[
                ("schema::app", Permission::Usage),
                ("app.t", Permission::Select),
            ]),
        );
        let before = pulled.clone();
        leave_out_what_validate_refuses(&mut pulled, pg().as_ref(), &mut TakenOut::default());
        assert_eq!(pulled, before);
    }

    /// What no single object carries is refused whole, before any file
    /// reaches the project, and the message names the dialect it asked.
    #[test]
    fn a_staged_project_validate_refuses_is_refused_and_names_its_dialect() {
        let mut schema = Schema::default();
        let mut t = table("integer", None);
        t.primary_key.as_mut().unwrap().name = Some("u".into());
        schema.tables.insert(TableName::new("app", "t"), t);
        // PostgreSQL puts an index in its schema's relation namespace, so a
        // primary key named after another table collides with it.
        schema
            .tables
            .insert(TableName::new("app", "u"), table("integer", None));

        let stage = Stage::new("adopt-test").unwrap();
        write_declarations(stage.path(), &schema, &Default::default()).unwrap();
        let e = check_staged(stage.path(), pg().as_ref())
            .unwrap_err()
            .to_string();
        assert!(e.contains("not valid for postgres"), "{e}");

        // The control: the same files without the collision pass.
        let stage = Stage::new("adopt-test").unwrap();
        schema.tables.remove(&TableName::new("app", "u"));
        write_declarations(stage.path(), &schema, &Default::default()).unwrap();
        let loaded = check_staged(stage.path(), pg().as_ref()).unwrap();
        assert_eq!(loaded.schema, schema);
    }

    /// The project's own rules are evaluated as `validate` evaluates them:
    /// at `error` nothing is written, below it the finding is handed back,
    /// and a suppression with a reason excuses the table by name (#919).
    #[test]
    fn a_rule_the_project_sets_to_error_refuses_the_adoption_and_a_suppression_excuses_it() {
        let mut schema = Schema::default();
        schema
            .tables
            .insert(TableName::new("app", "Bad"), table("integer", None));
        schema
            .tables
            .insert(TableName::new("app", "good"), table("integer", None));
        let stage = Stage::new("adopt-policy-test").unwrap();
        write_declarations(stage.path(), &schema, &Default::default()).unwrap();
        let loaded = check_staged(stage.path(), pg().as_ref()).unwrap();

        let project_with = |policies: &str| {
            let dir = Stage::new("adopt-policy-project").unwrap();
            let config = dir.path().join("pbps.yml");
            std::fs::write(&config, format!("dialect: postgres\n{policies}")).unwrap();
            let project = pbps_config::Project::load(&config).unwrap();
            (dir, project)
        };
        let rule = "policies:\n  rules:\n    naming.table: {severity: SEVERITY, pattern: \"^[a-z][a-z0-9_]*$\"}\n";

        let (_d, strict) = project_with(&rule.replace("SEVERITY", "error"));
        let e = refuse_policy_errors(&strict, &loaded, pg().as_ref())
            .unwrap_err()
            .to_string();
        assert!(e.contains("naming.table") && e.contains("app.Bad"), "{e}");
        assert!(e.contains("Nothing was written"), "{e}");
        assert!(!e.contains("app.good"), "{e}");

        // Below `error` it is reported, not refused.
        let (_d, lenient) = project_with(&rule.replace("SEVERITY", "warning"));
        let found = refuse_policy_errors(&lenient, &loaded, pg().as_ref()).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].severity, crate::output::Severity::Warning);

        // Excused by name, with a reason: the same pull goes through quietly.
        let excused = format!(
            "{}  suppress:\n    - rule: naming.table\n      on: app.Bad\n      reason: inherited\n",
            rule.replace("SEVERITY", "error")
        );
        let (_d, excused) = project_with(&excused);
        let found = refuse_policy_errors(&excused, &loaded, pg().as_ref()).unwrap();
        assert!(found.is_empty(), "{found:?}");

        // A project with no rules of its own refuses nothing.
        let (_d, plain) = project_with("");
        assert!(
            refuse_policy_errors(&plain, &loaded, pg().as_ref())
                .unwrap()
                .is_empty()
        );
    }

    /// A `policies:` block that is itself invalid is not "no findings": the
    /// rule it misses a pattern for cannot run, and nothing else in the block
    /// is asked either, so the function that used to return an empty list
    /// handed a bad name a clean bill (#1983). It refuses, naming each
    /// problem as `policy.invalid`. The controls: a valid block with the rule
    /// `off`, or only a warning, is not a problem.
    #[test]
    fn an_invalid_policies_block_is_refused_not_read_as_no_findings() {
        let mut schema = Schema::default();
        schema
            .tables
            .insert(TableName::new("app", "Bad"), table("integer", None));
        let stage = Stage::new("adopt-policy-invalid").unwrap();
        write_declarations(stage.path(), &schema, &Default::default()).unwrap();
        let loaded = check_staged(stage.path(), pg().as_ref()).unwrap();
        let project_with = |policies: &str| {
            let dir = Stage::new("adopt-policy-invalid-project").unwrap();
            let config = dir.path().join("pbps.yml");
            std::fs::write(&config, format!("dialect: postgres\n{policies}")).unwrap();
            let project = pbps_config::Project::load(&config).unwrap();
            (dir, project)
        };

        // Two problems: a rule missing its pattern, and a misspelt rule id.
        // The valid rule beside them, `column.no-deprecated-type`, is not run
        // either; refusing is what says so.
        let (_d, invalid) = project_with(
            "policies:\n  rules:\n    naming.table: {severity: error}\n    \
             naming.tabel: {severity: error, pattern: \"^x$\"}\n",
        );
        let e = refuse_policy_errors(&invalid, &loaded, pg().as_ref())
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("2 problem(s)")
                && e.contains("policy.invalid: ")
                && e.contains("naming.table")
                && e.contains("naming.tabel")
                && e.contains("pbps validate")
                && e.contains("nothing was written"),
            "{e}"
        );

        // Not problems: the rule off, and the same rule as a warning with its
        // pattern, which is returned for the caller to print.
        let (_d, off) = project_with("policies:\n  rules:\n    naming.table: off\n");
        assert!(
            refuse_policy_errors(&off, &loaded, pg().as_ref())
                .unwrap()
                .is_empty()
        );
        let (_d, warn) = project_with(
            "policies:\n  rules:\n    naming.table: {severity: warning, pattern: \"^[a-z]+$\"}\n",
        );
        let found = refuse_policy_errors(&warn, &loaded, pg().as_ref()).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn extension_hints_quote_arguments_and_escape_inventory_text() {
        for (name, argument) in [
            ("package name", "\"package name\""),
            ("package$(true)", "\"<extension name>\""),
            ("package\nname", "\"<extension name>\""),
        ] {
            let mut schema = Schema {
                extensions: [(
                    name.into(),
                    pbps_model::Extension {
                        schema: "ext".into(),
                        version: "opaque\nversion".into(),
                    },
                )]
                .into(),
                ..Default::default()
            };
            let notices = select_extensions(&mut schema, &BTreeSet::new()).unwrap();
            assert!(!notices[0].contains('\n'));
            assert_eq!(
                notices[1],
                format!("To manage one: pbps pull --extension {argument}")
            );
        }
    }

    #[test]
    fn extension_selection_preserves_missing_and_empty_scope_but_refuses_unreadable_history() {
        let dir = Stage::new("extension-selection-history").unwrap();
        let schema = dir.path().join("schema");
        let ids = pbps_model::IdsFile {
            extensions: [("e_000001".parse().unwrap(), "hstore".into())].into(),
            ..Default::default()
        };
        let held: BTreeSet<_> = ["hstore".into()].into();
        assert_eq!(
            extension_scope(&schema, Some(&ids), &[], &[]).unwrap(),
            held
        );
        assert!(extension_scope(&schema, None, &[], &[]).unwrap().is_empty());
        std::fs::create_dir(&schema).unwrap();
        assert_eq!(
            extension_scope(&schema, Some(&ids), &[], &[]).unwrap(),
            held
        );
        assert!(extension_scope(&schema, None, &[], &[]).unwrap().is_empty());
        let path = schema.join("package.yml");
        for bytes in [
            b"extension: citext\nversion: [broken\n".as_slice(),
            b"\xff\xfe".as_slice(),
        ] {
            std::fs::write(&path, bytes).unwrap();
            let error = extension_scope(&schema, Some(&ids), &[], &[])
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("cannot read existing extension selection"),
                "{error}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        std::fs::write(&path, "extension: citext\nschema: ext\nversion: '1.4'\n").unwrap();
        assert_eq!(
            extension_scope(&schema, Some(&ids), &[], &[]).unwrap(),
            ["citext".into(), "hstore".into()].into()
        );
        #[cfg(unix)]
        {
            std::fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink("missing-extension.yml", &path).unwrap();
            assert!(extension_scope(&schema, Some(&ids), &[], &[]).is_err());
            assert!(std::fs::symlink_metadata(path).unwrap().is_symlink());
        }
    }

    #[cfg(unix)]
    #[test]
    fn extension_selection_refuses_foreign_aliases_before_reading_their_contents() {
        let dir = Stage::new("extension-selection-aliases").unwrap();
        let schema = dir.path().join("schema");
        std::fs::create_dir(&schema).unwrap();
        let protected = dir.path().join("protected.yml");
        let path = schema.join("candidate.yml");
        for bytes in [
            "dialect: postgres\n",
            "extension: citext\nschema: ext\nversion: '1.4'\n",
        ] {
            std::fs::write(&protected, bytes).unwrap();
            for hard in [false, true] {
                if hard {
                    std::fs::hard_link(&protected, &path).unwrap();
                } else {
                    std::os::unix::fs::symlink(&protected, &path).unwrap();
                }
                let error = extension_scope(&schema, None, &[], std::slice::from_ref(&protected))
                    .unwrap_err()
                    .to_string();
                assert!(error.contains("aliases protected project input"), "{error}");
                assert!(
                    !error.contains("cannot read existing extension selection"),
                    "{error}"
                );
                assert_eq!(std::fs::read_to_string(&protected).unwrap(), bytes);
                std::fs::remove_file(&path).unwrap();
            }
        }
        // An outside destination is refused even if it looks like a declaration.
        std::os::unix::fs::symlink(&protected, &path).unwrap();
        let error = extension_scope(&schema, None, &[], &[])
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("resolves outside the declaration directory"),
            "{error}"
        );
        std::fs::remove_file(&path).unwrap();
        // Equal bytes in a distinct in-root file are genuine explicit selection.
        std::fs::copy(&protected, &path).unwrap();
        assert_eq!(
            extension_scope(&schema, None, &[], &[protected]).unwrap(),
            ["citext".into()].into()
        );
    }

    /// Stages of one process with the same name are distinct directories even
    /// when the clock reads the same for all of them, one after the other or
    /// from many threads, and each goes away with its guard (#3121).
    #[test]
    fn stages_of_one_process_never_share_a_directory() {
        // One real reading held still: what a coarse clock gives, without a
        // fixed value that an earlier run's leftover could already hold.
        let held = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let stage = || Stage::read_at("stage3121", held).unwrap();
        let mut stages = vec![
            stage(),
            stage(),
            Stage::new("stage3121").unwrap(),
            Stage::new("stage3121").unwrap(),
        ];
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        (0..16).map(|_| stage()).collect::<Vec<_>>()
                    })
                })
                .collect();
            for thread in threads {
                stages.extend(thread.join().unwrap());
            }
        });

        let paths: BTreeSet<PathBuf> = stages.iter().map(|s| s.path().to_owned()).collect();
        assert_eq!(paths.len(), stages.len());
        for path in &paths {
            assert!(path.is_dir(), "{}", path.display());
        }
        // Dropping one removes its own directory, contents and all, and no
        // other stage's.
        let first = stages.remove(0);
        let gone = first.path().to_owned();
        std::fs::write(gone.join("staged.yml"), "x").unwrap();
        drop(first);
        assert!(!gone.exists());
        assert!(stages.iter().all(|s| s.path().is_dir()));
        drop(stages);
        for path in &paths {
            assert!(!path.exists(), "{}", path.display());
        }
    }

    /// A directory that is already there is not this stage's: it is refused,
    /// and neither it nor what it holds is touched (#3121).
    #[test]
    fn a_stage_refuses_a_directory_that_already_exists_and_leaves_it_alone() {
        let root = Stage::new("stage3121-taken").unwrap();
        let taken = root.path().join("leaf");
        std::fs::create_dir(&taken).unwrap();
        let held = taken.join("staged.yml");
        std::fs::write(&held, "another stage's").unwrap();

        let error = Stage::create(taken.clone())
            .err()
            .expect("an existing directory is never shared");

        assert_eq!(
            error
                .downcast_ref::<std::io::Error>()
                .map(std::io::Error::kind),
            Some(std::io::ErrorKind::AlreadyExists),
            "{error:#}"
        );
        assert!(error.to_string().contains("leaf"), "{error:#}");
        assert_eq!(std::fs::read_to_string(&held).unwrap(), "another stage's");
    }

    /// Only the leaf has to be new: a temporary directory that is named but not
    /// there yet is still made, and stays when the stage goes.
    #[test]
    fn a_stage_creates_a_missing_parent_and_removes_only_its_own_directory() {
        let root = Stage::new("stage3121-parent").unwrap();
        let parent = root.path().join("absent");
        let stage = Stage::create(parent.join("leaf")).unwrap();
        assert!(stage.path().is_dir());
        drop(stage);
        assert!(!parent.join("leaf").exists());
        assert!(parent.is_dir());
    }

    fn line_of(schema: &Schema) -> String {
        pulled_line(schema, Path::new("schema"))
    }

    fn a_table() -> pbps_model::Table {
        pbps_model::Table::default()
    }

    /// A pull of the four kinds the line has always counted reads exactly as it did, at none
    /// of them too.
    #[test]
    fn a_pull_of_tables_modules_types_and_extensions_reads_as_it_always_did() {
        let mut schema = Schema::default();
        assert_eq!(
            line_of(&schema),
            "Pulled 0 table(s), 0 module(s), 0 type(s) and 0 extension(s) into `schema`."
        );
        schema
            .tables
            .insert(pbps_model::TableName::new("app", "t"), a_table());
        schema.extensions.insert(
            "citext".into(),
            pbps_model::Extension {
                schema: "public".into(),
                version: "1.6".into(),
            },
        );
        assert_eq!(
            line_of(&schema),
            "Pulled 1 table(s), 0 module(s), 0 type(s) and 1 extension(s) into `schema`."
        );
    }

    /// Every kind the pull wrote is named, the ones the line did not use to count after the
    /// four it did, and the last of them takes the "and".
    #[test]
    fn a_pull_names_each_kind_it_wrote_including_sequences_text_search_and_roles() {
        let mut schema = Schema::default();
        schema
            .tables
            .insert(pbps_model::TableName::new("app", "t"), a_table());
        schema.sequences.insert(
            "app.s".parse().unwrap(),
            pbps_model::Sequence {
                ty: pbps_model::ColumnType::simple("bigint"),
                start: 1,
                increment: 1,
                options: Default::default(),
            },
        );
        for (kind, name) in [
            (pbps_model::SearchKind::Dictionary, "app.d"),
            (pbps_model::SearchKind::Dictionary, "app.e"),
        ] {
            schema.search.insert(
                pbps_model::SearchRef::new(kind, name.parse().unwrap()),
                pbps_model::SearchObject::Dictionary {
                    template: "pg_catalog.simple".parse().unwrap(),
                    options: Default::default(),
                },
            );
        }
        schema
            .roles
            .insert(pbps_model::RoleName::new("reader"), Role::default());
        assert_eq!(
            line_of(&schema),
            "Pulled 1 table(s), 0 module(s), 0 type(s), 0 extension(s), 2 text search \
             object(s), 1 sequence(s) and 1 role(s) into `schema`."
        );
    }

    /// Negative: a kind the pull wrote none of is not claimed, so a database with one role
    /// says nothing of sequences or text search, and one with none of the three says nothing
    /// of them at all.
    #[test]
    fn a_kind_the_pull_wrote_none_of_is_not_claimed() {
        let mut schema = Schema::default();
        schema
            .roles
            .insert(pbps_model::RoleName::new("reader"), Role::default());
        let line = line_of(&schema);
        assert_eq!(
            line,
            "Pulled 0 table(s), 0 module(s), 0 type(s), 0 extension(s) and 1 role(s) into `schema`."
        );
        for unclaimed in ["sequence", "text search"] {
            assert!(!line.contains(unclaimed), "{line}");
        }
        let line = line_of(&Schema::default());
        for unclaimed in ["sequence", "text search", "role"] {
            assert!(!line.contains(unclaimed), "{line}");
        }
    }
}
