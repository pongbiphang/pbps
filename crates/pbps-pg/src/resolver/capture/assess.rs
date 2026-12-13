//! Observed target bindings against desired bindings compiled on scratch
//! (ADR-0016 decision 2; issue #613).
//!
//! Both sides are captures by the same versioned rule, so a binding is a
//! logical identity on each and database-local numbers never meet. A surface
//! whose bindings agree is proven unaffected; one whose bindings differ is a
//! proven rebuild. Neither verdict holds unless the scratch namespace was a
//! faithful stand-in for the target's wherever those declarations can look:
//! every candidate sharing a name a surface bound, on its resolution path and
//! in the schema it bound into. Scratch holds only the engine's own objects
//! and the desired managed ones, so a target candidate that is neither a
//! built-in scratch also has nor one of the project's managed objects was not
//! reconstructed, and the surfaces that could have bound it are unresolved.
//! Reconstructing such retained external objects is gated on private-source
//! handling (#617); until then the analysis is managed-only by construction.
//!
//! Names come from what scratch bound. A declaration the plan leaves
//! unchanged has the same text on both sides, so it resolves the same names;
//! only what those names select can differ, and that difference is exactly
//! what the bindings carry. A declaration the plan changes is rebuilt anyway.

use super::{CandidateClass, CandidateSet, CaptureScope, CapturedInputs};
use pbps_db::resolver::capture::{Assessment, ObjectIdentity, Verdict};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The target's managed objects, by the names pbps's own model gives them.
/// Routines overload, so they are held by declared identity: a routine's
/// catalog identity is known once scratch has compiled its declaration
/// (DEC-613.2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Managed {
    /// Tables and views: relations with a row type and an array type.
    relations: BTreeSet<(String, String)>,
    /// Named indexes and keys: relations with no type.
    indexes: BTreeSet<(String, pbps_model::ObjectLocalName)>,
    /// Declared routines by name, each with its kind, which a dropped one's
    /// lookup must match (#1126).
    routines: BTreeMap<(String, String), BTreeMap<pbps_model::ModuleId, pbps_model::ModuleKind>>,
    /// Declared enums and domains: types the project creates, which a view
    /// or routine reaches through a column or by name.
    types: BTreeSet<(String, String)>,
    /// Declared text search configurations and dictionaries, each in a namespace of
    /// its own (DEC-2728.2).
    search: BTreeSet<(pbps_model::SearchKind, String, String)>,
}

impl Managed {
    /// `schema` is the managed side of the target: its tables, their named
    /// indexes and keys, and its modules.
    pub fn from_schema(schema: &pbps_model::Schema) -> Self {
        // No `..`: a new kind must say here whether it is a managed identity (#2878).
        let pbps_model::Schema {
            tables,
            types,
            search,
            modules,
            // Not asked here today.
            sequences: _,
            // A package is a database-global name, which no capture of a schema classifies.
            extensions: _,
            // A role is a principal, not an object this capture classifies.
            roles: _,
            // A type's comment is no object of its own.
            type_descriptions: _,
        } = schema;
        let mut managed = Self::default();
        for (name, table) in tables {
            managed
                .relations
                .insert((name.schema.clone(), name.name.clone()));
            let key = table.primary_key.as_ref().and_then(|pk| pk.name.clone());
            for index in table.indexes.keys().chain(table.unique.keys()).chain(&key) {
                managed.indexes.insert((name.schema.clone(), index.clone()));
            }
        }
        for name in types.keys() {
            managed
                .types
                .insert((name.schema().to_owned(), name.name().to_owned()));
        }
        for name in search.keys() {
            managed.search.insert((
                name.kind,
                name.name.schema().to_owned(),
                name.name.name().to_owned(),
            ));
        }
        for (id, module) in modules {
            let key = (id.schema().to_owned(), id.name().to_owned());
            match id {
                pbps_model::ModuleId::Named(_) => {
                    managed.relations.insert(key);
                }
                pbps_model::ModuleId::Routine(_) => {
                    managed
                        .routines
                        .entry(key)
                        .or_default()
                        .insert(id.clone(), module.kind);
                }
                pbps_model::ModuleId::Trigger { .. } => {}
            }
        }
        managed
    }

    /// Declared routines these managed objects hold and `desired` does not:
    /// the overloads a plan from this side to `desired` drops.
    pub fn dropped_by(
        &self,
        desired: &Managed,
    ) -> Vec<(pbps_model::ModuleId, pbps_model::ModuleKind)> {
        self.routines
            .values()
            .flatten()
            // A routine the desired schema keeps under another kind is
            // dropped as this kind: the plan's DROP names this one (#1182).
            .filter(|(id, kind)| {
                !desired
                    .routines
                    .values()
                    .any(|kept| kept.get(*id) == Some(*kind))
            })
            .map(|(id, kind)| (id.clone(), *kind))
            .collect()
    }

    /// The scope that captures every managed object of these names with its
    /// bindings, and every same-named object beside it.
    fn scope(&self) -> BTreeSet<CandidateSet> {
        let set = |class, (schema, name): &(String, String)| CandidateSet {
            class,
            namespace: Some(schema.clone()),
            name: Some(name.clone()),
        };
        self.relations
            .iter()
            .map(|key| set(CandidateClass::Relation, key))
            .chain(self.indexes.iter().map(|(schema, name)| {
                set(
                    CandidateClass::Relation,
                    &(schema.clone(), name.raw().to_owned()),
                )
            }))
            .chain(
                self.routines
                    .keys()
                    .map(|key| set(CandidateClass::Routine, key)),
            )
            .chain(self.types.iter().map(|key| set(CandidateClass::Type, key)))
            .collect()
    }

    /// Whether the project declares an enum or a domain of this name.
    pub fn declares_type(&self, schema: &str, name: &str) -> bool {
        self.types.contains(&(schema.to_owned(), name.to_owned()))
    }

    /// [`Self::declares_type`] for a type as `pg_identify_object_as_address`
    /// spells it: one qualified name the engine quoted with its own rule, and
    /// `[]` after an array type. The parts are read back and compared as
    /// names, so the engine decides what needs quotes, not this code.
    pub fn declares_type_spelled(&self, spelled: &str) -> bool {
        let spelled = spelled.strip_suffix("[]").unwrap_or(spelled);
        let Some(parts) = quoted_parts(spelled) else {
            return false;
        };
        let [schema, name] = parts.as_slice() else {
            return false;
        };
        self.declares_type(schema, name)
    }

    /// Whether a relation of this name is managed: a table, a view, or a
    /// named index or key.
    pub fn relation(&self, schema: &str, name: &str) -> bool {
        let key = (schema.to_owned(), name.to_owned());
        self.relations.contains(&key) || self.indexes.contains(&(key.0, key.1.into()))
    }

    /// Whether an object an externals file created holds a managed name: a
    /// relation, index or row type the project declares (#1673). A routine
    /// is not matched by name, since an unmanaged overload may share one; a
    /// routine the externals file creates with a declared signature fails the
    /// compile instead,
    /// which never replaces a routine.
    pub(super) fn names(&self, object: &ObjectIdentity) -> bool {
        let [schema, name] = object.name.as_slice() else {
            return false;
        };
        let key = (schema.clone(), name.clone());
        match object.class.as_str() {
            "pg_class" => {
                self.relations.contains(&key) || self.indexes.contains(&(key.0, key.1.into()))
            }
            "pg_type" => self.relations.contains(&key) || self.types.contains(&key),
            "pg_ts_config" => self
                .search
                .contains(&(pbps_model::SearchKind::Config, key.0, key.1)),
            "pg_ts_dict" => {
                self.search
                    .contains(&(pbps_model::SearchKind::Dictionary, key.0, key.1))
            }
            _ => false,
        }
    }

    fn holds(
        &self,
        class: CandidateClass,
        member: &ObjectIdentity,
        order: &crate::resolver::reconstruct::Reconstruction,
    ) -> bool {
        let [schema, name] = member.name.as_slice() else {
            return false;
        };
        let key = |name: &str| (schema.clone(), name.to_owned());
        match class {
            CandidateClass::Relation => {
                let key = key(name);
                self.relations.contains(&key) || self.indexes.contains(&(key.0, key.1.into()))
            }
            // A table's or view's row type has its name, which no other type
            // can hold while the relation exists; an index has none. Its
            // array type's name is only the engine's first choice, taken by
            // an earlier type of that name, so the array is the project's
            // only through its internal dependency on the row type (#1041).
            CandidateClass::Type => {
                self.relations.contains(&key(name)) || self.types.contains(&key(name))
            }
            // A declared overload the desired schema keeps was compiled on
            // scratch, which gives its catalog identity; one the plan drops is
            // identified from its declared signature. Only those identities
            // are it: a count would let an unmanaged overload stand in for a
            // declared one the target lacks (#1063). Where the plan drops one
            // kind and creates another under the same signature, the target
            // holds the one it drops, so that identity is it (#1182).
            CandidateClass::Routine => self.routines.get(&key(name)).is_some_and(|declared| {
                declared
                    .keys()
                    .filter_map(|id| order.known(id))
                    .any(|known| known == member)
            }),
            CandidateClass::Operator
            | CandidateClass::Collation
            | CandidateClass::OperatorClass
            | CandidateClass::OperatorFamily
            | CandidateClass::Cast
            | CandidateClass::Extension => false,
        }
    }
}

/// The identifiers of a dotted name as the engine's `quote_ident` wrote them:
/// a bare one as is, a quoted one without its quotes and with `""` read as
/// `"`. `None` where the text is no such list. A dot inside quotes is part of
/// its identifier.
fn quoted_parts(spelled: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut chars = spelled.chars().peekable();
    loop {
        let mut part = String::new();
        if chars.next_if_eq(&'"').is_some() {
            loop {
                match chars.next()? {
                    '"' if chars.next_if_eq(&'"').is_some() => part.push('"'),
                    '"' => break,
                    c => part.push(c),
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| *c != '.' && *c != '"') {
                part.push(c);
            }
        }
        if part.is_empty() {
            return None;
        }
        parts.push(part);
        match chars.next() {
            None => return Some(parts),
            Some('.') => {}
            Some(_) => return None,
        }
    }
}

/// Where an unqualified name in each schema's surfaces is looked up.
///
/// The deployer's effective path, as the analysis scope measured and verified
/// it (DECISIONS 520): `pg_catalog`, then each schema of the write path the
/// deployer may use. A configured extra it has no `USAGE` on is not searched,
/// so an object there is no candidate. A schema whose effective path is not
/// known falls back to the whole configured write path, which only adds
/// candidates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Paths {
    extras: Vec<String>,
    effective: BTreeMap<String, Vec<String>>,
}

impl Paths {
    /// `extras` is the write path after an object's own schema; `effective`
    /// the measured path per in-scope schema, `pg_catalog` first.
    pub fn new(extras: Vec<String>, effective: BTreeMap<String, Vec<String>>) -> Self {
        Self { extras, effective }
    }

    fn of(&self, schema: &str) -> Vec<String> {
        if let Some(path) = self.effective.get(schema) {
            return path.clone();
        }
        configured_path(schema, &self.extras)
    }
}

/// Where an unqualified name in an object of `schema` is looked up under the
/// configured write path: `pg_catalog`, the object's own schema, then each
/// extra in the order the emitter writes them. A measured effective path can
/// only leave some of these out.
pub fn configured_path(schema: &str, extras: &[String]) -> Vec<String> {
    let mut path = vec!["pg_catalog".to_owned(), schema.to_owned()];
    for extra in extras {
        if extra != "pg_temp" && !path.contains(extra) {
            path.push(extra.clone());
        }
    }
    path
}

/// The classes a name bound to a target of `class` could bind instead, its
/// own among them. `t(x)` is either: a call when a routine fits exactly, a
/// cast to type `t` when one of that name exists and no exact match does, a
/// call to the best-matching routine otherwise. So a type binding may be a
/// call a same-named routine would now take, and a routine binding one a
/// same-named type would now take (measured on 16 and 18: `foo('x')` calls
/// foo(text) until a type `foo` exists). A cast takes exactly one argument,
/// so only a routine a one-argument call can reach (`one_argument`: its
/// declared count, less defaults, variadic) can be displaced by a type.
fn rivals(class: CandidateClass, one_argument: impl FnOnce() -> bool) -> &'static [CandidateClass] {
    match class {
        CandidateClass::Type => &[CandidateClass::Type, CandidateClass::Routine],
        CandidateClass::Routine if one_argument() => {
            &[CandidateClass::Type, CandidateClass::Routine]
        }
        CandidateClass::Routine => &[CandidateClass::Routine],
        CandidateClass::Relation => &[CandidateClass::Relation],
        CandidateClass::Operator => &[CandidateClass::Operator],
        CandidateClass::Collation => &[CandidateClass::Collation],
        CandidateClass::OperatorClass => &[CandidateClass::OperatorClass],
        CandidateClass::OperatorFamily => &[CandidateClass::OperatorFamily],
        CandidateClass::Cast => &[CandidateClass::Cast],
        CandidateClass::Extension => &[CandidateClass::Extension],
    }
}

/// Whether a name bound to a target of catalog class `bound` could bind a
/// same-named object of class `other` instead, by [`rivals`]. The call's
/// arguments are not known here, so a routine is taken to be callable with
/// one: the answer can only widen (DEC-3222.1).
pub fn may_bind_instead(bound: &str, other: &str) -> bool {
    match (candidate_class(bound), candidate_class(other)) {
        (Some(bound), Some(other)) => rivals(bound, || true).contains(&other),
        _ => bound == other,
    }
}

fn candidate_class(class: &str) -> Option<CandidateClass> {
    Some(match class {
        "pg_class" => CandidateClass::Relation,
        "pg_proc" => CandidateClass::Routine,
        "pg_type" => CandidateClass::Type,
        "pg_operator" => CandidateClass::Operator,
        "pg_collation" => CandidateClass::Collation,
        "pg_opclass" => CandidateClass::OperatorClass,
        "pg_opfamily" => CandidateClass::OperatorFamily,
        _ => return None,
    })
}

/// The relation or routine a surface belongs to: itself, or the object its
/// catalog row hangs off (a rule's view, a default's column's table).
fn owner(object: &ObjectIdentity) -> &ObjectIdentity {
    match object.class.as_str() {
        "pg_class" | "pg_proc" | "pg_type" => object,
        "pg_constraint" => object
            .signature
            .iter()
            .find(|part| part.class == "pg_class" && !part.name.is_empty())
            .unwrap_or(object),
        _ => object.signature.first().map_or(object, owner),
    }
}

fn is_system(schema: &str) -> bool {
    super::super::authorization::is_system_schema(schema)
}

/// The surfaces worth comparing: an object in a user schema that carries
/// bindings on scratch. Scratch's user schemas hold the desired managed
/// objects and, for the resolver, what its externals file staged, so
/// these are the managed declarations and their parts, and the staged
/// objects with bindings, whose verdicts no declaration reads.
fn surfaces(
    desired: &CapturedInputs,
) -> impl Iterator<Item = (&ObjectIdentity, &super::manifest::Input)> {
    desired.inputs.iter().filter(|(object, input)| {
        !input.bindings.is_empty()
            && owner(object)
                .name
                .first()
                .is_some_and(|schema| !is_system(schema))
    })
}

/// The candidate sets a surface depends on, from what it bound on scratch,
/// and every cast: resolution consults them without a name, so a changed
/// or added cast can change any call's or coercion's answer.
fn derived(
    object: &ObjectIdentity,
    input: &super::manifest::Input,
    paths: &Paths,
    routines: &BTreeMap<ObjectIdentity, super::manifest::Input>,
) -> BTreeMap<CandidateSet, bool> {
    // Each set maps to whether only its members a one-argument call can
    // reach matter: true for routines looked up only because a type binding
    // may have been written as a call, which a cast's single argument limits.
    // Casts are consulted with no name by routine, operator and coercion
    // resolution, so a surface that looked up a routine, operator or type
    // depends on every cast. One that only reads relations and columns
    // resolves nothing a cast could change.
    let mut sets = BTreeMap::new();
    if input.bindings.iter().any(|binding| {
        matches!(
            binding.target.class.as_str(),
            "pg_proc" | "pg_operator" | "pg_type"
        ) && resolved_by_name(&binding.node, &binding.path)
    }) {
        sets.insert(
            CandidateSet {
                class: CandidateClass::Cast,
                namespace: None,
                name: None,
            },
            false,
        );
    }
    let Some(schema) = owner(object).name.first() else {
        return sets;
    };
    for binding in input
        .bindings
        .iter()
        .filter(|binding| resolved_by_name(&binding.node, &binding.path))
    {
        let target = &binding.target;
        let (Some(class), [namespace, name]) =
            (candidate_class(&target.class), target.name.as_slice())
        else {
            continue;
        };
        let classes = rivals(class, || callable_with_one(routines, target));
        for space in paths.of(schema).into_iter().chain([namespace.clone()]) {
            for &member_class in classes {
                let one_argument =
                    class == CandidateClass::Type && member_class == CandidateClass::Routine;
                sets.entry(CandidateSet {
                    class: member_class,
                    namespace: Some(space.clone()),
                    name: Some(name.clone()),
                })
                .and_modify(|only| *only &= one_argument)
                .or_insert(one_argument);
            }
        }
    }
    sets
}

/// What to capture on each side: the managed objects of both and every
/// candidate their scratch bindings depend on.
///
/// The built-in objects the desired managed objects reach on scratch are
/// retained too: an index's operator class and access method, a column's
/// type. A target the plan has not touched yet need not reach them, but the
/// closing read after the plan does, so the opening seals the target's own
/// records of them and the closing finds them sealed (#616). They are the
/// engine's and present on every target. So is every collation scratch
/// reaches, whoever made it ([`required_of_target`]). Anything else reached
/// outside the managed set is what the externals file stages, retained as
/// staged.
pub fn scope(desired: &CapturedInputs, managed: &[&Managed], paths: &Paths) -> CaptureScope {
    let mut candidates: BTreeSet<CandidateSet> = managed.iter().flat_map(|m| m.scope()).collect();
    for (object, input) in surfaces(desired) {
        candidates.extend(derived(object, input, paths, &desired.inputs).into_keys());
    }
    let retained = desired
        .inputs
        .keys()
        .filter(|object| required_of_target(object))
        .cloned()
        .collect();
    CaptureScope {
        retained,
        candidates,
    }
}

/// Whether the target must already hold `object` for a plan whose scratch
/// compilation reached it.
///
/// Every collation is one. pbps creates none, so each is the engine's, an
/// extension's or the externals file's, yet a plan can newly refer to any of
/// them, and one the target has no object using yet is read only if asked
/// for here. Unread, the closing manifest holds a binding to a record it has
/// not got (#3515). Candidate sets do not serve: they are name lookups, which
/// a collation the engine chose for an operator's input is not (DEC-3515.1).
fn required_of_target(object: &ObjectIdentity) -> bool {
    built_in(object) || object.class == "pg_collation"
}

/// An object of the engine's own: in a system schema, a system schema
/// itself, or one of the classes with no schema a new object reaches by
/// reference — its access method, language or tablespace. Those exist
/// before anything uses them, so a new routine's `sql` language is present
/// even on a target whose captured routines are all `plpgsql`.
fn built_in(object: &ObjectIdentity) -> bool {
    match (object.class.as_str(), object.name.as_slice()) {
        ("pg_am" | "pg_language" | "pg_tablespace", [_]) => true,
        ("pg_namespace", [schema]) => is_system(schema),
        (_, [schema, _]) => is_system(schema),
        _ => false,
    }
}

/// The first capture of scratch: its managed objects and their bindings,
/// from which [`scope`] derives what both sides must capture.
pub fn managed_scope(desired: &Managed) -> CaptureScope {
    CaptureScope {
        retained: BTreeSet::new(),
        candidates: desired.scope(),
    }
}

/// Whether `member` was compared itself, or is a part of what was, directly
/// or through what it made: a table's row and array types, an index, an
/// owned sequence (#1673). Read from the dependencies the capture holds of
/// `inputs`' own side. Extension membership is not followed: an extension's
/// members were each compared on their own, and one that was not is no part
/// its extension's comparison covers (#1783).
fn carries(
    inputs: &BTreeMap<ObjectIdentity, super::manifest::Input>,
    staged: &super::Staged,
    member: &ObjectIdentity,
) -> bool {
    let mut makers: BTreeMap<&ObjectIdentity, Vec<&ObjectIdentity>> = BTreeMap::new();
    for dependency in inputs.keys() {
        if let ("pg_depend", [kind], [made, maker]) = (
            dependency.class.as_str(),
            dependency.name.as_slice(),
            dependency.signature.as_slice(),
        ) && matches!(kind.as_str(), "i" | "a")
        {
            makers.entry(made).or_default().push(maker);
        }
    }
    let mut pending = vec![member];
    let mut seen = BTreeSet::new();
    while let Some(object) = pending.pop() {
        if !seen.insert(object) {
            continue;
        }
        // The object itself first: an operator's owner is its operand type,
        // which over built-in types is not what the externals file staged.
        if staged.holds(object) || staged.holds(owner(object)) {
            return true;
        }
        pending.extend(makers.get(object).into_iter().flatten().copied());
        pending.extend(makers.get(owner(object)).into_iter().flatten().copied());
    }
    false
}

/// Properties with every role reference removed. The engine's own objects
/// are owned by the bootstrap superuser, whose name is the installation's,
/// and neither ownership nor ACL decides what a name binds to.
pub(super) fn without_roles(value: &Value) -> Value {
    match value {
        Value::Object(map) if map.get("class") == Some(&Value::from("pg_authid")) => Value::Null,
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), without_roles(value)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(without_roles).collect()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => value.clone(),
    }
}

/// Compares every surface the captures share. `target` must have been
/// captured with the scope [`scope`] built from `desired`, and `order` must
/// be the reconstruction that produced `desired`.
pub fn assess(
    target: &CapturedInputs,
    desired: &CapturedInputs,
    managed: &Managed,
    paths: &Paths,
    order: &crate::resolver::reconstruct::Reconstruction,
) -> Assessment {
    assess_with(target, desired, managed, paths, order, None)
}

/// [`assess`] where scratch also holds what a resolver's externals file staged and
/// the comparison accepted (#1673). A staged object, and what it carries,
/// counts as reconstructed. One with bindings is assessed as a surface too,
/// but only a declaration's verdict is read.
pub(super) fn assess_with(
    target: &CapturedInputs,
    desired: &CapturedInputs,
    managed: &Managed,
    paths: &Paths,
    order: &crate::resolver::reconstruct::Reconstruction,
    staged: Option<&super::Staged>,
) -> Assessment {
    // What made each target member, as the target recorded it: the other end
    // of an internal dependency, which the engine alone creates for a part of
    // an object (an identity column's sequence, a row or array type). An
    // automatic one does not say that: any index depends automatically on
    // the columns it covers. A constraint's index is not taken either, since
    // an unmanaged constraint on a managed table makes one too.
    let mut makers: BTreeMap<&ObjectIdentity, Vec<&ObjectIdentity>> = BTreeMap::new();
    for dependency in target.inputs.keys() {
        if let ("pg_depend", [kind], [made, maker]) = (
            dependency.class.as_str(),
            dependency.name.as_slice(),
            dependency.signature.as_slice(),
        ) && kind == "i"
            && maker.class != "pg_constraint"
        {
            makers.entry(made).or_default().push(maker);
        }
    }
    // A target member is the project's own when the model names it, or when
    // an object the model names made it. A same identity on scratch is not
    // enough: scratch made its copy from a declaration, while the target's
    // may be an unmanaged object that holds the name, such as one a plan
    // creates or one that took a generated name first (#1041).
    let own = |class: CandidateClass, member: &ObjectIdentity| {
        managed.holds(class, member, order)
            || makers.get(member).into_iter().flatten().any(|maker| {
                let maker = owner(maker);
                candidate_class(&maker.class)
                    .is_some_and(|class| managed.holds(class, maker, order))
            })
    };
    // A set is faithful when scratch reproduced every target member that
    // could win: the engine's own objects identically, the managed ones as
    // declared. Missing from either capture is not faithful: an uncaptured
    // set is not an empty one.
    let reproduced = |set: &CandidateSet,
                      one_argument: bool,
                      on_target: &BTreeSet<ObjectIdentity>,
                      on_scratch: &BTreeSet<ObjectIdentity>,
                      member: &ObjectIdentity|
     -> bool {
        // A routine a one-argument call cannot reach cannot take a cast.
        let holder = if target.inputs.contains_key(member) {
            &target.inputs
        } else {
            &desired.inputs
        };
        if one_argument && !callable_with_one(holder, member) {
            return true;
        }
        let system = set.class == CandidateClass::Cast
            || member.name.first().is_some_and(|schema| is_system(schema));
        if system {
            // A system schema may also hold what a superuser created
            // there. The externals file's comparison already accepted such a
            // root by its header, without the body (SPEC §9.3.2). Only
            // the root itself: an extension's member there was compared
            // through its extension's version alone, so it is compared
            // in full here, like an initdb member.
            let staged = staged.is_some_and(|staged| staged.holds(member));
            return match (target.inputs.get(member), desired.inputs.get(member)) {
                (Some(left), Some(right)) => {
                    on_target.contains(member)
                        && on_scratch.contains(member)
                        && (staged || properties_equal(&left.properties, &right.properties))
                }
                _ => false,
            };
        }
        // Scratch's user schemas hold only the declarations, what
        // creating them made, and what the externals file staged, so a member
        // only scratch has was reproduced. A target member, whether
        // scratch has the same identity or the plan drops it, must be
        // the project's own, or staged and compared.
        !on_target.contains(member)
            || own(set.class, member)
            || on_scratch.contains(member)
                && staged.is_some_and(|staged| carries(&target.inputs, staged, member))
    };
    let faithful = |(set, one_argument): (&CandidateSet, &bool)| -> bool {
        let (Some(on_target), Some(on_scratch)) =
            (target.candidates.get(set), desired.candidates.get(set))
        else {
            return false;
        };
        on_target
            .union(on_scratch)
            .all(|member| reproduced(set, *one_argument, on_target, on_scratch, member))
    };
    // Unfaithful because the target retains an object, of any candidate
    // class, that is neither managed nor on scratch: only the operator can
    // stage it, since pbps sends no target source of its own (SPEC §9.3.2).
    // The first such member that `faithful` itself fails names the refusal,
    // so a member the call cannot reach is never named (#1517).
    let unstaged = |(set, one_argument): (&CandidateSet, &bool)| {
        let on_target = target.candidates.get(set)?;
        let on_scratch = desired.candidates.get(set)?;
        on_target.iter().find(|member| {
            !on_scratch.contains(*member)
                && !own(set.class, member)
                && !reproduced(set, *one_argument, on_target, on_scratch, member)
        })
    };
    let mut assessment = Assessment::default();
    for (object, input) in surfaces(desired) {
        // A surface the target does not hold yet is created by the plan, or
        // given a new identity. Nothing on the target to compare, but its
        // creation binds against the target's candidates just the same, so
        // scratch must have reproduced them (#1303 review).
        let current = target.inputs.get(object);
        let verdict = if input
            .bindings
            .iter()
            .chain(current.into_iter().flat_map(|current| &current.bindings))
            .any(|binding| binding.target.class == "pg_authid")
        {
            Verdict::Unresolved {
                condition: "a binding names a role, which scratch reproduces under another name"
                    .into(),
            }
        } else if let Some(unstaged) = derived(object, input, paths, &desired.inputs)
            .iter()
            .filter(|set| !faithful(*set))
            .map(&unstaged)
            .reduce(Option::or)
        {
            Verdict::Unresolved {
                condition: match unstaged {
                    // A retained external object, whatever its class and
                    // whether or not the entry has an externals file (#1517).
                    Some(member) => format!(
                        "{} on the target is not in the resolver's externals file, and {} could \
                         bind it; add it to the externals file, or select no resolver and keep \
                         ADR-0013's conservative rebuild",
                        overload(member),
                        // The declaration, not its part: a view's rule, a
                        // default's record. With its signature, as the
                        // candidate is: a declared routine has overloads.
                        overload(owner(object))
                    ),
                    None => "a same-named candidate on the target was not reconstructed on \
                             scratch"
                        .into(),
                },
            }
        } else if compiled_early(object, input, order, &desired.inputs, paths) {
            Verdict::Unresolved {
                condition: "the declaration was compiled before an object sharing a name it bound"
                    .into(),
            }
        } else if let Some(current) = current {
            if input.bindings == current.bindings {
                Verdict::Unaffected
            } else {
                Verdict::Rebuild
            }
        } else {
            Verdict::Created
        };
        assessment.surfaces.insert(object.clone(), verdict);
    }
    // A runtime-bound routine may have no creation-time bindings at all, so
    // it is named whether or not it has a surface to compare, and whether or
    // not the target has it yet: one the plan creates has a body outside the
    // proof just the same (#1064).
    assessment.runtime_bound = desired
        .limitations
        .iter()
        .filter(|object| object.name.first().is_some_and(|schema| !is_system(schema)))
        .cloned()
        .collect();
    assessment
}

fn properties_equal(left: &BTreeMap<String, Value>, right: &BTreeMap<String, Value>) -> bool {
    let strip = |map: &BTreeMap<String, Value>| -> BTreeMap<String, Value> {
        map.iter()
            .map(|(key, value)| (key.clone(), without_roles(value)))
            .collect()
    };
    strip(left) == strip(right)
}

/// Reference fields, by node and field, whose object follows from other
/// parts of the tree rather than from looking a name up. Every type,
/// operator, routine and relation reference the node allowlist admits
/// (`node_fields.rs`) is classified here or left as a name lookup; the
/// binding that decided each of these is compared in its own right, and a
/// same-named object cannot displace them.
///
/// Left as lookups, because each can be a name written in the source and is
/// stored no differently when it was not (#1062): a constant's type
/// (`'x'::t`), a coercion's, domain coercion's, row conversion's or row
/// constructor's result (`::t`, `ROW(..)::t`), a RETURNING or XMLSERIALIZE
/// type, a table function's or routine's column definition list, an
/// operator, routine, aggregate or window function, an ON CONFLICT
/// operator class, a TABLESAMPLE method and a relation read by name.
const DETERMINED: &[(&str, &str)] = &[
    // An operator's implementation, and its hashed or negated form.
    ("OPEXPR", "opfuncid"),
    ("DISTINCTEXPR", "opfuncid"),
    ("NULLIFEXPR", "opfuncid"),
    ("SCALARARRAYOPEXPR", "opfuncid"),
    ("SCALARARRAYOPEXPR", "hashfuncid"),
    ("SCALARARRAYOPEXPR", "negfuncid"),
    ("ROWCOMPAREEXPR", "opfamilies"),
    // Result and transition types of a call, operator or aggregate.
    ("FUNCEXPR", "funcresulttype"),
    ("OPEXPR", "opresulttype"),
    ("DISTINCTEXPR", "opresulttype"),
    ("NULLIFEXPR", "opresulttype"),
    ("AGGREF", "aggtype"),
    ("AGGREF", "aggtranstype"),
    ("AGGREF", "aggargtypes"),
    ("WINDOWFUNC", "wintype"),
    ("MERGESUPPORTFUNC", "msftype"),
    // A column's, field's or placeholder's type.
    ("VAR", "vartype"),
    ("FIELDSELECT", "resulttype"),
    ("FIELDSTORE", "resulttype"),
    ("PARAM", "paramtype"),
    ("CASETESTEXPR", "typeId"),
    ("COERCETODOMAINVALUE", "typeId"),
    ("SETTODEFAULT", "typeId"),
    // Common types of the operands.
    ("CASEEXPR", "casetype"),
    ("COALESCEEXPR", "coalescetype"),
    ("MINMAXEXPR", "minmaxtype"),
    ("ARRAYEXPR", "array_typeid"),
    ("ARRAYEXPR", "element_typeid"),
    ("SUBSCRIPTINGREF", "refcontainertype"),
    ("SUBSCRIPTINGREF", "refelemtype"),
    ("SUBSCRIPTINGREF", "refrestype"),
    // Output types of a query: a CTE, a VALUES list or tuplestore range,
    // a set operation, a CYCLE mark.
    ("COMMONTABLEEXPR", "ctecoltypes"),
    ("RANGETBLENTRY", "coltypes"),
    ("SETOPERATIONSTMT", "colTypes"),
    ("CTECYCLECLAUSE", "cycle_mark_type"),
    ("CTECYCLECLAUSE", "cycle_mark_neop"),
    // An SQL value function's fixed type, such as CURRENT_DATE's.
    ("SQLVALUEFUNCTION", "type"),
    // An identity column's sequence and type, a target's origin column,
    // a RANGE frame's offset functions.
    ("NEXTVALUEEXPR", "seqid"),
    ("NEXTVALUEEXPR", "typeId"),
    ("TARGETENTRY", "resorigtbl"),
    ("WINDOWCLAUSE", "startInRangeFunc"),
    ("WINDOWCLAUSE", "endInRangeFunc"),
    // A grouping's, DISTINCT's or set operation's equality operator.
    ("SORTGROUPCLAUSE", "eqop"),
];

/// Whether a binding's object was selected by name resolution, so that a
/// same-named object could have been selected instead. The field is the
/// binding path's last named step; a trailing number is a list position.
pub fn resolved_by_name(node: &str, path: &[String]) -> bool {
    let mut named = path
        .iter()
        .rev()
        .filter(|step| step.parse::<usize>().is_err());
    let Some(field) = named.next() else {
        return true;
    };
    // An ordering operator comes from the type's default operator class,
    // except under an ORDER BY, a window's included, where `USING <` can
    // name it and it is stored no differently.
    if node == "SORTGROUPCLAUSE" && field == "sortop" {
        return named.any(|step| step == "sortClause" || step == "orderClause");
    }
    let collation = field.ends_with("collid") || field == "collation";
    !collation
        && !DETERMINED
            .iter()
            .any(|(determined_node, determined)| *determined_node == node && determined == field)
}

/// Whether a call with exactly one argument can reach `routine`: its
/// declared argument count less its defaults is at most one, and it takes at
/// least one or is variadic. The count at the call site is not in the
/// binding, so every routine such a call could reach counts; one whose
/// properties are unreadable counts too.
fn callable_with_one(
    routines: &BTreeMap<ObjectIdentity, super::manifest::Input>,
    routine: &ObjectIdentity,
) -> bool {
    let Some(input) = routines.get(routine) else {
        return true;
    };
    let number = |field: &str| input.properties.get(field).and_then(Value::as_u64);
    let (Some(arguments), Some(defaults)) = (number("pronargs"), number("pronargdefaults")) else {
        return true;
    };
    let variadic = input
        .properties
        .get("provariadic")
        .is_none_or(|value| !value.is_null());
    arguments.saturating_sub(defaults) <= 1 && (arguments >= 1 || variadic)
}

/// Whether the module this surface belongs to bound a name that only came
/// into being later in the reconstruction.
fn compiled_early(
    object: &ObjectIdentity,
    input: &super::manifest::Input,
    order: &crate::resolver::reconstruct::Reconstruction,
    routines: &BTreeMap<ObjectIdentity, super::manifest::Input>,
    paths: &Paths,
) -> bool {
    let Some(_completed) = order.observations() else {
        return true;
    };
    let owner = owner(object);
    // A generated expression has its own installation step after creation
    // parts expand: found by its column (DEC-1503.1, #1778).
    let generated = match (object.class.as_str(), object.signature.as_slice()) {
        ("pg_attrdef", [column]) => match (column.name.as_slice(), column.signature.as_slice()) {
            ([name], [table]) => match table.name.as_slice() {
                [schema, table] => order.later_names_generated(schema, table, name),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    };
    let Some(later) = generated.or_else(|| order.later_names(owner)) else {
        return false;
    };
    let path = owner
        .name
        .first()
        .map(|schema| paths.of(schema))
        .unwrap_or_default();
    // Only an object that could have been resolved instead counts: of a
    // kind that can take the binding, in the schema the binding named or on
    // the declaration's path. An index named like a routine a view calls,
    // or a relation in a schema the declaration never searches, could not.
    input
        .bindings
        .iter()
        .filter(|binding| resolved_by_name(&binding.node, &binding.path))
        .any(|binding| {
            let [bound_schema, bound] = binding.target.name.as_slice() else {
                return false;
            };
            later.iter().any(|(kind, schema, name)| {
                *name == bound
                    && (*schema == bound_schema || path.iter().any(|visible| visible == schema))
                    && kind.shadows(
                        &binding.target.class,
                        binding.target.class == "pg_proc"
                            && callable_with_one(routines, &binding.target),
                    )
            })
        })
}

/// A candidate as a refusal names it, with its signature, whatever its
/// class: a set holds every member of a name (a routine's or an operator's
/// overloads, an operator class per access method), and a cast has no name
/// at all, its two types are its identity. The name alone would not say
/// which one the operator has to stage (#1517, #1945 review).
fn overload(member: &ObjectIdentity) -> String {
    let arguments: Vec<String> = member
        .signature
        .iter()
        .map(|argument| argument.name.join("."))
        .collect();
    if let ("pg_cast", [source, target]) = (member.class.as_str(), arguments.as_slice()) {
        return format!("cast ({source} AS {target})");
    }
    let name = super::staged::named(member);
    if arguments.is_empty() {
        return name;
    }
    format!("{name}({})", arguments.join(", "))
}

#[cfg(test)]
mod tests {
    use super::super::bindings::Binding;
    use super::super::manifest::Input;
    use super::*;
    use serde_json::json;

    /// An externals file that creates a text search object the project declares is in the
    /// managed set, by kind and schema: a configuration is not the dictionary of its name,
    /// and another schema's object is another object (DEC-2728.2).
    #[test]
    fn a_declared_text_search_object_is_in_the_managed_set_by_its_kind() {
        let mut schema = pbps_model::Schema::default();
        schema.search.insert(
            "config app.docs".parse().unwrap(),
            pbps_model::SearchObject::Config {
                parser: "pg_catalog.\"default\"".parse().unwrap(),
                mappings: Default::default(),
            },
        );
        let managed = Managed::from_schema(&schema);
        let object = |class: &str, schema: &str, name: &str| ObjectIdentity {
            class: class.into(),
            name: vec![schema.into(), name.into()],
            signature: Vec::new(),
        };
        assert!(managed.names(&object("pg_ts_config", "app", "docs")));
        assert!(!managed.names(&object("pg_ts_dict", "app", "docs")));
        assert!(!managed.names(&object("pg_ts_config", "other", "docs")));
        assert!(!managed.names(&object("pg_ts_config", "app", "elsewhere")));
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL 16 and 18"]
    #[allow(clippy::wildcard_enum_match_arm)]
    async fn actual_success_order_detects_early_staged_bindings_across_ranges() {
        use crate::resolver::reconstruct::trial_tests as f;
        use pbps_model::{ModuleKind, SessionZone};
        for server in f::servers() {
            for split in [false, true] {
                let (mut admin, mut conn, name, _) = f::database(&server).await;
                conn.execute("CREATE SCHEMA ext; CREATE TABLE ext.t(a integer)")
                    .await
                    .unwrap();
                let pg = crate::Postgres::with_write_path_extras(vec!["ext".into()]);
                let changes = [
                    f::table("app.f(z)"),
                    f::module("app.v", ModuleKind::View, "SELECT * FROM t"),
                    f::module(
                        "app.f(integer)",
                        ModuleKind::Function,
                        "(integer) RETURNS integer LANGUAGE sql IMMUTABLE RETURN $1",
                    ),
                ];
                let mut order = f::build(&pg, &changes, &Default::default(), false);
                if split {
                    // Complete prefix contains view and provider; the original
                    // table is deliberately the suffix, not pulled across.
                    let changes = [changes[1].clone(), changes[2].clone(), changes[0].clone()];
                    order = f::build(&pg, &changes, &Default::default(), false);
                    order.fixture_fill_at(
                        2,
                        vec![(
                            crate::resolver::reconstruct::Nameable::Type,
                            "ext".into(),
                            "filled".into(),
                        )],
                    );
                    order
                        .compile_next(&pg, &SessionZone::utc(), &mut conn)
                        .await
                        .unwrap();
                    let before_fill = crate::resolver::externals::inventory(&mut conn)
                        .await
                        .unwrap();
                    conn.execute("CREATE DOMAIN ext.filled AS integer")
                        .await
                        .unwrap();
                    let after_fill = crate::resolver::externals::inventory(&mut conn)
                        .await
                        .unwrap();
                    order.finish_fill(&before_fill, &after_fill).unwrap();
                    order
                        .compile_next(&pg, &SessionZone::utc(), &mut conn)
                        .await
                        .unwrap();
                } else {
                    order
                        .compile(&pg, &SessionZone::utc(), &mut conn)
                        .await
                        .unwrap();
                }
                let managed =
                    super::super::Managed::from_schema(&{
                        let mut schema = pbps_model::Schema::default();
                        for c in &changes {
                            match c {
                                pbps_model::Change::Table(
                                    pbps_model::TableChange::CreateTable { name, table, .. },
                                ) => {
                                    schema.tables.insert(name.clone(), *table.clone());
                                }
                                pbps_model::Change::Module(
                                    pbps_model::ModuleChange::CreateModule { id, module },
                                ) => {
                                    schema.modules.insert(id.clone(), *module.clone());
                                }
                                _ => unreachable!(),
                            }
                        }
                        schema
                    });
                let captured =
                    super::super::capture(&mut conn, &super::super::managed_scope(&managed))
                        .await
                        .unwrap();
                let view = id("pg_class", &["app", "v"], vec![]);
                let object = id("pg_rewrite", &["_RETURN"], vec![view.clone()]);
                let input = &captured.inputs[&object];
                assert!(
                    input.bindings.iter().any(|b| b.target.name == ["ext", "t"]),
                    "the actual view must retain its ext.t binding"
                );
                assert!(order.later_names(&view).unwrap().contains(&(
                    crate::resolver::reconstruct::Nameable::Relation,
                    "app",
                    "t"
                )));
                if split {
                    assert!(order.later_names(&view).unwrap().contains(&(
                        crate::resolver::reconstruct::Nameable::Type,
                        "ext",
                        "filled"
                    )));
                }
                assert!(compiled_early(
                    &object,
                    input,
                    &order,
                    &captured.inputs,
                    &Paths::new(vec!["ext".into()], Default::default())
                ));
                f::remove(&mut admin, &name).await;
            }
        }
    }

    /// Literal guesses change which declarations compile later, but only an
    /// actual engine binding to that name can make the earlier surface suspect.
    #[test]
    fn a_data_literal_is_not_an_early_binding_to_the_function_it_names() {
        use pbps_model::ModuleChange;
        use pbps_model::TableChange;
        use pbps_model::{
            Change, Column, Generated, Module, ModuleKind, Table, TableName, Uid, UidKind,
            ValueSource,
        };
        let mut table = Table::default();
        table
            .columns
            .insert("a".into(), Column::new("integer".parse().unwrap()));
        let mut generated = Column::new("integer".parse().unwrap());
        generated.value_source = ValueSource::Generated(Generated {
            expression: "a + length('f')".into(),
            stored: true,
        });
        table.columns.insert("g".into(), generated);
        let changes = [
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "t", 0), name: TableName::new("app", "t"),
                table: Box::new(table), beside_default: None, moves_at_most: None,
            }),
            Change::Module(ModuleChange::CreateModule {
                id: "app.f(integer)".parse().unwrap(), module: Box::new(Module {
                    kind: ModuleKind::Function, description: None,
                    definition: "(integer) RETURNS integer LANGUAGE sql IMMUTABLE AS $$ SELECT count(*)::int FROM app.t $$".into(),
                    options: Default::default(),
                }),
            }),
        ];
        let object = id(
            "pg_attrdef",
            &[],
            vec![id(
                "column",
                &["g"],
                vec![id("pg_class", &["app", "t"], Vec::new())],
            )],
        );
        let bound = |schema, name| Input {
            properties: BTreeMap::new(),
            bindings: vec![Binding {
                node: "FUNCEXPR".into(),
                path: vec!["funcid".into()],
                target: id("pg_proc", &[schema, name], Vec::new()),
            }],
        };
        for version in [160_000, 180_000] {
            let pg = crate::Postgres::new().with_server_version(version);
            let mut order = crate::resolver::reconstruct::Reconstruction::new(
                &pg,
                &crate::resolver::reconstruct::fixture_plan(&changes),
                &crate::resolver::reconstruct::fixture_ids(&changes),
            )
            .unwrap();
            order.observe_blueprint_fixture();
            assert_eq!(
                order
                    .later_names_generated("app", "t", "g")
                    .unwrap()
                    .contains(&(crate::resolver::reconstruct::Nameable::Routine, "app", "f")),
                version < 180_000
            );
            assert!(!compiled_early(
                &object,
                &bound("pg_catalog", "length"),
                &order,
                &BTreeMap::new(),
                &Paths::default()
            ));
            // A real binding to a homonym is still checked against the later
            // declaration; a guessed string must not disable that protection.
            assert_eq!(
                compiled_early(
                    &object,
                    &bound("ext", "f"),
                    &order,
                    &BTreeMap::new(),
                    &Paths::default()
                ),
                version < 180_000
            );
        }
    }

    fn keys(sets: BTreeMap<CandidateSet, bool>) -> BTreeSet<CandidateSet> {
        sets.into_keys().collect()
    }

    fn id(class: &str, name: &[&str], signature: Vec<ObjectIdentity>) -> ObjectIdentity {
        ObjectIdentity {
            class: class.into(),
            name: name.iter().map(|&part| part.to_owned()).collect(),
            signature,
        }
    }

    /// The engine's objects are owned by the bootstrap superuser, whose name
    /// is the installation's. A role, wherever it appears, decides nothing;
    /// any other property still does.
    #[test]
    fn a_built_in_is_the_same_whoever_owns_it_and_not_when_a_property_moves() {
        let owner = |name: &str| json!(id("pg_authid", &[name], Vec::new()));
        let properties = |role: &str, context: &str| {
            BTreeMap::from([
                ("castowner".to_owned(), owner(role)),
                (
                    "acl".to_owned(),
                    json!([{"grantor": owner(role), "grantee": owner("pg_monitor"), "privilege": "USAGE"}]),
                ),
                ("castcontext".to_owned(), json!(context)),
            ])
        };
        assert!(properties_equal(
            &properties("postgres", "i"),
            &properties("admin", "i")
        ));
        assert!(!properties_equal(
            &properties("postgres", "i"),
            &properties("postgres", "a")
        ));
    }

    #[test]
    fn every_collation_scratch_reaches_is_required_of_the_target() {
        // A collation's identity ends with its encoding, so the built-in
        // rule alone does not know a system one.
        for schema in ["pg_catalog", "ext"] {
            let collation = id("pg_collation", &[schema, "mine", "-1"], Vec::new());
            assert!(!built_in(&collation));
            assert!(required_of_target(&collation));
        }
        assert!(required_of_target(&id(
            "pg_type",
            &["pg_catalog", "text"],
            Vec::new()
        )));
        // Negative: what the plan may create, and what only an externals
        // file stages, is not required by this rule.
        for class in ["pg_class", "pg_type", "pg_proc", "pg_operator"] {
            assert!(!required_of_target(&id(
                class,
                &["ext", "mine"],
                Vec::new()
            )));
        }
        assert!(!required_of_target(&id(
            "pg_namespace",
            &["ext"],
            Vec::new()
        )));
    }

    /// What the opening retains beside the managed objects is the engine's
    /// own: a system schema's object, or an access method (#616). A user
    /// schema's object, or a part named under its relation, is not.
    #[test]
    fn only_the_engines_own_objects_are_retained_as_built_in() {
        assert!(built_in(&id("pg_am", &["gin"], Vec::new())));
        assert!(built_in(&id("pg_language", &["sql"], Vec::new())));
        assert!(built_in(&id("pg_tablespace", &["pg_default"], Vec::new())));
        assert!(built_in(&id("pg_namespace", &["pg_catalog"], Vec::new())));
        // A schema the plan may create is not the engine's.
        assert!(!built_in(&id("pg_namespace", &["app"], Vec::new())));
        assert!(!built_in(&id("pg_extension", &["pg_trgm"], Vec::new())));
        assert!(built_in(&id(
            "pg_opclass",
            &["pg_catalog", "jsonb_ops"],
            vec![id("pg_am", &["gin"], Vec::new())]
        )));
        assert!(built_in(&id(
            "pg_type",
            &["information_schema", "sql_identifier"],
            Vec::new()
        )));
        assert!(!built_in(&id("pg_proc", &["app", "f"], Vec::new())));
        assert!(!built_in(&id("pg_class", &["public", "t"], Vec::new())));
        assert!(!built_in(&id(
            "column",
            &["id"],
            vec![id("pg_class", &["pg_catalog", "pg_class"], Vec::new())]
        )));
    }

    fn declaring(types: &[(&str, &str)]) -> Managed {
        Managed {
            types: types
                .iter()
                .map(|(schema, name)| ((*schema).to_owned(), (*name).to_owned()))
                .collect(),
            ..Managed::default()
        }
    }

    /// The engine quotes a keyword, a capital and a character that is no plain
    /// identifier; the name it returns is read back as parts, so a declared
    /// type of any of these is recognised, alone or as an array, and a name
    /// that merely looks alike is not (#2407 review).
    #[test]
    fn a_declared_types_quoted_spelling_is_read_back_as_names() {
        let managed = declaring(&[
            ("app", "select"),
            ("app", "Mood"),
            ("select", "mood"),
            ("app", "odd\"na.me"),
            ("app", "plain"),
        ]);
        for spelled in [
            "app.\"select\"",
            "app.\"select\"[]",
            "app.\"Mood\"",
            "app.\"Mood\"[]",
            "\"select\".mood",
            "\"select\".mood[]",
            "app.\"odd\"\"na.me\"",
            "app.\"odd\"\"na.me\"[]",
            "app.plain",
            "app.plain[]",
        ] {
            assert!(managed.declares_type_spelled(spelled), "{spelled}");
        }
        for spelled in [
            "app.\"select2\"",
            "app.\"Select\"",
            "app.\"SELECT\"[]",
            "app.mood",
            "app.\"plain\"x",
            "app.\"select",
            "app.\"select\"[]x",
            "\"other\".mood",
            "app..plain",
            "plain",
            "a.app.plain",
            "",
        ] {
            assert!(!managed.declares_type_spelled(spelled), "{spelled}");
        }
        assert_eq!(quoted_parts("\"a.b\".\"c\"\"d\"").unwrap(), ["a.b", "c\"d"]);
        assert!(quoted_parts("a.\"\"").is_none());
    }

    /// A declared enum or domain is a managed type: held by its name, named
    /// by an externals file that would create it, and captured as a candidate
    /// set. Its array type is taken through its dependency, as a relation's
    /// is, and an undeclared type of the same name is none of these (#2407).
    #[test]
    fn a_declared_type_is_managed_by_its_name_alone() {
        let mut schema = pbps_model::Schema::default();
        schema.types.insert(
            "app.mood".parse().unwrap(),
            pbps_model::ManagedType::Enum { values: vec![] },
        );
        let managed = Managed::from_schema(&schema);
        let order = crate::resolver::reconstruct::Reconstruction::new(
            &crate::Postgres::new(),
            &crate::resolver::reconstruct::fixture_plan(&[]),
            &pbps_model::IdsFile::default(),
        )
        .unwrap();
        let mood = id("pg_type", &["app", "mood"], Vec::new());
        assert!(managed.holds(CandidateClass::Type, &mood, &order));
        assert!(managed.names(&mood));
        assert!(managed.scope().contains(&CandidateSet {
            class: CandidateClass::Type,
            namespace: Some("app".into()),
            name: Some("mood".into()),
        }));
        // Negative: another name, another schema, and no relation.
        for other in [
            id("pg_type", &["app", "_mood"], Vec::new()),
            id("pg_type", &["app", "other"], Vec::new()),
            id("pg_type", &["ext", "mood"], Vec::new()),
        ] {
            assert!(
                !managed.holds(CandidateClass::Type, &other, &order),
                "{other:?}"
            );
            assert!(!managed.names(&other), "{other:?}");
        }
        assert!(!managed.holds(
            CandidateClass::Relation,
            &id("pg_class", &["app", "mood"], Vec::new()),
            &order
        ));
        assert!(!managed.relation("app", "mood"));
        assert!(!Managed::default().names(&mood));
    }

    /// A relation's name covers its row type and array type. An overload
    /// the plan drops is accounted for by count, so one more member of that
    /// name on the target is an object nobody reconstructed.
    #[test]
    fn managed_names_hold_their_own_objects_and_nothing_beside_them() {
        let mut schema = pbps_model::Schema::default();
        schema
            .tables
            .insert("app.t".parse().unwrap(), pbps_model::Table::default());
        schema.modules.insert(
            "app.f(integer)".parse().unwrap(),
            pbps_model::Module {
                kind: pbps_model::ModuleKind::Function,
                description: None,
                definition: String::new(),
                options: Default::default(),
            },
        );
        let managed = Managed::from_schema(&schema);
        // Nothing compiled or identified: a declared routine holds no
        // overload by its name alone. Identities are pinned on real engines.
        let order = crate::resolver::reconstruct::Reconstruction::new(
            &crate::Postgres::new(),
            &crate::resolver::reconstruct::fixture_plan(&[]),
            &pbps_model::IdsFile::default(),
        )
        .unwrap();
        let relation = id("pg_class", &["app", "t"], Vec::new());
        assert!(managed.holds(CandidateClass::Relation, &relation, &order));
        assert!(managed.holds(
            CandidateClass::Type,
            &id("pg_type", &["app", "t"], Vec::new()),
            &order
        ));
        // The array type's name is not the project's: an earlier type may
        // hold it. The array is taken through its dependency instead.
        assert!(!managed.holds(
            CandidateClass::Type,
            &id("pg_type", &["app", "_t"], Vec::new()),
            &order
        ));
        assert!(!managed.holds(
            CandidateClass::Relation,
            &id("pg_class", &["other", "t"], Vec::new()),
            &order
        ));
        // An index is a relation with no row or array type.
        let mut indexed = pbps_model::Table::default();
        indexed.indexes.insert(
            "ix".into(),
            pbps_model::Index {
                columns: Vec::new(),
                include: Vec::new(),
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        let mut with_index = pbps_model::Schema::default();
        with_index.tables.insert("app.u".parse().unwrap(), indexed);
        let with_index = Managed::from_schema(&with_index);
        assert!(with_index.holds(
            CandidateClass::Relation,
            &id("pg_class", &["app", "ix"], Vec::new()),
            &order
        ));
        assert!(!with_index.holds(
            CandidateClass::Type,
            &id("pg_type", &["app", "ix"], Vec::new()),
            &order
        ));
        assert!(!managed.holds(
            CandidateClass::Operator,
            &id("pg_operator", &["app", "t"], Vec::new()),
            &order
        ));
        let integer = id(
            "pg_proc",
            &["app", "f"],
            vec![id("pg_type", &["pg_catalog", "int4"], Vec::new())],
        );
        assert!(!managed.holds(CandidateClass::Routine, &integer, &order));
    }

    /// A surface depends on every name it bound, looked up along its own
    /// write path and in the schema it bound into, and on every cast. A
    /// column binding names no candidate: its relation already is one.
    #[test]
    fn a_surface_depends_on_its_bound_names_along_its_path_and_on_every_cast() {
        let view = id(
            "pg_rewrite",
            &["_RETURN"],
            vec![id("pg_class", &["app", "v"], Vec::new())],
        );
        let bound = |target| Binding {
            node: "FUNCEXPR".into(),
            path: Vec::new(),
            target,
        };
        let input = Input {
            properties: BTreeMap::new(),
            bindings: vec![
                bound(id(
                    "pg_proc",
                    &["util", "f"],
                    vec![id("pg_type", &["pg_catalog", "text"], Vec::new())],
                )),
                bound(id(
                    "column",
                    &["x"],
                    vec![id("pg_class", &["app", "t"], Vec::new())],
                )),
            ],
        };
        let paths = Paths::new(
            vec!["shared".to_owned(), "pg_temp".to_owned()],
            BTreeMap::new(),
        );
        let sets = keys(derived(&view, &input, &paths, &BTreeMap::new()));
        let set = |class, namespace: Option<&str>, name: Option<&str>| CandidateSet {
            class,
            namespace: namespace.map(str::to_owned),
            name: name.map(str::to_owned),
        };
        assert_eq!(
            sets,
            BTreeSet::from([
                set(CandidateClass::Cast, None, None),
                set(CandidateClass::Routine, Some("pg_catalog"), Some("f")),
                set(CandidateClass::Routine, Some("app"), Some("f")),
                set(CandidateClass::Routine, Some("shared"), Some("f")),
                set(CandidateClass::Routine, Some("util"), Some("f")),
                set(CandidateClass::Type, Some("pg_catalog"), Some("f")),
                set(CandidateClass::Type, Some("app"), Some("f")),
                set(CandidateClass::Type, Some("shared"), Some("f")),
                set(CandidateClass::Type, Some("util"), Some("f")),
            ])
        );
        // A call no one-argument call can reach cannot be a cast, so it
        // derives no type sets; a routine a single argument reaches through
        // its defaults does.
        let routine = |arguments: u64, defaults: u64| {
            let target = id("pg_proc", &["util", "f"], Vec::new());
            let properties = BTreeMap::from([
                ("pronargs".to_owned(), json!(arguments)),
                ("pronargdefaults".to_owned(), json!(defaults)),
                ("provariadic".to_owned(), Value::Null),
            ]);
            let call = Input {
                properties: BTreeMap::new(),
                bindings: vec![bound(target.clone())],
            };
            let catalog = BTreeMap::from([(
                target,
                Input {
                    properties,
                    bindings: Vec::new(),
                },
            )]);
            keys(derived(&view, &call, &paths, &catalog))
                .iter()
                .any(|set| set.class == CandidateClass::Type)
        };
        assert!(!routine(0, 0), "a nullary call is not a cast");
        assert!(!routine(2, 0), "two required arguments are not a cast");
        assert!(routine(1, 0));
        assert!(routine(2, 1), "a defaulted second argument leaves one");
        // An operator's implementation follows from the operator, and a
        // column reference's type from the column: neither was looked up
        // by name, so neither derives a candidate.
        let determined = Input {
            properties: BTreeMap::new(),
            bindings: [
                (
                    "OPEXPR",
                    "opfuncid",
                    id("pg_proc", &["pg_catalog", "int4pl"], Vec::new()),
                ),
                (
                    "VAR",
                    "vartype",
                    id("pg_type", &["pg_catalog", "text"], Vec::new()),
                ),
                (
                    "COALESCEEXPR",
                    "coalescetype",
                    id("pg_type", &["pg_catalog", "text"], Vec::new()),
                ),
                (
                    "SQLVALUEFUNCTION",
                    "type",
                    id("pg_type", &["pg_catalog", "date"], Vec::new()),
                ),
                (
                    "OPEXPR",
                    "inputcollid",
                    id("pg_collation", &["pg_catalog", "default"], Vec::new()),
                ),
            ]
            .into_iter()
            .map(|(node, field, target)| Binding {
                node: node.into(),
                path: vec!["ev_action".into(), "0".into(), field.into(), "0".into()],
                target,
            })
            .collect(),
        };
        // The same field name elsewhere is a written name: XMLSERIALIZE's
        // `AS t` is stored in a `type` field too.
        let written = Input {
            properties: BTreeMap::new(),
            bindings: vec![Binding {
                node: "XMLEXPR".into(),
                path: vec!["ev_action".into(), "type".into()],
                target: id("pg_type", &["pg_catalog", "date"], Vec::new()),
            }],
        };
        assert!(
            keys(derived(&view, &written, &paths, &BTreeMap::new()))
                .iter()
                .any(|set| set.class == CandidateClass::Type)
        );
        assert_eq!(
            keys(derived(&view, &determined, &paths, &BTreeMap::new())),
            BTreeSet::new(),
            "nothing looked up, so not even a cast can change the surface"
        );
        // An extra the deployer cannot use is not on its measured path, so
        // nothing in it is a candidate.
        let measured = Paths::new(
            vec!["shared".to_owned()],
            BTreeMap::from([(
                "app".to_owned(),
                vec!["pg_catalog".to_owned(), "app".to_owned()],
            )]),
        );
        let visible = keys(derived(&view, &input, &measured, &BTreeMap::new()));
        assert!(
            !visible
                .iter()
                .any(|set| set.namespace.as_deref() == Some("shared"))
        );
        assert!(visible.contains(&set(CandidateClass::Routine, Some("util"), Some("f"))));
        // A type binding looks up same-named routines only as calls a
        // single argument can reach; a routine binding looks up every one.
        let typed = Input {
            properties: BTreeMap::new(),
            bindings: vec![Binding {
                node: "COERCEVIAIO".into(),
                path: vec!["ev_action".into(), "resulttype".into()],
                target: id("pg_type", &["pg_catalog", "f"], Vec::new()),
            }],
        };
        let marked = derived(&view, &typed, &paths, &BTreeMap::new());
        assert_eq!(
            marked.get(&set(CandidateClass::Routine, Some("app"), Some("f"))),
            Some(&true)
        );
        assert_eq!(
            marked.get(&set(CandidateClass::Type, Some("app"), Some("f"))),
            Some(&false)
        );
        let routine_bound = derived(&view, &input, &paths, &BTreeMap::new());
        assert_eq!(
            routine_bound.get(&set(CandidateClass::Routine, Some("app"), Some("f"))),
            Some(&false)
        );
        assert_eq!(owner(&view).name, ["app", "v"]);
        let default = id(
            "pg_attrdef",
            &[],
            vec![id(
                "column",
                &["c"],
                vec![id("pg_class", &["app", "t"], Vec::new())],
            )],
        );
        assert_eq!(owner(&default).name, ["app", "t"]);
    }
}
