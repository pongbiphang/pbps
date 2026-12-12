//! The deployment authorization context: who a plan deploys as, and exactly
//! what that principal may do to the schemas and objects in scope (ADR-0016
//! case 16; SPEC §9.3.3, §7.6).
//!
//! The deployer is the planning connection's `current_user`, which is the
//! login apply will use — never the scratch administrator and never the
//! discovery session. What matters for binding is the *effective* answer the
//! engine gives to "may this principal use this schema, create in it, read
//! this table": `has_schema_privilege` and friends already fold in role
//! inheritance, ownership and PUBLIC, so the context records the engine's own
//! answers rather than re-deriving them from raw ACLs. The switchable roles
//! and role attributes are kept too, because reproduction (#610's scratch
//! side) has to recreate a principal that gives the same answers, and a
//! superuser or a `SET ROLE` target changes them.
//!
//! Unreadable is not empty: a catalog a least-privilege deployer cannot read
//! is an error, never an authorization context with nothing in it.

mod schema_acl;

pub use schema_acl::SchemaAcl;

use super::ROLE_BATCH;
use pbps_db::resolver::environment::DeploymentPrincipal;
use pbps_db::transport::{ExecuteConnection, QueryConnection};
use pbps_db::{DbError, Row};
use std::collections::{BTreeMap, BTreeSet};

/// The versioned name of this authorization rule, measured on 16 and 18.
/// `pg-auth-v3`: the context no longer carries the preload settings
/// (DEC-3437.1).
pub const RULE: &str = "pg-auth-v3";

/// The privileges the context measures for each kind of object. Enough to
/// bind a creation against existing objects; not an audit of every grant.
const SCHEMA_PRIVILEGES: &[&str] = &["USAGE", "CREATE"];
/// Whether a role- or database-level default is part of the context: the
/// write path's `search_path`, and every setting the compatibility rule
/// compares. The rule reads the target's effective values as the deployer,
/// which its login defaults shape, so a compared setting the context did not
/// carry — a role default for `default_text_search_config`, say — kept the
/// image's value on scratch and refused a reproducible scope; the list is
/// the compatibility module's own, not a shorter copy (finding on #688).
/// The preload settings are not compared, so a default for one is not
/// replayed: naming a library the scratch lacks, it would stop the run login
/// from logging in (measured on 16 and 18, DEC-3437.1).
fn is_context_setting(name: &str) -> bool {
    name == "search_path"
        || super::compatibility::SETTINGS.contains(&name)
        || super::compatibility::OPTIONAL_SETTINGS.contains(&name)
}

/// The settings the engine stores and parses as a quoted identifier list
/// (`GUC_LIST_QUOTE`; the set pg_dump's `variable_is_guc_list_quote` names).
/// Their stored text is a rendered list — `"$user", public` — and replayed
/// as one string literal it becomes one element spelled like the list, so
/// the commonest role default of all did not reproduce and every such
/// deployer was refused (measured on 18; finding on #688). Each element goes
/// back as its own literal, which the engine renders to the same text.
pub(crate) const LIST_QUOTE_SETTINGS: &[&str] = &[
    "search_path",
    "session_preload_libraries",
    "shared_preload_libraries",
    "local_preload_libraries",
    "temp_tablespaces",
];

/// The right-hand side of `ALTER ROLE ... SET name = ...` that stores the
/// target's text for `name` again.
pub(crate) fn setting_value(name: &str, value: &str) -> Result<String, DbError> {
    if !LIST_QUOTE_SETTINGS.contains(&name) {
        return Ok(literal(value));
    }
    let elements = pbps_db::resolver::environment::guc_list(value).ok_or_else(|| {
        DbError::BadRow(format!(
            "the default for {name} is not a list the engine can read: {value}"
        ))
    })?;
    Ok(elements
        .iter()
        .map(|element| literal(element))
        .collect::<Vec<_>>()
        .join(", "))
}

/// What one in-scope schema grants: its owner, the deployer's effective
/// answers (for comparison), and the raw ACL (for reconstruction). The ACL
/// retains Default separately from Explicit grants keyed by grantee role
/// name, with `PUBLIC` for the pseudo-role, so a
/// reconstruction can grant the same privileges to the same mapped roles and
/// the effective answer follows from the reproduced membership.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SchemaAuthorization {
    pub owner: pbps_model::RoleName,
    pub privileges: BTreeMap<String, bool>,
    pub acl: SchemaAcl,
}

/// One explicit grant on a schema as `aclexplode` reports it: the privilege,
/// whether it came WITH GRANT OPTION, and the role recorded as its grantor.
/// The grantor is kept because a revoke is grantor-specific: a reproduction
/// that regranted everything as the administrator could not have the
/// deployer's own planned revoke take, and a valid plan would be refused
/// (finding on #688).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub struct Grant {
    pub privilege: String,
    pub grantable: bool,
    pub grantor: pbps_model::RoleName,
}

/// A role in the deployer's authorization closure, and what about it a
/// reproduction must mirror.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RoleAttributes {
    pub superuser: bool,
    pub inherit: bool,
    pub bypass_rls: bool,
    /// Whether the deployer can `SET ROLE` to it (session_user ≠ current_user
    /// reproduction), whether it inherits its privileges, or both.
    pub can_set: bool,
    pub inherits: bool,
}

/// The full context, canonicalised deterministically for the fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AuthorizationContext {
    pub principal: DeploymentPrincipal,
    pub schemas: BTreeMap<String, SchemaAuthorization>,
    pub roles: BTreeMap<pbps_model::RoleName, RoleAttributes>,
    /// Effective role- and database-scoped settings for the deployer, keyed
    /// `<scope>:<name>` where scope is `role`, `database` or `database-role`.
    pub settings: BTreeMap<String, String>,
}

impl AuthorizationContext {
    /// A stable byte string over every field, for hashing into a fingerprint.
    /// `BTreeMap` ordering makes it deterministic; a changed answer, owner,
    /// attribute or setting changes the bytes.
    pub fn canonical(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("authorization context serialises")
    }
}

pub async fn principal(conn: &mut impl QueryConnection) -> Result<DeploymentPrincipal, DbError> {
    let rows = conn
        .query(
            "SELECT current_user::text AS effective, session_user::text AS login, \
             pg_catalog.current_setting('is_superuser') AS superuser",
        )
        .await?;
    let [row] = rows.as_slice() else {
        return Err(DbError::BadRow(
            "deployer principal expected one row".into(),
        ));
    };
    Ok(DeploymentPrincipal {
        login: required(row, "login", "the session user")?,
        effective: required(row, "effective", "the current user")?.into(),
        superuser: required(row, "superuser", "the superuser flag")? == "on",
    })
}

/// Reads the deployer's authorization for the in-scope schemas and the
/// objects in them, as the current principal. Every `has_*_privilege` is
/// evaluated by the engine as that principal, so inheritance and ownership
/// are the engine's to compute, not this reader's.
pub async fn read(
    conn: &mut impl QueryConnection,
    schemas: &[String],
) -> Result<AuthorizationContext, DbError> {
    let principal = principal(conn).await?;
    let mut schema_auth = BTreeMap::new();
    for schema in schemas {
        let owner = schema_owner(conn, schema).await?;
        schema_auth.insert(
            schema.clone(),
            SchemaAuthorization {
                owner,
                privileges: schema_privileges(conn, schema).await?,
                acl: schema_acl(conn, schema).await?,
            },
        );
    }
    // In-scope object privileges are reconstructed and verified once the
    // objects exist on scratch, which is #613; a fresh scratch database has
    // none to compare here, so they are not captured in this step.
    Ok(AuthorizationContext {
        principal,
        schemas: schema_auth,
        roles: role_attributes(conn).await?,
        settings: settings(conn).await?,
    })
}

async fn schema_owner(
    conn: &mut impl QueryConnection,
    schema: &str,
) -> Result<pbps_model::RoleName, DbError> {
    let rows = conn
        .query(&format!(
            "SELECT pg_catalog.pg_get_userbyid(n.nspowner) AS owner \
             FROM pg_catalog.pg_namespace n WHERE n.nspname = {}",
            literal(schema)
        ))
        .await?;
    match rows.as_slice() {
        [row] => required(row, "owner", "a schema's owner").map(Into::into),
        // A schema the deployer cannot see is not an owner of nothing: it is
        // a scope the context could not be established for.
        [] => Err(DbError::BadRow(format!(
            "the in-scope schema {schema} is not visible to the deployer"
        ))),
        _ => Err(DbError::BadRow(format!(
            "the in-scope schema {schema} is ambiguous"
        ))),
    }
}

/// Retain the namespace header even when no ACL entries explode: NULL is
/// the owner's default, while an explicit empty ACL denies ordinary owner
/// privileges (DEC-699.1). The reader stays in its caller's snapshot.
async fn schema_acl(conn: &mut impl QueryConnection, schema: &str) -> Result<SchemaAcl, DbError> {
    let rows = conn
        .query(&format!(
            "SELECT n.oid::text AS namespace, (n.nspacl IS NULL)::text AS default_acl, \
                    a.grantee::text AS grantee_oid, \
                    CASE WHEN a.grantee = 0 THEN 'PUBLIC' \
                         ELSE pg_catalog.pg_get_userbyid(a.grantee)::text END AS grantee, \
                    pg_catalog.pg_get_userbyid(a.grantor)::text AS grantor, \
                    a.privilege_type AS privilege, a.is_grantable::text AS grantable \
             FROM pg_catalog.pg_namespace n \
             LEFT JOIN LATERAL pg_catalog.aclexplode(n.nspacl) AS a ON true \
             WHERE n.nspname = {} ORDER BY 3, 5, 6",
            literal(schema)
        ))
        .await?;
    schema_acl::decode(rows.iter().map(|row| {
        Ok(schema_acl::Fields {
            namespace: row.try_get::<&str>("namespace")?,
            default_acl: row.try_get::<&str>("default_acl")?,
            grantee_oid: row.try_get::<&str>("grantee_oid")?,
            grantee: row.try_get::<&str>("grantee")?,
            grantor: row.try_get::<&str>("grantor")?,
            privilege: row.try_get::<&str>("privilege")?,
            grantable: row.try_get::<&str>("grantable")?,
        })
    }))
}

async fn schema_privileges(
    conn: &mut impl QueryConnection,
    schema: &str,
) -> Result<BTreeMap<String, bool>, DbError> {
    let mut privileges = BTreeMap::new();
    for privilege in SCHEMA_PRIVILEGES {
        let rows = conn
            .query(&format!(
                "SELECT pg_catalog.has_schema_privilege({}, {})::text AS allowed",
                literal(schema),
                literal(privilege)
            ))
            .await?;
        privileges.insert((*privilege).to_owned(), boolean(&rows, "allowed")?);
    }
    Ok(privileges)
}

/// Every role in the deployer's membership closure, including one that
/// permits neither switching nor inheritance. The engine answers inheritance
/// with `USAGE` and switching with `SET`; `MEMBER` is only the inventory.
async fn role_attributes(
    conn: &mut impl QueryConnection,
) -> Result<BTreeMap<pbps_model::RoleName, RoleAttributes>, DbError> {
    let rows = conn
        .query(
            "SELECT r.rolname::text AS name, r.rolsuper::text AS superuser, r.rolinherit::text AS inherit, \
                    r.rolbypassrls::text AS bypass_rls, \
                    pg_catalog.pg_has_role(r.oid, 'SET')::text AS can_set, \
                    pg_catalog.pg_has_role(r.oid, 'USAGE')::text AS inherits \
             FROM pg_catalog.pg_roles r \
             WHERE pg_catalog.pg_has_role(r.oid, 'MEMBER') OR pg_catalog.pg_has_role(r.oid, 'USAGE') \
             ORDER BY 1",
        )
        .await?;
    let mut roles = BTreeMap::new();
    for row in &rows {
        roles.insert(
            required(row, "name", "a role's name")?.into(),
            RoleAttributes {
                superuser: flag(row, "superuser")?,
                inherit: flag(row, "inherit")?,
                bypass_rls: flag(row, "bypass_rls")?,
                can_set: flag(row, "can_set")?,
                inherits: flag(row, "inherits")?,
            },
        );
    }
    if roles.is_empty() {
        // The deployer is a member of at least itself; an empty answer is a
        // read that did not run, not a principal with no roles.
        return Err(DbError::BadRow(
            "the deployer's role membership could not be read".into(),
        ));
    }
    Ok(roles)
}

/// Role- and database-scoped defaults that pin one of the rule's GUCs for
/// this session. Read from `pg_db_role_setting`: the database's, the login
/// role's (`session_user`), and their combination. The effective role's own
/// defaults are not part of the session: PostgreSQL applies role defaults at
/// login and not on `SET ROLE`, so after a switch they apply nowhere, and
/// reading them under the same key as the login's would let one overwrite
/// the other (finding on #688).
async fn settings(conn: &mut impl QueryConnection) -> Result<BTreeMap<String, String>, DbError> {
    let rows = conn
        .query(
            "SELECT CASE \
                      WHEN s.setdatabase <> 0 AND s.setrole <> 0 THEN 'database-role' \
                      WHEN s.setdatabase <> 0 THEN 'database' \
                      ELSE 'role' END AS scope, \
                    e.entry AS entry \
             FROM pg_catalog.pg_db_role_setting s \
             CROSS JOIN LATERAL pg_catalog.unnest(s.setconfig) AS e(entry) \
             WHERE (s.setrole = 0 OR s.setrole = session_user::regrole) \
               AND (s.setdatabase = 0 OR s.setdatabase = (SELECT oid FROM pg_catalog.pg_database WHERE datname = current_database()))",
        )
        .await?;
    let mut settings = BTreeMap::new();
    for row in &rows {
        let scope = required(row, "scope", "a setting's scope")?;
        let entry = required(row, "entry", "a setting entry")?;
        let Some((name, value)) = entry.split_once('=') else {
            continue;
        };
        if is_context_setting(name) {
            settings.insert(format!("{scope}:{name}"), value.to_owned());
        }
    }
    Ok(settings)
}

/// A run-local role reconstruction plan: each logical role in a target
/// context mapped to a unique role this run created and will drop, so nothing
/// pre-existing on a shared server is touched, shadowed, or left behind. The
/// mapping is total over the deployer, its role closure, every in-scope owner
/// and every schema grantee.
#[derive(Debug, Clone)]
pub struct RoleMap {
    to_run_local: BTreeMap<pbps_model::RoleName, pbps_model::RoleName>,
    /// `to_run_local` the other way round, so the comparison after a
    /// reproduction finds the logical role of each run-local one in a lookup
    /// and not a scan of the map: a superuser's closure is every role in the
    /// cluster, and a scan per role is quadratic in it (#2049).
    to_logical: BTreeMap<pbps_model::RoleName, pbps_model::RoleName>,
    run_login: pbps_model::RoleName,
}

/// Whether a schema is one the engine itself provides: `information_schema`
/// and the `pg_` namespaces, created by initdb in every database, owned by
/// the bootstrap superuser (whose name varies by installation) with the
/// default ACL, and not droppable — `DROP SCHEMA information_schema` fails
/// on the objects that depend on it (measured on 18). Such a schema reaches
/// the scope as a write-path extra. It is neither recreated nor reconciled
/// by ACL on scratch, since scratch already has the engine's own; what is
/// compared is the deployer's effective privileges on it, which is what
/// binding depends on (finding on #688). The pull never manages objects in
/// these schemas (DECISIONS 276), so none is ever an in-scope schema.
pub fn is_system_schema(name: &str) -> bool {
    name == "information_schema" || name.starts_with("pg_")
}

/// Whether a role is one of the engine's predefined roles, which a
/// reproduction grants membership in rather than clones. Their capabilities
/// live in the role identity — `pg_read_all_settings` is what makes the
/// superuser-only settings visible in `pg_settings`, measured on 18: a clone
/// carrying the same attributes sees none of them, membership in the real
/// role sees all three — and the `pg_` prefix is reserved, so no target role
/// of its own can be mistaken for one (finding on #688). `pg_database_owner`
/// is the exception: it cannot have explicit members (measured: "role
/// pg_database_owner cannot have explicit members"), and what it carries is
/// ownership of `public`, which a clone reproduces by owning the schema.
fn is_predefined(role: &str) -> bool {
    role.starts_with("pg_") && role != "pg_database_owner"
}

impl RoleMap {
    /// `token` is the run's unique suffix (the scratch names' token); run-local
    /// roles are `pbps_role_<n>_<token>`, which the identifier rules refuse to
    /// confuse with a production name.
    pub fn generate(
        context: &AuthorizationContext,
        planned: &[PlannedGrant],
        run_login: &str,
        token: &str,
    ) -> Self {
        let mut logical = BTreeSet::new();
        logical.insert(context.principal.effective.clone());
        logical.extend(context.roles.keys().cloned());
        for (name, schema) in &context.schemas {
            // A system schema's owner and grantees are the engine's own and
            // nothing is replayed on it, so they need no run-local role.
            if is_system_schema(name) {
                continue;
            }
            logical.insert(schema.owner.clone());
            for (grantee, grants) in schema.acl.entries() {
                if grantee != "PUBLIC" {
                    logical.insert(grantee.clone().into());
                }
                // Each entry is replayed under its grantor, so the grantor
                // needs a run-local role too, whether or not the deployer
                // ever reaches it.
                for grant in grants {
                    logical.insert(grant.grantor.clone());
                }
            }
        }
        // A plan's grant may name a role that is neither in the deployer's
        // closure nor already a grantee, so it must be mapped too or
        // `apply_planned` has no run-local role for it (finding on #688).
        for grant in planned {
            if grant.role != "PUBLIC" {
                logical.insert(grant.role.clone().into());
            }
        }
        let to_run_local = logical
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let run_local = if is_predefined(name.raw()) {
                    name.clone()
                } else {
                    format!("pbps_role_{index}_{token}").into()
                };
                (name, run_local)
            })
            .collect();
        Self::new(to_run_local, run_login)
    }

    fn new(
        to_run_local: BTreeMap<pbps_model::RoleName, pbps_model::RoleName>,
        run_login: &str,
    ) -> Self {
        let mut to_logical = BTreeMap::new();
        for (logical, run_local) in &to_run_local {
            // The first logical role by name, as a scan of the map would find.
            to_logical
                .entry(run_local.clone())
                .or_insert_with(|| logical.clone());
        }
        Self {
            to_run_local,
            to_logical,
            run_login: run_login.into(),
        }
    }

    /// The map of a run that reproduces no role: a supplied scratch database
    /// whose login is confined to it compiles as that login, which stands
    /// for the deployer and for nothing else (#1672). Any other role a
    /// compiled object names is the scratch server's own.
    pub fn supplied(context: &AuthorizationContext, login: &str) -> Self {
        Self::new(
            BTreeMap::from([(context.principal.effective.clone(), login.into())]),
            login,
        )
    }

    /// The run-local name for a logical role, or `PUBLIC` unchanged. `None`
    /// for a role the map does not cover — a grant to which would silently
    /// not be reproduced, so callers refuse rather than skip it.
    fn run_local(&self, logical: &str) -> Option<String> {
        if logical == "PUBLIC" {
            return Some("PUBLIC".to_owned());
        }
        self.to_run_local
            .get(logical)
            .map(|name| name.raw().to_owned())
    }

    /// The logical role a run-local name stands for, for comparing a
    /// reconstructed context back against the target.
    pub(crate) fn logical_of(&self, run_local: &str) -> Option<String> {
        if run_local == "PUBLIC" {
            return Some("PUBLIC".to_owned());
        }
        self.to_logical
            .get(run_local)
            .map(|name| name.raw().to_owned())
    }

    /// Every run-local role name, so the run records them as recovery names
    /// before creating them and drops them on cleanup.
    pub fn run_local_names(&self) -> Vec<pbps_model::RoleName> {
        self.to_run_local
            .values()
            .filter(|name| !is_predefined(name.raw()))
            .cloned()
            .collect()
    }

    /// The run-local role the compilation session must `SET ROLE` to: the
    /// mapping of the target's deployer principal.
    pub fn deployer(&self, context: &AuthorizationContext) -> Option<pbps_model::RoleName> {
        self.run_local(context.principal.effective.raw())
            .map(Into::into)
    }
}

/// Gives a supplied scratch session the deployer's role and database
/// defaults as session settings, where the run-owned path stores them on its
/// own login and database (`reconstruct`), which a confined login cannot.
/// Precedence follows the engine's: a database default, then the login's,
/// then the login's in that database.
///
/// Three kinds are left alone, and the comparison that follows reports any
/// difference they leave as a mismatch rather than this hiding it. The path:
/// every pbps session pins an empty one (DEC-1564.1), the target's too. The
/// preload lists: a library loads only when a session starts, so a value set
/// now would read as loaded when nothing was. And a setting the login may not
/// set at all.
pub async fn apply_session_settings(
    conn: &mut impl QueryConnection,
    context: &AuthorizationContext,
) -> Result<(), DbError> {
    const LOADED_AT_START: &[&str] = &[
        "session_preload_libraries",
        "shared_preload_libraries",
        "local_preload_libraries",
        "dynamic_library_path",
    ];
    for scope in ["database", "role", "database-role"] {
        for (key, value) in &context.settings {
            let Some(name) = key.strip_prefix(scope).and_then(|k| k.strip_prefix(':')) else {
                continue;
            };
            if name == "search_path" || LOADED_AT_START.contains(&name) {
                continue;
            }
            // A setting this session took from its startup packet overrides
            // the stored default on the target's session as well, since both
            // connect through the same driver: the driver always sends
            // `client_encoding=UTF8`, so a stored `LATIN1` never takes
            // effect there (measured on 16 and 18). Replaying the stored
            // value would make scratch differ from the target (#1678
            // review).
            let source = conn
                .query(&format!(
                    "SELECT s.source FROM pg_catalog.pg_settings s \
                      WHERE pg_catalog.lower(s.name) = pg_catalog.lower({})",
                    literal(name)
                ))
                .await?;
            if source
                .first()
                .and_then(|row| row.try_get::<&str>("source").ok().flatten())
                == Some("client")
            {
                continue;
            }
            let statement = format!(
                "SELECT pg_catalog.set_config({}, {}, false)",
                literal(name),
                literal(value)
            );
            match conn.query(&statement).await {
                Ok(_) => {}
                // Not settable by this login: left for the comparison.
                Err(error) if error.server_error_code().as_deref() == Some("42501") => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

/// A planned authorization change the plan performs before its DDL, applied
/// to scratch so the deployer's effective privileges match what apply will
/// see (SPEC §7.6). Only schema grants and revokes; role creation in a plan
/// is refused by the emitter, so it cannot reach here. A GRANT's `privilege`
/// retains the comma-separated mask of its one emitted SQL statement, whereas
/// a REVOKE carries one privilege because the emitter splits those statements.
#[derive(Debug, Clone)]
pub struct PlannedGrant {
    pub role: String,
    pub schema: String,
    pub privilege: String,
    pub revoke: bool,
}

pub(super) fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Sends `statements` in order, [`ROLE_BATCH`] to a round trip. A batch runs
/// as one implicit transaction, so a statement that fails leaves nothing of
/// its own batch behind and the engine's error for it is the one returned,
/// exactly as when each went alone; the batches before it stay, which is why
/// the run records every role name before the first is created.
///
/// A batch that finds the shared lock table too full for a lock per role
/// (`53200`, a small `max_locks_per_transaction` or a busy cluster; DEC-2049.1)
/// is sent again in halves, and the rest of the statements keep the size that
/// fitted: a plan the one-statement transactions could run is not refused for
/// the batch size.
async fn batched(admin: &mut impl ExecuteConnection, statements: &[String]) -> Result<(), DbError> {
    let mut size = ROLE_BATCH;
    let mut rest = statements;
    while !rest.is_empty() {
        let (batch, later) = rest.split_at(size.min(rest.len()));
        match admin.execute(&batch.join(";\n")).await {
            Ok(()) => rest = later,
            Err(error) if size > 1 && error.server_error_code().as_deref() == Some("53200") => {
                size = size.div_ceil(2);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Creates the run-local roles, memberships, schemas and settings that
/// reproduce the target deployer's authorization on the scratch database,
/// through the admin connection. `database` is the scratch database, for the
/// database-scoped settings. Every statement names only run-local roles and
/// this run's own schemas; nothing pre-existing is altered.
pub async fn reconstruct(
    admin: &mut impl ExecuteConnection,
    map: &RoleMap,
    context: &AuthorizationContext,
    database: &str,
) -> Result<(), DbError> {
    let missing = |logical: &str| {
        DbError::BadRow(format!(
            "the authorization reconstruction has no run-local role for {logical}",
            logical = pbps_model::escape::Escaped(logical)
        ))
    };
    // Roles. A role in the closure carries its measured attributes; an owner
    // that is not in the closure is created unprivileged (it only needs to
    // own a schema). A superuser deployer's closure is every role in the
    // cluster, so these go out `ROLE_BATCH` to a round trip, not one each
    // (#2049).
    let mut creations = Vec::new();
    for (logical, run) in &map.to_run_local {
        if is_predefined(logical.raw()) {
            continue;
        }
        let attrs = context.roles.get(logical);
        let superuser = attrs.is_some_and(|a| a.superuser);
        let inherit = attrs.is_none_or(|a| a.inherit);
        let bypass = attrs.is_some_and(|a| a.bypass_rls);
        creations.push(format!(
            "CREATE ROLE {} NOLOGIN {} {} {}",
            quote_ident(run.raw()),
            if superuser {
                "SUPERUSER"
            } else {
                "NOSUPERUSER"
            },
            if inherit { "INHERIT" } else { "NOINHERIT" },
            if bypass { "BYPASSRLS" } else { "NOBYPASSRLS" },
        ));
    }
    batched(admin, &creations).await?;
    // The deployer's flattened closure: a direct grant per role it inherits
    // from or can switch to, with the measured options, reproduces the same
    // `has_*_privilege` and `pg_has_role` answers.
    let deployer = map
        .run_local(context.principal.effective.raw())
        .ok_or_else(|| missing(context.principal.effective.raw()))?;
    let mut memberships = Vec::new();
    for (logical, attrs) in &context.roles {
        if *logical == context.principal.effective {
            continue;
        }
        let role = map
            .run_local(logical.raw())
            .ok_or_else(|| missing(logical.raw()))?;
        memberships.push(format!(
            "GRANT {} TO {} WITH INHERIT {}, SET {}",
            quote_ident(&role),
            quote_ident(&deployer),
            attrs.inherits,
            attrs.can_set,
        ));
    }
    batched(admin, &memberships).await?;
    // The run login can become the deployer but never inherits it, so the
    // compilation runs as the mapped deployer only under an explicit SET ROLE.
    admin
        .query(&format!(
            "GRANT {} TO {} WITH INHERIT FALSE, SET TRUE",
            quote_ident(&deployer),
            quote_ident(map.run_login.raw()),
        ))
        .await?;
    // Schemas, with the same name the emitter's write path uses, owned by the
    // mapped owner, with the target's ACL replayed under the mapped grantors.
    for (name, schema) in &context.schemas {
        if is_system_schema(name) {
            // The engine's own schema is neither recreated nor given the
            // target's ACL (its owner is each installation's bootstrap
            // superuser); what is reproduced is the deployer's effective
            // answer on it, which `verify` compares. Scratch starts from the
            // engine's default — USAGE for PUBLIC, CREATE for the owner alone
            // — so a target that took USAGE away (a `REVOKE ... FROM PUBLIC`
            // on `information_schema`, measured to read false) has it taken
            // away here too, and one that granted CREATE has it granted to
            // the mapped deployer (finding on #688). A superuser deployer
            // reads true on both sides whatever the ACL says.
            if !context.principal.superuser {
                if !schema.privileges.get("USAGE").copied().unwrap_or(true) {
                    admin
                        .query(&format!(
                            "REVOKE USAGE ON SCHEMA {} FROM PUBLIC",
                            quote_ident(name)
                        ))
                        .await?;
                }
                if schema.privileges.get("CREATE").copied().unwrap_or(false) {
                    admin
                        .query(&format!(
                            "GRANT CREATE ON SCHEMA {} TO {}",
                            quote_ident(name),
                            quote_ident(&deployer)
                        ))
                        .await?;
                }
            }
            continue;
        }
        let owner = map
            .run_local(schema.owner.raw())
            .ok_or_else(|| missing(schema.owner.raw()))?;
        // A fresh database from template0 already has `public`, with the
        // template's explicit ACL (`{pg_database_owner=UC/...,=U/...}`,
        // measured on 18). A target whose `public` was dropped and recreated
        // has a NULL ACL instead, and keeping the template's schema would
        // leave those entries in place for a target with none to replay, so
        // the reproduction was refused (finding on #688). Every schema is
        // therefore dropped if present and created afresh under its mapped
        // owner: a new schema has a NULL ACL, which is the target's commonest
        // state exactly, and the one the replay below builds on. The scratch
        // database is this run's own, fresh from template0, so `public` holds
        // nothing to lose (findings on #610 and #688).
        admin
            .query(&format!("DROP SCHEMA IF EXISTS {}", quote_ident(name)))
            .await?;
        admin
            .query(&format!(
                "CREATE SCHEMA {} AUTHORIZATION {}",
                quote_ident(name),
                quote_ident(&owner),
            ))
            .await?;
        // Replaying an explicit ACL starts by clearing the owner's ordinary
        // defaults even when there are no entries to add. Default alone leaves
        // the fresh NULL ACL untouched. Ownership still carries grant options,
        // so an owner with no ordinary privileges can re-grant them (DEC-699.1).
        if matches!(schema.acl, SchemaAcl::Explicit(_)) {
            for holder in ["PUBLIC".to_owned(), quote_ident(&owner)] {
                admin
                    .query(&format!(
                        "REVOKE ALL ON SCHEMA {} FROM {holder}",
                        quote_ident(name)
                    ))
                    .await?;
            }
        }
        // Every entry is replayed under its own grantor, because a revoke is
        // grantor-specific: the deployer's planned revoke of a privilege it
        // granted on the target must find that privilege granted by its
        // mapped self here too, not by the administrator (finding on #688).
        // The owner needs nothing to grant; any other grantor must first hold
        // the grant option, so entries run in rounds until none is left, and
        // an entry whose grantor never becomes able to grant is a context
        // this reconstruction cannot reproduce — refused, not granted as
        // somebody else.
        let mut pending: Vec<(&String, &Grant)> = schema
            .acl
            .entries()
            .flat_map(|(grantee, grants)| grants.iter().map(move |grant| (grantee, grant)))
            .collect();
        let mut able: BTreeSet<(pbps_model::RoleName, String)> = BTreeSet::new();
        while !pending.is_empty() {
            let (ready, waiting): (Vec<_>, Vec<_>) = pending.into_iter().partition(|(_, grant)| {
                grant.grantor == schema.owner
                    || able.contains(&(grant.grantor.clone(), grant.privilege.clone()))
            });
            if ready.is_empty() {
                let stuck: Vec<String> = waiting
                    .iter()
                    .map(|(grantee, grant)| {
                        format!(
                            "{} to {grantee} by {}",
                            grant.privilege,
                            grant.grantor.shown()
                        )
                    })
                    .collect();
                return Err(DbError::BadRow(format!(
                    "the ACL of schema {name} names a grantor that never holds the grant option: {}",
                    stuck.join(", ")
                )));
            }
            for (grantee, grant) in ready {
                let grantor = map
                    .run_local(grant.grantor.raw())
                    .ok_or_else(|| missing(grant.grantor.raw()))?;
                let recipient = map.run_local(grantee).ok_or_else(|| missing(grantee))?;
                let recipient = if recipient == "PUBLIC" {
                    "PUBLIC".to_owned()
                } else {
                    quote_ident(&recipient)
                };
                admin
                    .query(&format!("SET ROLE {}", quote_ident(&grantor)))
                    .await?;
                let outcome = admin
                    .query(&format!(
                        "GRANT {} ON SCHEMA {} TO {}{}",
                        grant.privilege,
                        quote_ident(name),
                        recipient,
                        if grant.grantable {
                            " WITH GRANT OPTION"
                        } else {
                            ""
                        }
                    ))
                    .await;
                // `SET ROLE NONE`, not `RESET ROLE`: a reset returns to the
                // role the login's defaults name, not to the login (#1678
                // review).
                admin.query("SET ROLE NONE").await?;
                outcome?;
                if grant.grantable && grantee != "PUBLIC" {
                    able.insert((grantee.clone().into(), grant.privilege.clone()));
                }
            }
            pending = waiting;
        }
    }
    // Settings: role-, database- and database-role-scoped, on the run login
    // and this run's own database.
    for (key, value) in &context.settings {
        let (scope, name) = key
            .split_once(':')
            .ok_or_else(|| DbError::BadRow(format!("a setting key without a scope: {key}",)))?;
        // Role- and database-role defaults are the target login's, and go on
        // the run login: it is what opens the scratch session, and PostgreSQL
        // applies role defaults at login and not on SET ROLE, so this is how
        // they load on the target and the only way they load here; reading
        // the reproduction back finds them under `session_user`. On the
        // mapped deployer they would apply nowhere, since it never logs in
        // (finding on #688).
        // An empty stored text — `ALTER ROLE ... SET session_preload_libraries
        // FROM CURRENT` while the list was empty stores `name=` — has no
        // spelling on the right of `=`: no arguments is a syntax error, and
        // `''` stores `""`, one library with an empty name that fails to load
        // at login (measured on 18). `FROM CURRENT` copies the session's
        // value text verbatim, so the admin session is given the empty text
        // first and the default is copied from it (finding on #688).
        let mut statements = Vec::new();
        let assignment = if value.is_empty() {
            statements.push(format!(
                "SELECT pg_catalog.set_config({}, '', false)",
                literal(name)
            ));
            "FROM CURRENT".to_owned()
        } else {
            format!("= {}", setting_value(name, value)?)
        };
        match scope {
            "role" => statements.push(format!(
                "ALTER ROLE {} SET {} {assignment}",
                quote_ident(map.run_login.raw()),
                quote_ident(name),
            )),
            "database" => statements.push(format!(
                "ALTER DATABASE {} SET {} {assignment}",
                quote_ident(database),
                quote_ident(name),
            )),
            "database-role" => statements.push(format!(
                "ALTER ROLE {} IN DATABASE {} SET {} {assignment}",
                quote_ident(map.run_login.raw()),
                quote_ident(database),
                quote_ident(name),
            )),
            other => {
                return Err(DbError::BadRow(format!("unknown setting scope {other}")));
            }
        }
        for statement in statements {
            admin.query(&statement).await?;
        }
    }
    Ok(())
}

/// Applies the plan's preceding grants to scratch, mapped to run-local roles,
/// so the deployer's effective privileges are what apply will act under.
pub async fn apply_planned(
    admin: &mut impl QueryConnection,
    map: &RoleMap,
    deployer: &pbps_model::RoleName,
    grants: &[PlannedGrant],
) -> Result<(), DbError> {
    if grants.is_empty() {
        return Ok(());
    }
    // Run the plan's grants as the mapped deployer, not the reconstruction
    // administrator: a grant the deployer lacks ownership or grant option for
    // must fail here exactly as it would at apply (finding on #688).
    admin
        .query(&format!("SET ROLE {}", quote_ident(deployer.raw())))
        .await?;
    let outcome = apply_planned_grants(admin, map, grants).await;
    admin.query("SET ROLE NONE").await?;
    outcome
}

async fn apply_planned_grants(
    admin: &mut impl QueryConnection,
    map: &RoleMap,
    grants: &[PlannedGrant],
) -> Result<(), DbError> {
    for grant in grants {
        let role = map.run_local(&grant.role).ok_or_else(|| {
            DbError::BadRow(format!(
                "a planned grant to {} has no run-local role",
                grant.role
            ))
        })?;
        let recipient = if role == "PUBLIC" {
            "PUBLIC".to_owned()
        } else {
            quote_ident(&role)
        };
        let statement = if grant.revoke {
            format!(
                "REVOKE {} ON SCHEMA {} FROM {}",
                grant.privilege,
                quote_ident(&grant.schema),
                recipient
            )
        } else {
            format!(
                "GRANT {} ON SCHEMA {} TO {}",
                grant.privilege,
                quote_ident(&grant.schema),
                recipient
            )
        };
        admin.query(&statement).await?;
    }
    Ok(())
}

/// Applies the plan's preceding grants to a copy of the target context, so a
/// scratch reproduction that ran those grants is compared against what the
/// deployer's authorization is *meant* to be after them, not before (SPEC
/// §7.6). Each grant or revoke is recorded under the grantor the engine
/// would record — a revoke takes only what that grantor granted, and the
/// option with it — and the deployer's effective schema answers are then
/// recomputed from the updated ACL, ownership and membership, the same
/// inputs the engine uses for `has_schema_privilege`.
pub fn with_planned(
    mut context: AuthorizationContext,
    grants: &[PlannedGrant],
) -> AuthorizationContext {
    for grant in grants {
        let privileges = grant.privilege.split(", ").collect::<Vec<_>>();
        // Select once for the whole GRANT statement, before any ACL entry is
        // changed. A REVOKE has only one privilege in this ordered sequence.
        // The qualified scope rejects Ambiguous before calling this projector;
        // Missing still projects the actor so failed/partial scratch execution
        // differs from the claimed authorization rather than certifying it.
        let grantor = match grantor_choice(&context, &grant.schema, &privileges) {
            GrantorChoice::Known(role) => role,
            GrantorChoice::Missing | GrantorChoice::Ambiguous(_) => {
                context.principal.effective.clone()
            }
        };
        let Some(schema) = context.schemas.get_mut(&grant.schema) else {
            continue;
        };
        // Only Default materializes the owner's built-in entries. Empty
        // Explicit stays empty until this statement actually adds a grant.
        let acl = schema.acl.materialize(&schema.owner);
        for privilege in privileges {
            let entry = acl.entry(grant.role.clone()).or_default();
            let had_option = entry
                .iter()
                .any(|g| g.privilege == privilege && g.grantor == grantor && g.grantable);
            entry.retain(|g| !(g.privilege == privilege && g.grantor == grantor));
            if !grant.revoke {
                // A plain re-grant does not clear an existing grant option.
                entry.push(Grant {
                    privilege: privilege.into(),
                    grantable: had_option,
                    grantor: grantor.clone(),
                });
                entry.sort();
            }
            if entry.is_empty() {
                acl.remove(&grant.role);
            }
        }
    }
    recompute_schema_effective(&mut context);
    context
}

/// The grantor decision for one emitted schema statement. Effective owner or
/// superuser acts as owner; the current role's complete option mask wins over
/// an inherited owner. Without verified traversal order, multiple inherited
/// full-mask holders cannot be selected by spelling (DEC-483).
enum GrantorChoice {
    Known(pbps_model::RoleName),
    Missing,
    Ambiguous(Vec<pbps_model::RoleName>),
}

fn grantor_choice(
    context: &AuthorizationContext,
    schema: &str,
    privileges: &[&str],
) -> GrantorChoice {
    let Some(schema) = context.schemas.get(schema) else {
        return GrantorChoice::Missing;
    };
    let actor = &context.principal.effective;
    if context.principal.superuser || &schema.owner == actor {
        return GrantorChoice::Known(schema.owner.clone());
    }
    let holds_all = |role: &pbps_model::RoleName| {
        let SchemaAcl::Explicit(entries) = &schema.acl else {
            return false;
        };
        privileges.iter().all(|privilege| {
            entries.get(role.raw()).is_some_and(|grants| {
                grants
                    .iter()
                    .any(|grant| grant.privilege == *privilege && grant.grantable)
            })
        })
    };
    if holds_all(actor) {
        return GrantorChoice::Known(actor.clone());
    }
    let inherited = context
        .roles
        .iter()
        .filter(|(role, attrs)| attrs.inherits && role.raw() != actor.raw())
        .filter(|(role, _)| *role == &schema.owner || holds_all(role))
        .map(|(role, _)| role.clone())
        .collect::<Vec<_>>();
    match inherited.as_slice() {
        [] => GrantorChoice::Missing,
        [only] => GrantorChoice::Known(only.clone()),
        _ => GrantorChoice::Ambiguous(inherited),
    }
}

/// Report only statements whose inherited full-mask grantor is ambiguous.
/// Apply each preceding typed statement to the private context before asking
/// about the next, so a changed ACL cannot silently reuse an old decision.
pub fn ambiguous_grantors(context: &AuthorizationContext, grants: &[PlannedGrant]) -> Vec<String> {
    let mut projected = context.clone();
    for grant in grants {
        let privileges = grant.privilege.split(", ").collect::<Vec<_>>();
        if let GrantorChoice::Ambiguous(holders) =
            grantor_choice(&projected, &grant.schema, &privileges)
        {
            return vec![format!(
                "{} on schema {} is held with the grant option through {}",
                grant.privilege,
                grant.schema,
                holders
                    .iter()
                    .map(|name| name.shown().to_string())
                    .collect::<Vec<_>>()
                    .join(" and ")
            )];
        }
        projected = with_planned(projected, std::slice::from_ref(grant));
    }
    Vec::new()
}

/// Recomputes the deployer's effective USAGE/CREATE for each schema from the
/// ACL, ownership and the deployer's role closure, the way the engine answers
/// `has_schema_privilege`: a superuser has everything; on a Default ACL the
/// owner, or a deployer inheriting the owner, has everything implicitly; on
/// any Explicit ACL, including empty, the owner's own ordinary
/// privileges are the entries recorded for it and nothing more — measured on
/// 18, `{owner=U/owner}` answers CREATE false for the owner itself. An
/// ownership shortcut that granted both regardless expected CREATE where the
/// owner had revoked it from itself, and a reproduction that faithfully kept
/// the revoke was refused (finding on #688). Otherwise a privilege is held
/// through PUBLIC, the deployer itself, or a role it inherits.
fn recompute_schema_effective(context: &mut AuthorizationContext) {
    let deployer = context.principal.effective.clone();
    let superuser = context.principal.superuser;
    let inherited: BTreeSet<pbps_model::RoleName> = context
        .roles
        .iter()
        .filter(|(_, attrs)| attrs.inherits)
        .map(|(role, _)| role.clone())
        .collect();
    let holders = |grantee: &str| -> bool {
        grantee == "PUBLIC" || grantee == deployer.raw() || inherited.contains(grantee)
    };
    for schema in context.schemas.values_mut() {
        let owns_default = matches!(schema.acl, SchemaAcl::Default)
            && (schema.owner == deployer || inherited.contains(schema.owner.raw()));
        for privilege in ["USAGE", "CREATE"] {
            let granted = schema.acl.entries().any(|(grantee, grants)| {
                holders(grantee) && grants.iter().any(|g| g.privilege == privilege)
            });
            schema
                .privileges
                .insert(privilege.to_owned(), superuser || owns_default || granted);
        }
    }
}

/// Reads the reconstructed context as the mapped deployer and names every
/// key that does not reproduce the target — owner, effective privilege, ACL
/// grantee or setting — after mapping run-local role names back to logical
/// ones. An empty result is a faithful reproduction; the run compiles only
/// when it is empty (ADR-0016 case 16).
pub async fn verify(
    deployer: &mut impl QueryConnection,
    map: &RoleMap,
    target: &AuthorizationContext,
    schemas: &[String],
) -> Result<Vec<String>, DbError> {
    let reproduced = read(deployer, schemas).await?;
    let mut differences = Vec::new();
    // The compilation must run as the mapped deployer, and its superuser
    // standing must match the target's.
    if map
        .logical_of(reproduced.principal.effective.raw())
        .as_deref()
        != Some(target.principal.effective.raw())
    {
        differences.push("principal".into());
    }
    if reproduced.principal.superuser != target.principal.superuser {
        differences.push("principal:superuser".into());
    }
    for (name, want) in &target.schemas {
        let Some(got) = reproduced.schemas.get(name) else {
            differences.push(format!("schema:{name}:absent"));
            continue;
        };
        if got.privileges != want.privileges {
            differences.push(format!("schema:{name}:privileges"));
        }
        // A system schema is the engine's own on both sides: its owner is
        // each installation's bootstrap superuser and its ACL is not
        // replayed, so only the deployer's effective privileges above are
        // the reproduction's to match.
        if is_system_schema(name) {
            continue;
        }
        if map.logical_of(got.owner.raw()).as_deref() != Some(want.owner.raw()) {
            differences.push(format!("schema:{name}:owner"));
        }
        let got_acl = match &got.acl {
            SchemaAcl::Default => SchemaAcl::Default,
            SchemaAcl::Explicit(entries) => SchemaAcl::Explicit(
                entries
                    .iter()
                    .map(|(grantee, grants)| {
                        let mut grants: Vec<Grant> = grants
                            .iter()
                            .map(|g| Grant {
                                privilege: g.privilege.clone(),
                                grantable: g.grantable,
                                grantor: map
                                    .logical_of(g.grantor.raw())
                                    .map(pbps_model::RoleName::from)
                                    .unwrap_or_else(|| g.grantor.clone()),
                            })
                            .collect();
                        grants.sort();
                        (
                            map.logical_of(grantee).unwrap_or_else(|| grantee.clone()),
                            grants,
                        )
                    })
                    .collect(),
            ),
        };
        if got_acl != want.acl {
            differences.push(format!("schema:{name}:acl"));
        }
    }
    // Role attributes, mapped back to logical names: a reproduction must give
    // the deployer the same closure with the same superuser/inherit/switch
    // standing, or a privilege answer could match today and diverge later.
    let got_roles: BTreeMap<pbps_model::RoleName, &RoleAttributes> = reproduced
        .roles
        .iter()
        .filter_map(|(name, attrs)| {
            map.logical_of(name.raw())
                .map(|logical| (logical.into(), attrs))
        })
        .collect();
    for (name, want) in &target.roles {
        match got_roles.get(name) {
            Some(got) if *got == want => {}
            Some(_) => differences.push(format!("role:{name}", name = name.shown(),)),
            None => differences.push(format!("role:{name}:absent", name = name.shown(),)),
        }
    }
    // And in the other direction: a role the reproduction still has and the
    // target no longer does — a membership revoked between checks — is a
    // broader authorization than the target's, not a match (finding on #688).
    for name in got_roles.keys() {
        if !target.roles.contains_key(name) {
            differences.push(format!("role:{name}:extra", name = name.shown(),));
        }
    }
    // Role- and database-scoped settings must reproduce exactly; their keys
    // name a scope and GUC, not a role, so they compare directly.
    if reproduced.settings != target.settings {
        differences.push("settings".into());
    }
    Ok(differences)
}

/// A SQL string literal no session setting can reinterpret: the schema,
/// object and privilege names reach `has_*_privilege` as text arguments, and
/// the scratch stream has no parameter binding, so quoting is what keeps a
/// name from ending the literal. An `E'…'` with every backslash and quote
/// doubled, as `emit::value_literal` renders a value: the supplied layout
/// replays the deployer's stored settings before any framing pins
/// `standard_conforming_strings`, and the login's own defaults may turn it
/// off, under which a plain literal's backslash escapes the quote that was
/// meant to close it (#1678 review).
fn literal(value: &str) -> String {
    format!("E'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
}

/// [`literal`], for the other resolver modules that build statements
/// before any framing pins the string mode.
pub(crate) fn setting_literal(value: &str) -> String {
    literal(value)
}

fn boolean(rows: &[Row], field: &str) -> Result<bool, DbError> {
    match rows {
        [row] => flag(row, field),
        _ => Err(DbError::BadRow(format!(
            "an authorization check for {field} did not return one row"
        ))),
    }
}

fn flag(row: &Row, field: &str) -> Result<bool, DbError> {
    match required(row, field, field)?.as_str() {
        "t" | "true" | "on" => Ok(true),
        "f" | "false" | "off" => Ok(false),
        other => Err(DbError::BadRow(format!(
            "authorization flag {field} was neither true nor false: {other}"
        ))),
    }
}

fn required(row: &Row, field: &str, what: &str) -> Result<String, DbError> {
    row.try_get::<&str>(field)?
        .map(str::to_owned)
        .ok_or_else(|| DbError::BadRow(format!("the authorization context did not report {what}")))
}

#[cfg(test)]
mod tests {

    #[test]
    fn role_mapping_and_context_keys_preserve_raw_named_role_identity() {
        let name = pbps_model::RoleName::from("role\nline\\\u{202e}名前");
        let lookalike = pbps_model::RoleName::from(name.shown().to_string());
        let mut context = context();
        let attrs = context.roles.values().next().unwrap().clone();
        context.roles.insert(name.clone(), attrs.clone());
        context.roles.insert(lookalike.clone(), attrs);
        context.schemas.get_mut("app").unwrap().owner = name.clone();
        let json: serde_json::Value = serde_json::from_slice(&context.canonical()).unwrap();
        assert!(json["roles"].get(name.raw()).is_some());
        assert!(json["roles"].get(lookalike.raw()).is_some());
        assert_eq!(json["schemas"]["app"]["owner"], name.raw());
        let map = RoleMap::generate(&context, &[], "login", "hostile");
        let run = map.run_local(name.raw()).unwrap();
        assert_ne!(Some(&run), map.run_local(lookalike.raw()).as_ref());
        assert_eq!(map.logical_of(&run).as_deref(), Some(name.raw()));
        assert_eq!(map.run_local("PUBLIC").as_deref(), Some("PUBLIC"));
        assert!(map.run_local("absent").is_none());
    }

    use super::*;

    fn acl(schema: &SchemaAuthorization) -> &BTreeMap<String, Vec<Grant>> {
        match &schema.acl {
            SchemaAcl::Explicit(entries) => entries,
            SchemaAcl::Default => panic!("expected explicit grants"),
        }
    }

    fn acl_mut(schema: &mut SchemaAuthorization) -> &mut BTreeMap<String, Vec<Grant>> {
        match &mut schema.acl {
            SchemaAcl::Explicit(entries) => entries,
            SchemaAcl::Default => panic!("expected explicit grants"),
        }
    }

    #[test]
    fn every_compared_setting_is_part_of_the_context() {
        for name in super::super::compatibility::SETTINGS
            .iter()
            .chain(super::super::compatibility::OPTIONAL_SETTINGS)
            .chain(&["search_path"])
        {
            assert!(is_context_setting(name), "{name}");
        }
        assert!(!is_context_setting("work_mem"));
        for name in [
            "shared_preload_libraries",
            "session_preload_libraries",
            "local_preload_libraries",
            "dynamic_library_path",
        ] {
            assert!(!is_context_setting(name), "{name}");
        }
        assert!(
            !is_context_setting("datestyle"),
            "the stored spelling is the canonical one"
        );
    }

    #[test]
    fn a_list_setting_is_replayed_element_by_element() {
        // Measured on 18: the stored text of
        // `ALTER ROLE r SET search_path = "$user", public, "odd name"`,
        // and the literal-per-element form that stores the same text again.
        assert_eq!(
            setting_value("search_path", r#""$user", public, "odd name""#).unwrap(),
            "E'$user', E'public', E'odd name'"
        );
        assert_eq!(
            setting_value("session_preload_libraries", r#""foo,bar", auto_explain"#).unwrap(),
            "E'foo,bar', E'auto_explain'"
        );
        // A scalar, and a list the engine does not quote, keep the whole
        // text as one literal; a quote in it cannot end the literal.
        assert_eq!(
            setting_value("DateStyle", "ISO, MDY").unwrap(),
            "E'ISO, MDY'"
        );
        assert_eq!(
            setting_value("default_text_search_config", "it's").unwrap(),
            "E'it''s'"
        );
        // Nor can a backslash, whatever `standard_conforming_strings` is
        // (#1678 review); measured on 16 and 18, the E-form stores the same
        // text.
        assert_eq!(
            setting_value("default_text_search_config", r"x\'y").unwrap(),
            r"E'x\\''y'"
        );
        // A stored list the engine could not read is refused, not replayed.
        assert!(setting_value("search_path", r#""open"#).is_err());
    }

    fn grant(privilege: &str, grantable: bool, grantor: &str) -> Grant {
        Grant {
            privilege: privilege.into(),
            grantable,
            grantor: grantor.into(),
        }
    }

    #[tokio::test]
    #[ignore = "needs both live PostgreSQL versions; PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
    async fn a_replayed_setting_is_one_literal_whatever_the_string_mode() {
        // The supplied layout replays stored settings before any framing
        // pins `standard_conforming_strings`, and the login's own default
        // may turn it off. A configuration name with a backslash before a
        // quote then ended a plain literal, and the rest ran as SQL (#1678
        // review).
        for variable in ["PBPS_TEST_PG_OLD_DB", "PBPS_TEST_PG_DB"] {
            let base = std::env::var(variable).expect("live PostgreSQL fixture setting");
            let mut conn = pbps_db::Conn::connect(pbps_db::Driver::Postgres, &base)
                .await
                .unwrap();
            let schema = format!(
                "pbps_lit1678_{}",
                crate::catalog::probe_token().replace('-', "_")
            );
            let value = format!(r#"{schema}."x\', false) FROM pbps_no_such_relation --""#);
            conn.query(&format!("CREATE SCHEMA {schema}"))
                .await
                .unwrap();
            conn.query(&format!(
                "CREATE TEXT SEARCH CONFIGURATION {value} (COPY = pg_catalog.simple)"
            ))
            .await
            .unwrap();
            conn.query("SET standard_conforming_strings = off")
                .await
                .unwrap();
            let mut replayed = context();
            replayed.settings = [(
                "database:default_text_search_config".to_owned(),
                value.clone(),
            )]
            .into_iter()
            .collect();
            let result = apply_session_settings(&mut conn, &replayed).await;
            let effective = conn
                .query("SELECT pg_catalog.current_setting('default_text_search_config') AS v")
                .await
                .unwrap();
            for reset in ["standard_conforming_strings", "default_text_search_config"] {
                conn.query(&format!("RESET {reset}")).await.unwrap();
            }
            conn.query(&format!("DROP SCHEMA {schema} CASCADE"))
                .await
                .unwrap();
            assert!(result.is_ok(), "{variable}: {result:?}");
            assert_eq!(
                effective[0].try_get::<&str>("v").unwrap(),
                Some(value.as_str()),
                "{variable}"
            );
        }
    }

    fn context() -> AuthorizationContext {
        AuthorizationContext {
            principal: DeploymentPrincipal {
                login: "dep".into(),
                effective: "dep".into(),
                superuser: false,
            },
            schemas: [(
                "app".to_owned(),
                SchemaAuthorization {
                    owner: "app_owner".into(),
                    privileges: [("USAGE".to_owned(), true), ("CREATE".to_owned(), false)]
                        .into_iter()
                        .collect(),
                    acl: SchemaAcl::Explicit(
                        [(
                            "app_reader".to_owned(),
                            vec![grant("USAGE", false, "app_owner")],
                        )]
                        .into_iter()
                        .collect(),
                    ),
                },
            )]
            .into_iter()
            .collect(),
            roles: [(
                "app_reader".into(),
                RoleAttributes {
                    superuser: false,
                    inherit: true,
                    bypass_rls: false,
                    can_set: true,
                    inherits: true,
                },
            )]
            .into_iter()
            .collect(),
            settings: [(
                "database-role:search_path".to_owned(),
                "app, public".to_owned(),
            )]
            .into_iter()
            .collect(),
        }
    }

    #[test]
    fn a_predefined_role_is_granted_not_cloned() {
        let mut ctx = context();
        for role in ["pg_read_all_settings", "pg_database_owner"] {
            ctx.roles.insert(
                role.to_owned().into(),
                RoleAttributes {
                    superuser: false,
                    inherit: true,
                    bypass_rls: false,
                    can_set: true,
                    inherits: true,
                },
            );
        }
        let map = RoleMap::generate(&ctx, &[], "pbps_run_x", "tok");
        // The capability role keeps its identity both ways; the database
        // owner pseudo-role, which cannot have members, is cloned like any
        // other; and cleanup never names a predefined role.
        assert_eq!(
            map.run_local("pg_read_all_settings").as_deref(),
            Some("pg_read_all_settings")
        );
        assert_eq!(
            map.logical_of("pg_read_all_settings").as_deref(),
            Some("pg_read_all_settings")
        );
        assert!(
            map.run_local("pg_database_owner")
                .is_some_and(|run| run.starts_with("pbps_role_"))
        );
        assert!(
            map.run_local("dep")
                .is_some_and(|run| run.starts_with("pbps_role_"))
        );
        assert!(
            map.run_local_names()
                .iter()
                .all(|name| name.raw().starts_with("pbps_role_")),
            "{:?}",
            map.run_local_names()
        );
    }

    /// The comparison after a reproduction asks for the logical role of every
    /// run-local one, and a superuser's closure is every role in the cluster.
    /// A scan of the map for each is quadratic: twenty thousand roles took
    /// seconds in this profile, where a lookup takes a few milliseconds (#2049).
    #[test]
    fn the_logical_role_of_a_run_local_one_is_a_lookup_not_a_scan() {
        let mut ctx = context();
        let attributes = ctx.roles["app_reader"].clone();
        for i in 0..20_000 {
            ctx.roles
                .insert(format!("crowd_{i:05}").into(), attributes.clone());
        }
        ctx.roles.insert("pg_monitor".into(), attributes);
        let map = RoleMap::generate(&ctx, &[], "pbps_run_x", "tok");
        let started = std::time::Instant::now();
        for (logical, run_local) in &map.to_run_local {
            assert_eq!(
                map.logical_of((run_local).raw()).as_deref(),
                Some(logical.raw())
            );
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "twenty thousand lookups took {:?}",
            started.elapsed()
        );
        // Negative: a name the map does not hold is not a role it stands for,
        // and `PUBLIC` and a predefined role stand for themselves.
        assert_eq!(map.logical_of("pbps_role_nope_tok"), None);
        assert_eq!(
            map.logical_of("crowd_00001"),
            None,
            "the logical name is not a run-local one"
        );
        assert_eq!(map.logical_of("PUBLIC").as_deref(), Some("PUBLIC"));
        assert_eq!(map.logical_of("pg_monitor").as_deref(), Some("pg_monitor"));
        // A supplied login stands for the deployer and nothing else.
        let supplied = RoleMap::supplied(&ctx, "login_x");
        assert_eq!(supplied.logical_of("login_x").as_deref(), Some("dep"));
        assert_eq!(supplied.logical_of("dep"), None);
    }

    /// Measured on 18: with two inherited roles both holding the option, the
    /// engine records the one created first (`zz_first`, the lower oid), not
    /// the first by name (`aa_second`); the reproduction cannot know which,
    /// so the context is refused, while one holder or the owner is not.
    #[test]
    fn a_grant_with_several_inherited_option_holders_is_refused_not_guessed() {
        let mut two = context();
        for role in ["aa_second", "zz_first"] {
            two.roles.insert(
                role.to_owned().into(),
                RoleAttributes {
                    superuser: false,
                    inherit: true,
                    bypass_rls: false,
                    can_set: true,
                    inherits: true,
                },
            );
            acl_mut(two.schemas.get_mut("app").unwrap())
                .insert(role.to_owned(), vec![grant("USAGE", true, "app_owner")]);
        }
        let planned = [PlannedGrant {
            role: "app_reader".into(),
            schema: "app".into(),
            privilege: "USAGE".into(),
            revoke: false,
        }];
        let refused = ambiguous_grantors(&two, &planned);
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].contains("aa_second and zz_first"), "{refused:?}");
        // One holder is not ambiguous; nor is a deployer that holds the
        // option itself, owns the schema, or is a superuser; and a revoke of
        // a privilege nobody holds the option for is not a grantor question.
        let mut one = two.clone();
        acl_mut(one.schemas.get_mut("app").unwrap()).remove("aa_second");
        assert!(ambiguous_grantors(&one, &planned).is_empty());
        let mut direct = two.clone();
        acl_mut(direct.schemas.get_mut("app").unwrap())
            .insert("dep".into(), vec![grant("USAGE", true, "app_owner")]);
        assert!(ambiguous_grantors(&direct, &planned).is_empty());
        let mut owns = two.clone();
        owns.schemas.get_mut("app").unwrap().owner = "dep".into();
        assert!(ambiguous_grantors(&owns, &planned).is_empty());
        let mut superuser = two.clone();
        superuser.principal.superuser = true;
        assert!(ambiguous_grantors(&superuser, &planned).is_empty());
        let create = [PlannedGrant {
            role: "app_reader".into(),
            schema: "app".into(),
            privilege: "CREATE".into(),
            revoke: true,
        }];
        assert!(ambiguous_grantors(&two, &create).is_empty());
    }

    /// The engine's owner rule, as `has_schema_privilege` answers it
    /// (measured on 18): everything on a NULL ACL, only the recorded entries
    /// once the ACL has any, and everything for a superuser regardless.
    #[test]
    fn an_owner_keeps_only_what_its_acl_records_once_the_acl_has_entries() {
        let mut owned = context();
        let schema = owned.schemas.get_mut("app").unwrap();
        schema.owner = "dep".into();
        // `REVOKE CREATE ON SCHEMA app FROM dep` by the owner itself leaves
        // `{dep=U/dep}`, and the engine reads CREATE false for the owner.
        schema.acl = SchemaAcl::Explicit(
            [("dep".to_owned(), vec![grant("USAGE", false, "dep")])]
                .into_iter()
                .collect(),
        );
        schema.privileges = [("USAGE".to_owned(), true), ("CREATE".to_owned(), false)]
            .into_iter()
            .collect();
        // No planned grants, and a planned grant to somebody else: neither
        // restores what the owner revoked from itself.
        let unchanged = with_planned(owned.clone(), &[]);
        assert!(unchanged.schemas["app"].privileges["USAGE"]);
        assert!(!unchanged.schemas["app"].privileges["CREATE"]);
        let granted = with_planned(
            owned.clone(),
            &[PlannedGrant {
                role: "app_reader".into(),
                schema: "app".into(),
                privilege: "USAGE".into(),
                revoke: false,
            }],
        );
        assert!(!granted.schemas["app"].privileges["CREATE"]);
        assert_eq!(
            acl(&granted.schemas["app"])["app_reader"],
            vec![grant("USAGE", false, "dep")]
        );
        // A NULL ACL is the owner's implicit everything, and a superuser has
        // it whatever the ACL says.
        let mut fresh = owned.clone();
        fresh.schemas.get_mut("app").unwrap().acl = SchemaAcl::Default;
        assert!(with_planned(fresh, &[]).schemas["app"].privileges["CREATE"]);
        owned.principal.superuser = true;
        assert!(with_planned(owned, &[]).schemas["app"].privileges["CREATE"]);
    }

    /// Planned grants and revokes are recorded under the grantor the engine
    /// would record, so the expected context matches a reproduction that
    /// replayed each entry under its grantor: a deployer's revoke takes only
    /// what the deployer granted; an owner's takes the owner's; a grant the
    /// deployer holds no option for is recorded as its own, so the
    /// reproduction differs and the plan is refused; and a holder's
    /// grant-option entry is still the privilege it names.
    #[test]
    fn planned_grants_and_revokes_follow_the_engines_grantor_rules() {
        let planned = |privilege: &str, role: &str, revoke: bool| PlannedGrant {
            role: role.into(),
            schema: "app".into(),
            privilege: privilege.into(),
            revoke,
        };
        // The deployer holds USAGE with the option from the owner, and both
        // it and the owner granted USAGE to the reader.
        let mut base = context();
        base.roles.clear();
        base.schemas.get_mut("app").unwrap().acl = SchemaAcl::Explicit(
            [
                ("dep".to_owned(), vec![grant("USAGE", true, "app_owner")]),
                (
                    "app_reader".to_owned(),
                    vec![
                        grant("USAGE", false, "app_owner"),
                        grant("USAGE", false, "dep"),
                    ],
                ),
            ]
            .into_iter()
            .collect(),
        );
        let same = with_planned(base.clone(), &[]);
        assert!(
            same.schemas["app"].privileges["USAGE"],
            "a grant-option entry lost its privilege"
        );
        // The deployer's revoke removes its own grant and leaves the owner's.
        let revoked = with_planned(base.clone(), &[planned("USAGE", "app_reader", true)]);
        assert_eq!(
            acl(&revoked.schemas["app"])["app_reader"],
            vec![grant("USAGE", false, "app_owner")]
        );
        // The deployer re-granting to itself adds an item under its own
        // grantorship beside the owner's, as the engine keys ACL items by
        // grantor (measured on 18); the owner's option entry stays.
        let regranted = with_planned(base.clone(), &[planned("USAGE", "dep", false)]);
        assert_eq!(
            acl(&regranted.schemas["app"])["dep"],
            vec![
                grant("USAGE", false, "dep"),
                grant("USAGE", true, "app_owner")
            ]
        );
        // CREATE, which the deployer holds no option for, is recorded as the
        // deployer's own grant: the reproduction will not have it.
        let unauthorized = with_planned(base.clone(), &[planned("CREATE", "app_reader", false)]);
        assert!(
            acl(&unauthorized.schemas["app"])["app_reader"]
                .contains(&grant("CREATE", false, "dep"))
        );
        // As the owner, the deployer's revoke takes the owner's grant instead.
        let mut as_owner = base;
        as_owner.principal.effective = "app_owner".into();
        let owner_revoked = with_planned(as_owner, &[planned("USAGE", "app_reader", true)]);
        assert_eq!(
            acl(&owner_revoked.schemas["app"])["app_reader"],
            vec![grant("USAGE", false, "dep")]
        );
    }

    /// The first planned grant on a schema with no explicit grants gains
    /// the owner's default entries beside the granted one, as the engine
    /// materializes them (measured on 18); a revoke on one gains them and
    /// changes nothing else; a schema that already has entries gains none.
    #[test]
    fn a_first_planned_grant_on_a_default_acl_materializes_the_owners_entries() {
        let planned = |role: &str, revoke: bool| PlannedGrant {
            role: role.into(),
            schema: "app".into(),
            privilege: "USAGE".into(),
            revoke,
        };
        let mut base = context();
        base.principal.effective = "app_owner".into();
        base.roles.clear();
        base.schemas.get_mut("app").unwrap().acl = SchemaAcl::Default;
        let defaults = vec![
            grant("CREATE", false, "app_owner"),
            grant("USAGE", false, "app_owner"),
        ];
        let granted = with_planned(base.clone(), &[planned("app_reader", false)]);
        assert_eq!(acl(&granted.schemas["app"])["app_owner"], defaults);
        assert_eq!(
            acl(&granted.schemas["app"])["app_reader"],
            vec![grant("USAGE", false, "app_owner")]
        );
        let revoked = with_planned(base.clone(), &[planned("app_reader", true)]);
        assert_eq!(acl(&revoked.schemas["app"]).len(), 1);
        assert_eq!(acl(&revoked.schemas["app"])["app_owner"], defaults);
        // Already explicit: the owner's entry is whatever the target has,
        // here none, and a grant adds only itself.
        let mut explicit = base;
        explicit.schemas.get_mut("app").unwrap().acl = SchemaAcl::Explicit(BTreeMap::new());
        acl_mut(explicit.schemas.get_mut("app").unwrap())
            .insert("other".into(), vec![grant("USAGE", false, "app_owner")]);
        let added = with_planned(explicit, &[planned("app_reader", false)]);
        assert!(!acl(&added.schemas["app"]).contains_key("app_owner"));
        assert_eq!(acl(&added.schemas["app"]).len(), 2);
    }

    #[test]
    fn an_explicit_empty_acl_never_regains_owner_defaults() {
        let mut base = context();
        base.roles.clear();
        let schema = base.schemas.get_mut("app").unwrap();
        schema.owner = "dep".into();
        schema.acl = SchemaAcl::Explicit(BTreeMap::new());
        schema.privileges = BTreeMap::from([("USAGE".into(), false), ("CREATE".into(), false)]);
        assert_eq!(with_planned(base.clone(), &[]), base);
        let statement = |role: &str, revoke| PlannedGrant {
            role: role.into(),
            schema: "app".into(),
            privilege: "USAGE".into(),
            revoke,
        };
        let noop = with_planned(base.clone(), &[statement("PUBLIC", true)]);
        assert_eq!(
            noop, base,
            "a no-op revoke cannot materialize revoked owner rights"
        );
        let usage = statement("dep", false);
        let granted = with_planned(base.clone(), std::slice::from_ref(&usage));
        assert!(granted.schemas["app"].privileges["USAGE"]);
        assert!(!granted.schemas["app"].privileges["CREATE"]);
        assert_eq!(
            acl(&granted.schemas["app"]),
            &BTreeMap::from([("dep".into(), vec![grant("USAGE", false, "dep")])])
        );
        let revoke = statement("dep", true);
        let empty = with_planned(granted, std::slice::from_ref(&revoke));
        assert_eq!(empty, base, "removing the final grant stays explicit empty");
        assert_eq!(with_planned(empty.clone(), &[]), base);
        assert_eq!(with_planned(base.clone(), &[usage, revoke]), empty);
        // Ownership retains the implicit grant option, not ordinary CREATE.
        assert!(
            matches!(grantor_choice(&base, "app", &["USAGE"]), GrantorChoice::Known(role) if role.raw() == "dep")
        );
        let mut superuser = base;
        superuser.principal.superuser = true;
        assert!(with_planned(superuser, &[]).schemas["app"].privileges["CREATE"]);
    }

    #[test]
    fn canonical_acl_mode_differs_even_when_every_effective_answer_matches() {
        let mut default = context();
        default.roles.clear();
        let schema = default.schemas.get_mut("app").unwrap();
        schema.acl = SchemaAcl::Default;
        schema.privileges = BTreeMap::from([("USAGE".into(), false), ("CREATE".into(), false)]);
        let mut empty = default.clone();
        empty.schemas.get_mut("app").unwrap().acl = SchemaAcl::Explicit(BTreeMap::new());
        assert_ne!(default.canonical(), empty.canonical());
        assert_eq!(with_planned(default.clone(), &[]), default);
        assert_eq!(with_planned(empty.clone(), &[]), empty);
        // An explicit full owner ACL also has the default effective answers,
        // but a different stored mode that must survive canonicalization.
        default.principal.effective = "app_owner".into();
        let default = with_planned(default, &[]);
        let full = with_planned(
            default.clone(),
            &[PlannedGrant {
                role: "PUBLIC".into(),
                schema: "app".into(),
                privilege: "USAGE".into(),
                revoke: true,
            }],
        );
        assert_eq!(
            default.schemas["app"].privileges,
            full.schemas["app"].privileges
        );
        assert_ne!(default.canonical(), full.canonical());
        assert_eq!(with_planned(full.clone(), &[]), full);
        assert_eq!(default.canonical(), default.clone().canonical());
    }

    #[test]
    fn the_canonical_form_changes_when_any_field_changes() {
        let base = context().canonical();
        // A privilege answer flipping.
        let mut lost_usage = context();
        lost_usage
            .schemas
            .get_mut("app")
            .unwrap()
            .privileges
            .insert("USAGE".into(), false);
        assert_ne!(lost_usage.canonical(), base);
        // The deployer becoming a superuser.
        let mut superuser = context();
        superuser.principal.superuser = true;
        assert_ne!(superuser.canonical(), base);
        // An owner changing.
        let mut owner = context();
        owner.schemas.get_mut("app").unwrap().owner = "someone_else".into();
        assert_ne!(owner.canonical(), base);
        // A role losing its switch option.
        let mut no_set = context();
        no_set.roles.get_mut("app_reader").unwrap().can_set = false;
        assert_ne!(no_set.canonical(), base);
        // A settings pin changing.
        let mut setting = context();
        setting
            .settings
            .insert("database-role:search_path".into(), "public".into());
        assert_ne!(setting.canonical(), base);
        // The same context twice is the same bytes: ordering is stable.
        assert_eq!(context().canonical(), base);
    }
}
