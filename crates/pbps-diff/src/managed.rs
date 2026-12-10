//! The managed set: which of a database's tables pbps is answerable for
//! (SPEC §8.2).
//!
//! # Why the scope is drawn at all
//!
//! pbps has to be able to share a database with tooling that was there first —
//! that is the precondition for gradual adoption. So a table nobody declared is
//! not drift; it is somebody else's table. Comparing the whole database instead
//! would make the drift check fire on the first run in every real estate, and a
//! check that always fires is a check nobody reads.
//!
//! # Why the identity file draws it, not the declarations
//!
//! [`crate::diff`] matches by uid and never looks at a table the identity file
//! does not name, so scoping by the ids file is scoping by exactly what the
//! comparison can see. Using the declarations instead would let the two
//! disagree, and the difference would show up as a plan that creates a table
//! that already exists.

use std::collections::{BTreeMap, BTreeSet};

use pbps_model::{ColumnRef, IdsFile, ModuleId, PartitionOf, Schema, TableName, Uid, UidKind};

/// A live schema cut down to the managed set, with what fell outside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scoped {
    /// Only the tables pbps manages. This is what drift and `plan --db` compare.
    pub schema: Schema,
    /// Opaque snapshot sidecar, filled by the connected caller for recording.
    /// No catalog-number accessor exists; diff and plan cannot consume it.
    pub baseline_evidence: Option<pbps_model::baseline_evidence::BaselineEvidence>,

    /// Tables the database has that the identity file does not name. Left
    /// untouched — pbps will neither change nor drop them.
    pub unmanaged: Vec<TableName>,

    /// Partitions of a managed parent whose partitions are external (#1533):
    /// another tool's to create and drop, held as the parent makes them and
    /// compared not at all. Kept apart from [`Scoped::unmanaged`], whose
    /// policy is about tables nobody declared a reason to leave alone. Each
    /// with its parent and bound as the database has them: a baseline refuses
    /// a parent's handover by them, and names the partition they match
    /// (#1852, DEC-1852.1; narrowed with opaque evidence by DEC-2179.1).
    pub external: BTreeMap<TableName, PartitionOf>,

    /// Tables the identity file names that the database does not have.
    ///
    /// Reported rather than quietly treated as "nothing to compare": against a
    /// recorded state this is a table someone dropped by hand, and against a
    /// fresh baseline it means the ids file and this environment describe
    /// different databases.
    pub missing: Vec<TableName>,

    /// Modules the database has that nobody manages. Left alone, exactly like
    /// an unmanaged table.
    pub unmanaged_modules: Vec<ModuleId>,

    /// Roles the database has that the identity file does not name (ADR-0005).
    /// Left alone: their grants are neither compared nor touched.
    pub unmanaged_roles: Vec<pbps_model::RoleName>,
    pub unmanaged_types: Vec<pbps_model::TypeRef>,
    pub missing_types: Vec<pbps_model::TypeRef>,

    /// Facts about the managed set that the model cannot hold and a drift
    /// check must not call clean — a managed role's grant `WITH GRANT OPTION`,
    /// which is wider than any grant a declaration can spell. Filled by the
    /// caller from what introspection reported, since the differ never sees
    /// them: they are carried beside the comparison as drift, never folded
    /// into a side where they would compare equal (DECISIONS 95).
    pub unexpressible: Vec<String>,

    /// Roles the identity file names that the database does not have.
    pub missing_roles: Vec<pbps_model::RoleName>,

    /// The managed routines this read found `PUBLIC` able to execute
    /// (ADR-0010 §5). Filled by the caller from what introspection reported,
    /// for the same reason `unexpressible` is: what `PUBLIC` holds is never
    /// part of the comparison (DECISIONS 371), so it cannot live in
    /// [`Scoped::schema`] — and a postcondition that has to ask what a plan
    /// achieved about `PUBLIC` has nowhere else to read it from.
    pub public_execute: pbps_model::PublicExecute,

    /// Who owns each managed securable this read saw (#261). Carried beside
    /// the comparison for the same reason as the field above: ownership is
    /// not a grant, and the owner's own ACL entry is the zero point every
    /// object of that kind starts from (DECISIONS 371).
    pub owners: BTreeMap<pbps_model::GrantTarget, pbps_model::RoleName>,
    /// The role the deployment connection runs as, and so the owner of
    /// everything this plan creates (see `pbps_db::catalog::Pulled`).
    pub session_role: pbps_model::RoleName,
}

/// Cuts a live schema down to the managed set.
///
/// # Why modules are scoped by a set instead of by the ids file
///
/// Modules carry no identity — they carry no data, so they never enter the ids
/// file (ADR-0002). The set of managed modules is therefore supplied by the
/// caller, and what each caller passes says what question it is asking: `verify`
/// passes the modules of the **recorded** state ("has this environment moved
/// since pbps last recorded it"), while `plan --db` passes those plus the
/// declared ones ("what would it take to get there"). A module in neither is
/// somebody else's, and pbps neither changes nor drops it.
///
/// # Why the external parents are supplied
///
/// Which parents' partitions are another tool's (#1533) is declared, and the
/// catalog cannot say it, so the caller supplies the parents, as it supplies
/// the modules: those of the state it compares against and those declared.
/// A managed parent among them is marked so, as declared, and each of its
/// partitions pbps holds no uid for is left out, so long as it is only what
/// the parent makes it. One with parts of its own is refused by name: pbps
/// would neither compare nor keep them.
pub fn scope(
    schema: &Schema,
    ids: &IdsFile,
    managed_modules: &BTreeSet<ModuleId>,
    external_parents: &BTreeSet<TableName>,
) -> Scoped {
    // No `..`: a new kind must say here how it is cut to the managed set (#2878).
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
    let managed: BTreeSet<&TableName> = ids.tables.values().collect();

    let mut scoped = Schema {
        extensions: extensions
            .iter()
            .filter(|(name, _)| ids.extension_uid(name).is_some())
            .map(|(n, d)| (n.clone(), d.clone()))
            .collect(),
        // Every text search object the database holds is kept; the plan compares only
        // the ones the declarations name, and the fingerprint only those an identity
        // names (`state_checksum`, DEC-2728.1, DEC-2728.2).
        search: search.clone(),
        // Likewise standalone sequences (DEC-2721.1): every one the database holds is kept,
        // and the plan compares only the ones the declarations name.
        sequences: sequences.clone(),
        ..Default::default()
    };
    let mut unmanaged_types = Vec::new();
    for (name, definition) in types {
        if ids.type_uid(name).is_some() {
            let descriptions = type_descriptions.get(name).cloned();
            scoped.insert_type(
                name.clone(),
                definition.clone(),
                descriptions.unwrap_or_default(),
            );
        } else {
            unmanaged_types.push(name.clone());
        }
    }
    let mut unmanaged = Vec::new();
    let mut external = BTreeMap::new();
    let mut unexpressible = Vec::new();
    for (name, table) in tables {
        // A partition pbps holds under a parent whose partitions are
        // external (#1533) is two owners for one table: recorded so, the
        // ledger would say pbps keeps what the declarations hand to another
        // tool, and no later plan could take it back (#1833 review). Refused
        // wherever a read is scoped, the baseline that would record it first.
        if managed.contains(name)
            && let Some(of) = &table.partition_of
            && managed.contains(&of.parent)
            && external_parents.contains(&of.parent)
        {
            unexpressible.push(format!(
                "{name} is a partition pbps holds of the managed table {}, whose partitions are \
                 external; drop or detach it in a plan of its own while the parent's partitions \
                 are declared, then make them external",
                of.parent.shown(),
                name = name.shown()
            ));
            continue;
        }
        if managed.contains(name) {
            let mut table = table.clone();
            if external_parents.contains(name)
                && let Some(by) = table.partition_by.as_mut()
            {
                by.external = true;
            }
            scoped.tables.insert(name.clone(), table);
            continue;
        }
        // A partition nobody declared under a parent pbps manages is not
        // somebody else's table the way an unmanaged one is: the managed
        // parent routes its rows into it (#1170).
        if let Some(of) = &table.partition_of
            && managed.contains(&of.parent)
        {
            if !external_parents.contains(&of.parent) {
                unexpressible.push(format!(
                    "{name} is a partition of the managed table {} and is not declared; declare \
                     it with `pbps pull` and record it with `pbps baseline --reason …`, or detach \
                     it by hand",
                    of.parent.shown(),
                    name = name.shown()
                ));
            } else if let parts @ [_, ..] = own_parts(table).as_slice() {
                unexpressible.push(format!(
                    "{name} is a partition of the managed table {}, whose partitions are \
                     external, and holds {} of its own; pbps holds an external partition only \
                     as its parent makes it, so drop them from {name}, or declare the \
                     partitions",
                    of.parent.shown(),
                    parts.join(", "),
                    name = name.shown()
                ));
            } else {
                external.insert(name.clone(), of.clone());
                continue;
            }
        }
        unmanaged.push(name.clone());
    }

    let missing = managed
        .iter()
        .filter(|n| !tables.contains_key(**n))
        .map(|n| (*n).clone())
        .collect();

    let mut unmanaged_modules = Vec::new();
    for (name, module) in modules {
        if managed_modules.contains(name) {
            scoped.modules.insert(name.clone(), module.clone());
        } else {
            unmanaged_modules.push(name.clone());
        }
    }

    // Roles by the ids file, like tables. Inside a managed role, only the
    // grants on objects pbps manages are kept: a grant on somebody else's
    // table is that table's business, and comparing it would have the next
    // plan revoke a permission the declarations were never allowed to name.
    // Schema-level grants stay — they are declarable.
    let managed_roles: BTreeSet<&pbps_model::RoleName> = ids.roles.values().collect();
    let mut unmanaged_roles = Vec::new();
    for (name, role) in roles {
        if !managed_roles.contains(name) {
            unmanaged_roles.push(name.clone());
            continue;
        }
        let mut kept = role.clone();
        kept.grants.retain(|target, _| match target {
            // A grant names an object, or one overload of a routine. Either
            // way the question is whether pbps manages the thing named, and a
            // module's name in that namespace is its identity's
            // (ADR-0009 §1).
            //
            // **In that namespace**, and an id carrying a signature is not in
            // this one. A signature is an identity only where the engine
            // overloads, and an engine that overloads cannot be keeping those
            // objects where a relation's name is unique — so on PostgreSQL a
            // table `app.f` and a routine `app.f(integer)` are two objects,
            // measured, and a managed routine does not make a grant on an
            // unmanaged table this project's business. Kept anyway, the differ
            // built a `REVOKE ... ON TABLE app.f` against an object outside the
            // ids file, which is the very thing this cut exists to prevent.
            //
            // On SQL Server every kind shares `sys.objects`, a routine grant
            // arrives as `Object(dbo.f)`, and its ids are `Named` — a declared
            // signature is refused there (`check_module_names`) — so nothing
            // is filtered out (DECISIONS 384).
            pbps_model::GrantTarget::Object(o) => {
                managed.contains(o)
                    || managed_modules.iter().any(|id| {
                        !matches!(id, ModuleId::Routine(_))
                            && id.referenced_name().as_ref() == Some(o)
                    })
            }
            pbps_model::GrantTarget::Routine(r) => managed_modules
                .iter()
                .any(|id| matches!(id, ModuleId::Routine(other) if other == r)),
            pbps_model::GrantTarget::Sequence(c) => managed.contains(&c.table),
            pbps_model::GrantTarget::Schema(_) => true,
        });
        scoped.roles.insert(name.clone(), kept);
    }
    let missing_roles = managed_roles
        .into_iter()
        .filter(|n| !roles.contains_key(*n))
        .cloned()
        .collect();

    Scoped {
        baseline_evidence: None,
        schema: scoped,
        unmanaged,
        external,
        missing,
        unmanaged_modules,
        unmanaged_roles,
        unmanaged_types,
        missing_types: ids
            .types
            .values()
            .filter(|name| !types.contains_key(*name))
            .cloned()
            .collect(),
        missing_roles,
        unexpressible,
        public_execute: Default::default(),
        owners: BTreeMap::new(),
        session_role: Default::default(),
    }
}

/// The parents whose partitions are external (#1533) in `schema`: what
/// [`scope`] is handed. A command comparing against the ledger takes them
/// from the recorded state, as `verify` does, and one recording the
/// declarations from those (DEC-1533.1).
pub fn external_parents(schema: &Schema) -> BTreeSet<TableName> {
    schema
        .tables
        .iter()
        .filter(|(_, t)| t.partition_by.as_ref().is_some_and(|by| by.external))
        .map(|(name, _)| name.clone())
        .collect()
}

/// What a partition holds of its own beside what its parent makes it, by
/// kind: none for a partition the parent alone makes (#1170, #1533).
///
/// Every part a table can hold is asked, not only those a declared
/// partition can carry, so a part this list forgets is not one it waves
/// through: a destructure, so a new part of a table fails to compile here.
pub fn own_parts(table: &pbps_model::Table) -> Vec<&'static str> {
    let pbps_model::Table {
        description,
        columns,
        computed,
        primary_key,
        unique,
        foreign_keys,
        checks,
        indexes,
        exclude,
        filegroup,
        clustered,
        replica_identity,
        storage_parameters,
        unlogged,
        row_security,
        row_policies,
        partition_by,
        partition_of,
        system_time,
        data,
        // On a part counted here.
        part_descriptions: _,
    } = table;
    [
        (description.is_some(), "a comment"),
        (!columns.is_empty(), "columns"),
        (!computed.is_empty(), "computed columns"),
        (primary_key.is_some(), "a primary key"),
        (!unique.is_empty(), "unique constraints"),
        (!foreign_keys.is_empty(), "foreign keys"),
        (!checks.is_empty(), "checks"),
        (!indexes.is_empty(), "indexes"),
        (!exclude.is_empty(), "exclusion constraints"),
        (filegroup.is_some(), "a filegroup"),
        (clustered.is_some(), "a clustered index"),
        (replica_identity.is_some(), "a replica identity"),
        (!storage_parameters.is_empty(), "storage parameters"),
        (*unlogged, "unlogged persistence"),
        (!row_security.is_default(), "row-security flags"),
        (!row_policies.is_empty(), "row-security policies"),
        (partition_by.is_some(), "partitions"),
        (
            partition_of
                .as_ref()
                .is_some_and(|of| !of.columns.is_empty()),
            "column defaults or NOT NULLs",
        ),
        (system_time.is_some(), "system versioning"),
        (data.is_some(), "rows"),
    ]
    .into_iter()
    .filter_map(|(held, part)| held.then_some(part))
    .collect()
}

/// The identity of a database **as observed**, for comparing a live schema
/// against a recorded one.
///
/// # The problem this solves
///
/// [`crate::diff`] matches by uid, so a comparison where both sides carry the
/// same identity file can only ever see attribute changes on objects that exist
/// on both sides. A column somebody added by hand has no uid, and one they
/// dropped still has its old one — so the two changes a drift check most needs
/// to report are exactly the two it would miss.
///
/// So the live side gets an identity file built from what is actually there:
/// objects that match a recorded name keep their recorded uid, objects that do
/// not get a derived one, and recorded objects with nothing to match simply do
/// not appear. The differ then sees additions and removals the way it sees them
/// in a plan.
///
/// # Matching by name, and what that costs
///
/// A hand-rename comes out as a drop plus an add. That is not a shortcoming to
/// be apologized for: nothing in the database records that the two were the same
/// column, and a tool that guessed would eventually guess wrong about a
/// column holding real data. Rename intent is human input everywhere else in
/// pbps (constraint 6), and drift is no exception.
pub fn observed_ids(live: &Schema, recorded: &IdsFile) -> IdsFile {
    observed_ids_reserving(live, recorded, &IdsFile::default())
}

/// Complete observed identities while reserving another historical record's
/// UIDs too. Derivation must never manufacture a match to its recorded intent.
pub fn observed_ids_reserving(live: &Schema, recorded: &IdsFile, reserved: &IdsFile) -> IdsFile {
    let taken = reserved.held_uids().cloned().collect();
    observed_ids_reserved(live, recorded, taken)
}

/// Observe one database while reserving every participating database's UIDs.
/// Call in DatabaseMap order so derived collisions retain deterministic salts.
pub fn observed_ids_with_reservations(
    live: &Schema,
    recorded: &IdsFile,
    reserved: &mut pbps_model::UidReservations,
) -> IdsFile {
    let observed = observed_ids_reserved(live, recorded, reserved.iter().cloned().collect());
    reserved.reserve_file(&observed);
    observed
}

fn observed_ids_reserved(live: &Schema, recorded: &IdsFile, mut taken: BTreeSet<Uid>) -> IdsFile {
    let tables_by_name: BTreeMap<&TableName, &Uid> =
        recorded.tables.iter().map(|(u, n)| (n, u)).collect();
    let columns_by_ref: BTreeMap<&ColumnRef, &Uid> =
        recorded.columns.iter().map(|(u, c)| (c, u)).collect();

    // Every recorded uid is off-limits for derivation: reusing one would make
    // the differ match a brand-new column to an unrelated recorded one and
    // report a rename that never happened.
    let roles_by_name: BTreeMap<&pbps_model::RoleName, &Uid> =
        recorded.roles.iter().map(|(u, n)| (n, u)).collect();
    taken.extend(recorded.held_uids().cloned());

    // No `..`: a new kind must say here whether it takes an observed identity (#2878).
    let Schema {
        tables,
        roles,
        extensions,
        search,
        types,
        // Sequences take identities with the part that creates one (#2721).
        sequences: _,
        // Modules carry no identity (ADR-0009 §1).
        modules: _,
        // A type's comment is no object of its own.
        type_descriptions: _,
    } = live;
    let mut observed = IdsFile::default();
    for (name, table) in tables {
        let uid = match tables_by_name.get(name) {
            Some(u) => (*u).clone(),
            None => free_uid(UidKind::Table, &name.raw().to_string(), &mut taken),
        };
        observed.tables.insert(uid, name.clone());

        for column in table.columns.keys() {
            let cref = name.column(column);
            let uid = match columns_by_ref.get(&cref) {
                Some(u) => (*u).clone(),
                None => free_uid(UidKind::Column, &cref.raw().to_string(), &mut taken),
            };
            observed.columns.insert(uid, cref);
        }
    }
    for name in roles.keys() {
        let uid = match roles_by_name.get(name) {
            Some(u) => (*u).clone(),
            None => free_uid(UidKind::Role, name.raw(), &mut taken),
        };
        observed.roles.insert(uid, name.clone());
    }
    for name in extensions.keys() {
        let uid = recorded
            .extension_uid(name)
            .cloned()
            .unwrap_or_else(|| free_uid(UidKind::Extension, name.raw(), &mut taken));
        observed.extensions.insert(uid, name.clone());
    }
    for name in search.keys() {
        let uid = recorded
            .search_uid(name)
            .cloned()
            .unwrap_or_else(|| free_uid(UidKind::Search, &name.raw().to_string(), &mut taken));
        observed.search.insert(uid, name.clone());
    }
    for name in types.keys() {
        let uid = recorded
            .type_uid(name)
            .cloned()
            .unwrap_or_else(|| free_uid(UidKind::Type, &name.raw().to_string(), &mut taken));
        observed.types.insert(uid, name.clone());
    }
    observed
}

/// Derives a uid from a name, stepping past anything already claimed.
///
/// The salt makes the walk deterministic, so the same database observed twice
/// produces the same identity file and therefore a byte-identical drift report.
fn free_uid(kind: UidKind, seed: &str, taken: &mut BTreeSet<Uid>) -> Uid {
    for salt in 0.. {
        let uid = Uid::derived(kind, seed, salt);
        if taken.insert(uid.clone()) {
            return uid;
        }
    }
    unreachable!("u32 salts exhausted against a 32^6 space")
}

#[cfg(test)]
mod tests {

    #[test]
    fn observed_role_uids_use_raw_seeds_and_preserve_distinct_recorded_holders() {
        use super::*;
        let name = pbps_model::RoleName::from("role\nline\\\u{202e}名前");
        let lookalike = pbps_model::RoleName::from(name.shown().to_string());
        let live = Schema {
            roles: [
                (name.clone(), Default::default()),
                (lookalike.clone(), Default::default()),
            ]
            .into(),
            ..Default::default()
        };
        let observed = observed_ids(&live, &IdsFile::default());
        assert_eq!(
            observed.role_uid(&name),
            Some(&Uid::derived(UidKind::Role, name.raw(), 0))
        );
        assert_eq!(
            observed.role_uid(&lookalike),
            Some(&Uid::derived(UidKind::Role, lookalike.raw(), 0))
        );
        assert_ne!(observed.role_uid(&name), observed.role_uid(&lookalike));
        assert_eq!(observed_ids(&live, &observed), observed);
    }

    /// An unrecorded live text search object never takes the uid a recorded one holds, even
    /// when its derived uid is exactly that one: the observed side would hold one uid for
    /// two names, and drift would be charged to the wrong object (ready round 1). The
    /// reservation from another record reserves them too. Negative: with no collision the
    /// first derivation stands.
    #[test]
    fn an_observed_search_object_never_takes_a_uid_a_recorded_one_holds() {
        use super::*;
        let held: pbps_model::SearchRef = "dictionary app.held".parse().unwrap();
        let fresh: pbps_model::SearchRef = "dictionary app.fresh".parse().unwrap();
        let first = Uid::derived(UidKind::Search, &fresh.raw().to_string(), 0);
        let live = Schema {
            search: [
                (
                    held.clone(),
                    pbps_model::SearchObject::Dictionary {
                        template: "pg_catalog.simple".parse().unwrap(),
                        options: Default::default(),
                    },
                ),
                (
                    fresh.clone(),
                    pbps_model::SearchObject::Dictionary {
                        template: "pg_catalog.simple".parse().unwrap(),
                        options: Default::default(),
                    },
                ),
            ]
            .into(),
            ..Default::default()
        };
        let recorded = IdsFile {
            search: [(first.clone(), held.clone())].into(),
            ..Default::default()
        };
        let observed = observed_ids(&live, &recorded);
        assert_eq!(observed.search_uid(&held), Some(&first));
        assert_eq!(observed.search.len(), 2, "{:?}", observed.search);
        assert_ne!(observed.search_uid(&fresh), Some(&first));
        // The same holds when another record, not this one, holds the uid.
        let observed = observed_ids_reserving(&live, &IdsFile::default(), &recorded);
        assert_ne!(observed.search_uid(&fresh), Some(&first));
        // Negative: nothing holds it, so the first derivation stands.
        let observed = observed_ids(&live, &IdsFile::default());
        assert_eq!(observed.search_uid(&fresh), Some(&first));
    }

    #[test]
    fn observed_uids_use_raw_table_and_column_seeds() {
        use super::*;
        let part = "a\nb\\c\u{200b}";
        let name = TableName::new("app", part);
        let mut live = pbps_model::Schema::default();
        let mut table = pbps_model::Table::default();
        table
            .columns
            .insert(part.into(), pbps_model::Column::new("int".parse().unwrap()));
        live.tables.insert(name.clone(), table);
        let observed = observed_ids(&live, &IdsFile::default());
        assert_eq!(
            observed.table_uid(&name),
            Some(&Uid::derived(UidKind::Table, &format!("app.{part}"), 0))
        );
        assert_eq!(
            observed.column_uid(&name.column(part)),
            Some(&Uid::derived(
                UidKind::Column,
                &format!("app.{part}.{part}"),
                0
            ))
        );
        // Re-reading the same names retains both identities, without deriving new ones.
        assert_eq!(observed_ids(&live, &observed), observed);
        assert_ne!(
            Uid::derived(UidKind::Table, &format!("app.{part}"), 0),
            Uid::derived(UidKind::Table, r"app.a\nb\c\u{200b}", 0)
        );
    }

    use super::*;
    use indexmap::IndexMap;
    use pbps_model::{Column, ColumnType, Table};

    fn t(s: &str) -> TableName {
        s.parse().unwrap()
    }

    fn schema(names: &[&str]) -> Schema {
        let mut s = Schema::default();
        for n in names {
            let mut columns = IndexMap::new();
            columns.insert(
                "id".into(),
                Column::new("int".parse::<ColumnType>().unwrap()),
            );
            s.tables.insert(
                t(n),
                Table {
                    columns,
                    ..Default::default()
                },
            );
        }
        s
    }

    #[test]
    fn row_security_is_an_owned_part_even_when_policies_are_disabled() {
        let mut t = pbps_model::Table::default();
        assert!(own_parts(&t).is_empty());
        t.row_security.forced = true;
        assert_eq!(own_parts(&t), ["row-security flags"]);
        t.row_security = Default::default();
        t.row_policies
            .insert("p".into(), pbps_model::RowPolicy::default());
        assert_eq!(own_parts(&t), ["row-security policies"]);
    }

    fn ids(entries: &[(&str, &str)]) -> IdsFile {
        let mut ids = IdsFile::default();
        for (uid, name) in entries {
            ids.tables.insert(uid.parse::<Uid>().unwrap(), t(name));
        }
        ids
    }

    /// A text search object the database holds is in the scoped read, so that the plan can
    /// compare it with the declaration and the recorded state can hold it (DEC-2728.1).
    #[test]
    fn the_text_search_objects_of_the_database_are_kept_in_scope() {
        use pbps_model::{SearchKind, SearchObject, SearchRef};
        let mut live = schema(&["dbo.customer"]);
        let key = SearchRef::new(SearchKind::Dictionary, "app.d".parse().unwrap());
        live.search.insert(
            key.clone(),
            SearchObject::Dictionary {
                template: "pg_catalog.simple".parse().unwrap(),
                options: Default::default(),
            },
        );
        let scoped = scope(
            &live,
            &IdsFile::default(),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(scoped.schema.search.keys().collect::<Vec<_>>(), [&key]);
        // Negative: a database with none scopes to none.
        let none = scope(
            &schema(&["dbo.customer"]),
            &IdsFile::default(),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert!(none.schema.search.is_empty());
    }

    /// A standalone sequence the database holds is in the scoped read, so that the plan can
    /// compare it with the declaration and the recorded state can hold it (DEC-2721.1).
    #[test]
    fn the_standalone_sequences_of_the_database_are_kept_in_scope() {
        let mut live = schema(&["dbo.customer"]);
        let key: pbps_model::ObjectName = "app.order_no".parse().unwrap();
        live.sequences.insert(
            key.clone(),
            pbps_model::Sequence {
                ty: pbps_model::ColumnType::simple("bigint"),
                start: 1,
                increment: 1,
                options: Default::default(),
            },
        );
        let scoped = scope(
            &live,
            &IdsFile::default(),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(scoped.schema.sequences.keys().collect::<Vec<_>>(), [&key]);
        // Negative: a database with none scopes to none.
        let none = scope(
            &schema(&["dbo.customer"]),
            &IdsFile::default(),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert!(none.schema.sequences.is_empty());
    }

    #[test]
    fn only_the_declared_tables_are_kept() {
        let scoped = scope(
            &schema(&["dbo.customer", "dbo.order", "dbo.legacy_audit"]),
            &ids(&[("t_aaaaaa", "dbo.customer"), ("t_bbbbbb", "dbo.order")]),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(
            scoped.schema.tables.keys().collect::<Vec<_>>(),
            vec![&t("dbo.customer"), &t("dbo.order")]
        );
        assert_eq!(scoped.unmanaged, vec![t("dbo.legacy_audit")]);
        assert!(scoped.missing.is_empty());
    }

    /// A partition of a managed parent that nobody declared is named, with
    /// the commands that adopt it: the parent routes rows into it, so it is
    /// not somebody else's table. A partition of an unmanaged parent is just
    /// unmanaged, and a managed one is kept (#1170).
    #[test]
    fn an_undeclared_partition_of_a_managed_parent_is_named() {
        let partition_of = |parent: &str| Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: t(parent),
                bound: pbps_model::PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Default::default()
        };
        let mut live = schema(&["app.ev", "app.other"]);
        live.tables.insert(t("app.ev_rest"), partition_of("app.ev"));
        live.tables
            .insert(t("app.other_rest"), partition_of("app.other"));
        let scoped = scope(
            &live,
            &ids(&[("t_aaaaaa", "app.ev")]),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(scoped.unexpressible.len(), 1, "{:?}", scoped.unexpressible);
        assert!(
            scoped.unexpressible[0]
                .contains("app.ev_rest is a partition of the managed table app.ev")
                && scoped.unexpressible[0].contains("pbps pull")
                && scoped.unexpressible[0].contains("pbps baseline"),
            "{:?}",
            scoped.unexpressible
        );
        assert!(scoped.unmanaged.contains(&t("app.other_rest")));
        // Declared and recorded, it is managed like any table.
        let scoped = scope(
            &live,
            &ids(&[("t_aaaaaa", "app.ev"), ("t_bbbbbb", "app.ev_rest")]),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert!(
            scoped.unexpressible.is_empty(),
            "{:?}",
            scoped.unexpressible
        );
        assert!(scoped.schema.tables.contains_key(&t("app.ev_rest")));
    }

    /// A managed parent whose partitions are external (#1533) is marked so,
    /// and a partition of it pbps holds no uid for is left out, neither
    /// unmanaged nor refused, while it is only what the parent makes it. One
    /// with parts of its own is refused, naming them; one pbps holds a uid for
    /// is refused too; and a parent not named external still refuses its
    /// undeclared partitions (#1170).
    #[test]
    fn an_external_parents_partitions_are_left_out_while_they_are_its_own() {
        let partition_of = |parent: &str| Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: t(parent),
                bound: pbps_model::PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Default::default()
        };
        let mut live = schema(&["app.ev"]);
        live.tables.get_mut(&t("app.ev")).unwrap().partition_by = Some(pbps_model::PartitionBy {
            columns: vec!["id".into()],
            external: false,
            strategy: Default::default(),
        });
        live.tables.insert(t("app.ev_p1"), partition_of("app.ev"));
        live.tables.insert(t("app.ev_p2"), partition_of("app.ev"));
        let parents = BTreeSet::from([t("app.ev")]);
        let managed = ids(&[("t_aaaaaa", "app.ev")]);
        let scoped = scope(&live, &managed, &BTreeSet::new(), &parents);
        assert!(
            scoped.unexpressible.is_empty(),
            "{:?}",
            scoped.unexpressible
        );
        assert_eq!(
            scoped.external.keys().collect::<Vec<_>>(),
            [&t("app.ev_p1"), &t("app.ev_p2")]
        );
        assert!(scoped.unmanaged.is_empty(), "{:?}", scoped.unmanaged);
        assert_eq!(scoped.schema.tables.len(), 1);
        assert!(
            scoped.schema.tables[&t("app.ev")]
                .partition_by
                .as_ref()
                .is_some_and(|by| by.external)
        );

        // Negative: a partition with an index and a storage parameter of its
        // own is refused, by name and by part.
        let mut extra = live.clone();
        let p2 = extra.tables.get_mut(&t("app.ev_p2")).unwrap();
        p2.indexes.insert(
            "ev_p2_i".into(),
            pbps_model::Index {
                columns: vec![pbps_model::IndexColumn {
                    key: pbps_model::IndexKey::Column("id".into()),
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
        p2.storage_parameters
            .insert("fillfactor".into(), "70".into());
        let scoped = scope(&extra, &managed, &BTreeSet::new(), &parents);
        assert_eq!(scoped.unexpressible.len(), 1, "{:?}", scoped.unexpressible);
        assert!(
            scoped.unexpressible[0].contains(
                "app.ev_p2 is a partition of the managed table app.ev, whose partitions are \
                 external, and holds indexes, storage parameters of its own"
            ),
            "{:?}",
            scoped.unexpressible
        );
        assert_eq!(
            scoped.external.keys().collect::<Vec<_>>(),
            [&t("app.ev_p1")]
        );

        // Negative: a partition pbps holds a uid for is two owners for one
        // table, refused rather than kept or handed over (#1833 review).
        let scoped = scope(
            &live,
            &ids(&[("t_aaaaaa", "app.ev"), ("t_bbbbbb", "app.ev_p1")]),
            &BTreeSet::new(),
            &parents,
        );
        assert!(!scoped.schema.tables.contains_key(&t("app.ev_p1")));
        assert!(
            scoped.unexpressible.iter().any(|u| u.contains(
                "app.ev_p1 is a partition pbps holds of the managed table app.ev, whose \
                 partitions are external"
            )),
            "{:?}",
            scoped.unexpressible
        );
        assert_eq!(
            scoped.external.keys().collect::<Vec<_>>(),
            [&t("app.ev_p2")]
        );

        // Negative: not named external, the undeclared partitions are refused.
        let scoped = scope(&live, &managed, &BTreeSet::new(), &BTreeSet::new());
        assert_eq!(scoped.unexpressible.len(), 2, "{:?}", scoped.unexpressible);
        assert!(scoped.external.is_empty());
        assert!(
            scoped.schema.tables[&t("app.ev")]
                .partition_by
                .as_ref()
                .is_some_and(|by| !by.external)
        );
    }

    /// Somebody else's table is not drift. Without this the check would fire on
    /// the first run in every database that has any history.
    #[test]
    fn an_unmanaged_table_does_not_change_the_managed_state() {
        let ids = ids(&[("t_aaaaaa", "dbo.customer")]);
        assert_eq!(
            scope(
                &schema(&["dbo.customer"]),
                &ids,
                &BTreeSet::new(),
                &BTreeSet::new()
            )
            .schema,
            scope(
                &schema(&["dbo.customer", "dbo.other_tool"]),
                &ids,
                &BTreeSet::new(),
                &BTreeSet::new()
            )
            .schema,
        );
    }

    /// A declared table the database does not have must be named, not silently
    /// skipped: it is either a hand-dropped table or an ids file describing a
    /// different database.
    #[test]
    fn a_declared_table_missing_from_the_database_is_reported() {
        let scoped = scope(
            &schema(&["dbo.customer"]),
            &ids(&[("t_aaaaaa", "dbo.customer"), ("t_bbbbbb", "dbo.order")]),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(scoped.missing, vec![t("dbo.order")]);
        assert!(scoped.unmanaged.is_empty());
    }

    #[test]
    fn an_empty_identity_file_manages_nothing() {
        let scoped = scope(
            &schema(&["dbo.customer"]),
            &IdsFile::default(),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert!(scoped.schema.tables.is_empty());
        assert_eq!(scoped.unmanaged, vec![t("dbo.customer")]);
    }

    /// Columns need their own fixture here: `observed_ids` is entirely about
    /// which columns exist, which the table-level helper above ignores.
    fn schema_with(spec: &[(&str, &[&str])]) -> Schema {
        let mut s = Schema::default();
        for (name, cols) in spec {
            let mut columns = IndexMap::new();
            for c in *cols {
                columns.insert(
                    (*c).into(),
                    Column::new("int".parse::<ColumnType>().unwrap()),
                );
            }
            s.tables.insert(
                t(name),
                Table {
                    columns,
                    ..Default::default()
                },
            );
        }
        s
    }

    fn recorded(tables: &[(&str, &str)], columns: &[(&str, &str)]) -> IdsFile {
        let mut ids = IdsFile::default();
        for (uid, name) in tables {
            ids.tables.insert(uid.parse::<Uid>().unwrap(), t(name));
        }
        for (uid, cref) in columns {
            ids.columns
                .insert(uid.parse::<Uid>().unwrap(), cref.parse().unwrap());
        }
        ids
    }

    #[test]
    fn an_object_that_still_exists_keeps_its_recorded_identity() {
        let ids = recorded(
            &[("t_aaaaaa", "dbo.customer")],
            &[("c_bbbbbb", "dbo.customer.email")],
        );
        let observed = observed_ids(&schema_with(&[("dbo.customer", &["email"])]), &ids);
        assert_eq!(observed.tables, ids.tables);
        assert_eq!(observed.columns, ids.columns);
    }

    /// The two cases a shared identity file makes invisible, and the whole
    /// reason this function exists.
    #[test]
    fn a_hand_added_column_gets_an_identity_and_a_dropped_one_loses_its_place() {
        let ids = recorded(
            &[("t_aaaaaa", "dbo.customer")],
            &[
                ("c_bbbbbb", "dbo.customer.email"),
                ("c_cccccc", "dbo.customer.gone"),
            ],
        );
        let observed = observed_ids(
            &schema_with(&[("dbo.customer", &["email", "nickname"])]),
            &ids,
        );

        // Sorted by name, because the map is keyed by uid and uid order is not
        // name order.
        let mut names: Vec<String> = observed
            .columns
            .values()
            .map(|name| name.raw().to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["dbo.customer.email", "dbo.customer.nickname"]);
        assert!(
            !observed.columns.values().any(|c| c.name == "gone".into()),
            "a dropped column must not appear, or the differ cannot see the drop"
        );
        assert!(
            observed.columns.keys().all(|u| u.as_str() != "c_cccccc"),
            "the dropped column's uid must not be handed to another column"
        );
    }

    /// The report is fed to a hook. A payload that differs between two runs
    /// over an unchanged database cannot be deduplicated by whatever receives
    /// it.
    #[test]
    fn observing_the_same_database_twice_gives_the_same_identities() {
        let live = schema_with(&[("dbo.customer", &["email", "nickname"])]);
        let ids = recorded(&[("t_aaaaaa", "dbo.customer")], &[]);
        assert_eq!(observed_ids(&live, &ids), observed_ids(&live, &ids));
    }

    /// A derived uid colliding with a recorded one would make the differ match
    /// a new column to an unrelated old one and report a rename that never
    /// happened.
    #[test]
    fn a_derived_identity_never_collides_with_a_recorded_one() {
        let live = schema_with(&[("dbo.customer", &["nickname"])]);
        // Claim the uid derivation would otherwise hand out.
        let clash = Uid::derived(UidKind::Column, "dbo.customer.nickname", 0);
        let mut ids = recorded(&[("t_aaaaaa", "dbo.customer")], &[]);
        ids.columns
            .insert(clash.clone(), "dbo.other.x".parse().unwrap());

        let observed = observed_ids(&live, &ids);
        let assigned = observed.columns.keys().next().unwrap();
        assert_ne!(assigned, &clash);
        assert_eq!(
            assigned,
            &Uid::derived(UidKind::Column, "dbo.customer.nickname", 1),
            "the walk past a collision must be deterministic too"
        );
    }

    /// A table nobody recorded is still observable — that is how a hand-created
    /// table inside the managed set becomes visible at all.
    #[test]
    fn an_unrecorded_table_is_given_an_identity() {
        let observed = observed_ids(
            &schema_with(&[("dbo.brand_new", &["id"])]),
            &IdsFile::default(),
        );
        assert_eq!(observed.tables.len(), 1);
        assert_eq!(observed.columns.len(), 1);
    }

    // ---- modules (ADR-0002) ----

    fn with_module(mut schema: Schema, name: &str) -> Schema {
        schema.modules.insert(
            name.parse().unwrap(),
            pbps_model::Module {
                kind: pbps_model::ModuleKind::View,
                description: None,
                definition: "SELECT 1".into(),
                options: Default::default(),
            },
        );
        schema
    }

    /// A module nobody manages is somebody else's object, exactly like an
    /// undeclared table: pbps neither changes nor drops it, and drift must not
    /// fire on it.
    #[test]
    fn only_the_named_modules_are_in_scope() {
        let live = with_module(
            with_module(schema(&["dbo.customer"]), "dbo.v_mine"),
            "dbo.v_theirs",
        );
        let managed = BTreeSet::from(["dbo.v_mine".parse::<ModuleId>().unwrap()]);
        let scoped = scope(
            &live,
            &ids(&[("t_aaaaaa", "dbo.customer")]),
            &managed,
            &BTreeSet::new(),
        );

        assert_eq!(scoped.schema.modules.len(), 1);
        assert!(
            scoped
                .schema
                .modules
                .contains_key(&"dbo.v_mine".parse().unwrap())
        );
        assert_eq!(
            scoped.unmanaged_modules,
            vec!["dbo.v_theirs".parse::<ModuleId>().unwrap()]
        );
    }

    // ---- roles (ADR-0005) ----

    /// A role outside the ids file is somebody else's, and inside a managed
    /// role only the grants on managed objects are compared: a grant on a
    /// table nobody declares is not one the declarations may name, so the
    /// next plan must not propose revoking it.
    #[test]
    fn a_serial_marker_has_the_scope_of_its_owning_table() {
        use pbps_model::{Permission, Role};
        let mut live = schema(&["dbo.customer", "dbo.other"]);
        live.roles.insert(
            "writer".into(),
            Role {
                grants: [
                    (
                        "dbo.customer".parse().unwrap(),
                        [Permission::SerialSequences].into(),
                    ),
                    (
                        "dbo.other".parse().unwrap(),
                        [Permission::SerialSequences].into(),
                    ),
                ]
                .into(),
                ..Role::default()
            },
        );
        let mut recorded = ids(&[("t_aaaaaa", "dbo.customer")]);
        recorded
            .roles
            .insert("r_aaaaaa".parse().unwrap(), "writer".into());
        let scoped = scope(&live, &recorded, &BTreeSet::new(), &BTreeSet::new());
        assert_eq!(
            scoped.schema.roles["writer"].grants,
            [(
                "dbo.customer".parse().unwrap(),
                [Permission::SerialSequences].into()
            )]
            .into()
        );
    }

    #[test]
    fn explicit_sequence_grants_are_scoped_to_the_serials_table() {
        let mut live = schema(&["dbo.customer", "dbo.other"]);
        live.roles.insert(
            "reader".into(),
            pbps_model::Role {
                grants: [
                    (
                        "sequence::dbo.customer.id".parse().unwrap(),
                        [pbps_model::Permission::Usage].into(),
                    ),
                    (
                        "sequence::dbo.other.id".parse().unwrap(),
                        [pbps_model::Permission::Select].into(),
                    ),
                ]
                .into(),
                ..Default::default()
            },
        );
        let mut recorded = ids(&[("t_aaaaaa", "dbo.customer")]);
        recorded
            .roles
            .insert("r_aaaaaa".parse().unwrap(), "reader".into());
        let scoped = scope(&live, &recorded, &BTreeSet::new(), &BTreeSet::new());
        assert_eq!(scoped.schema.roles["reader"].grants.len(), 1);
        assert!(
            scoped.schema.roles["reader"]
                .grants
                .contains_key(&"sequence::dbo.customer.id".parse().unwrap())
        );
        assert!(
            !scoped.schema.roles["reader"]
                .grants
                .contains_key(&"sequence::dbo.other.id".parse().unwrap())
        );
    }

    #[test]
    fn roles_are_scoped_by_the_ids_file_and_their_grants_by_the_managed_set() {
        let mut live = schema(&["dbo.customer", "dbo.other"]);
        let mut reader = pbps_model::Role::default();
        for target in ["dbo.customer", "dbo.other", "schema::app"] {
            reader.grants.insert(
                target.parse().unwrap(),
                [pbps_model::Permission::Select].into_iter().collect(),
            );
        }
        live.roles.insert("app_reader".into(), reader);
        live.roles
            .insert("someone_elses".into(), pbps_model::Role::default());

        let mut recorded = ids(&[("t_aaaaaa", "dbo.customer")]);
        recorded
            .roles
            .insert("r_aaaaaa".parse().unwrap(), "app_reader".into());
        recorded
            .roles
            .insert("r_bbbbbb".parse().unwrap(), "gone".into());

        let scoped = scope(&live, &recorded, &BTreeSet::new(), &BTreeSet::new());
        assert_eq!(
            scoped.unmanaged_roles,
            vec![pbps_model::RoleName::from("someone_elses")]
        );
        assert_eq!(
            scoped.missing_roles,
            vec![pbps_model::RoleName::from("gone")]
        );
        let kept: Vec<String> = scoped.schema.roles["app_reader"]
            .grants
            .keys()
            .map(|name| name.raw().to_string())
            .collect();
        assert_eq!(kept, ["dbo.customer", "schema::app"]);
        assert!(!scoped.schema.roles.contains_key("someone_elses"));
    }

    /// A managed routine does not make a grant on a table of its name this
    /// project's business.
    ///
    /// The two are one object on SQL Server and two on PostgreSQL — measured,
    /// a table `app.f` and a function `app.f(integer)` coexist there — and an
    /// id carrying a signature is only an identity on the engine that keeps
    /// them apart. Kept, the differ built a `REVOKE ... ON TABLE app.f`
    /// against an object outside the ids file.
    #[test]
    fn a_managed_routine_does_not_put_a_table_of_its_name_in_scope() {
        let mut live = schema(&["app.f"]);
        let mut reader = pbps_model::Role::default();
        for target in ["app.f", "app.f(integer)"] {
            reader.grants.insert(
                target.parse().unwrap(),
                [pbps_model::Permission::Select].into_iter().collect(),
            );
        }
        live.roles.insert("app_reader".into(), reader);
        let mut recorded = IdsFile::default();
        recorded
            .roles
            .insert("r_aaaaaa".parse().unwrap(), "app_reader".into());
        let managed = BTreeSet::from(["app.f(integer)".parse::<ModuleId>().unwrap()]);

        let scoped = scope(&live, &recorded, &managed, &BTreeSet::new());
        let kept: Vec<String> = scoped.schema.roles["app_reader"]
            .grants
            .keys()
            .map(|name| name.raw().to_string())
            .collect();
        assert_eq!(
            kept,
            ["app.f(integer)"],
            "the routine is managed; the table of that name is nobody's business here"
        );
    }

    #[test]
    fn an_observed_role_keeps_its_recorded_uid_and_a_new_one_is_derived() {
        let mut live = schema(&["dbo.customer"]);
        live.roles
            .insert("app_reader".into(), pbps_model::Role::default());
        live.roles
            .insert("hand_made".into(), pbps_model::Role::default());
        let mut recorded = ids(&[("t_aaaaaa", "dbo.customer")]);
        recorded
            .roles
            .insert("r_aaaaaa".parse().unwrap(), "app_reader".into());
        let observed = observed_ids(&live, &recorded);
        assert_eq!(
            observed.role_uid(&pbps_model::RoleName::from("app_reader")),
            Some(&"r_aaaaaa".parse().unwrap())
        );
        let derived = observed
            .role_uid(&pbps_model::RoleName::from("hand_made"))
            .unwrap();
        assert_eq!(derived.kind(), UidKind::Role);
        assert_eq!(
            observed_ids(&live, &recorded).role_uid(&pbps_model::RoleName::from("hand_made")),
            Some(derived),
            "the same database observed twice gets the same identity"
        );
    }
}
