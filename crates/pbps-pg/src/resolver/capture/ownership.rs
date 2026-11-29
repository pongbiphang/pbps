//! UID-backed PostgreSQL catalog ownership within the producer's fresh read.
//!
//! A catalog dependency is evidence about an engine-owned child only after a
//! declared root has been identified. In particular, an automatic dependency
//! from an ordinary index to a table or column does not make that index part
//! of the declaration (DEC-1274.1).

use super::{CapturedInputs, DroppedSignature, Uncovered};
use pbps_db::resolver::capture::ObjectIdentity;
use pbps_model::ValueSource;
use pbps_model::resolver::{ObjectOwnership, Surface};
use pbps_model::{IdsFile, ModuleId, ModuleKind, Schema, TableName};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Input supplied by the authorized fresh-read producer. The routine roots
/// come from its compiled routine identities and same-snapshot DROP lookups;
/// neither serialized manifests nor guessed signatures may supply them.
pub struct RecordedOwnership<'a> {
    pub schema: &'a Schema,
    pub ids: &'a IdsFile,
    pub routines: &'a BTreeMap<ModuleId, ObjectIdentity>,
    pub dropped: &'a BTreeMap<ModuleId, DroppedSignature>,
    /// Schemas the measured scope expressly includes. They have no table UID.
    pub namespaces: &'a BTreeSet<String>,
}

fn identity(class: &str, name: Vec<String>, signature: Vec<ObjectIdentity>) -> ObjectIdentity {
    ObjectIdentity {
        class: class.into(),
        name,
        signature,
    }
}

fn relation(name: &TableName) -> ObjectIdentity {
    identity(
        "pg_class",
        vec![name.schema.clone(), name.name.clone()],
        Vec::new(),
    )
}

fn property<'a>(
    capture: &'a CapturedInputs,
    object: &ObjectIdentity,
    key: &str,
) -> Result<Option<&'a str>, Uncovered> {
    capture
        .inputs
        .get(object)
        .map(|input| {
            input
                .properties
                .get(key)
                .and_then(Value::as_str)
                .ok_or_else(|| Uncovered::object(object, "declared catalog kind is unreadable"))
        })
        .transpose()
}

fn assign(
    owned: &mut BTreeMap<ObjectIdentity, Surface>,
    object: ObjectIdentity,
    surface: Surface,
) -> Result<(), Uncovered> {
    if let Some(previous) = owned.insert(object.clone(), surface.clone())
        && previous != surface
    {
        return Err(Uncovered::object(
            &object,
            "catalog record has conflicting declared owners",
        ));
    }
    Ok(())
}

fn direct(
    capture: &CapturedInputs,
    owned: &mut BTreeMap<ObjectIdentity, Surface>,
    object: ObjectIdentity,
    kind_field: &str,
    accepted: &[&str],
    surface: Surface,
) -> Result<(), Uncovered> {
    if let Some(kind) = property(capture, &object, kind_field)? {
        if !accepted.contains(&kind) {
            return Err(Uncovered::object(
                &object,
                "declared name has a different catalog kind",
            ));
        }
        assign(owned, object, surface)?;
    }
    Ok(())
}

fn physical_attribute(
    capture: &CapturedInputs,
    child: &ObjectIdentity,
    parent: &ObjectIdentity,
) -> Result<i32, Uncovered> {
    let fail = || Uncovered::object(child, "physical attribute provenance is unreadable");
    let number = *capture.attribute_numbers.get(child).ok_or_else(fail)?;
    let input = capture.inputs.get(child).ok_or_else(fail)?;
    let relation: ObjectIdentity =
        serde_json::from_value(input.properties.get("attrelid").cloned().ok_or_else(fail)?)
            .map_err(|_| fail())?;
    if number == 0
        || child.signature.len() != 1
        || child.name.len() != 1
        || relation != *parent
        || input.properties.get("attname").and_then(Value::as_str)
            != child.name.first().map(String::as_str)
        || input.properties.get("attisdropped") != Some(&Value::Bool(false))
    {
        return Err(fail());
    }
    Ok(number)
}

/// Only physical attributes of an independently owned relation inherit its
/// typed surface. A referenced column on some other relation grants nothing.
fn physical_attributes(
    capture: &CapturedInputs,
    owned: &mut BTreeMap<ObjectIdentity, Surface>,
    parent: &ObjectIdentity,
    surface: &Surface,
    system: bool,
) -> Result<(), Uncovered> {
    for child in capture
        .inputs
        .keys()
        .filter(|id| id.class == "column" && id.signature.first() == Some(parent))
    {
        let number = physical_attribute(capture, child, parent)?;
        if (number < 0) == system {
            assign(owned, child.clone(), surface.clone())?;
        }
    }
    Ok(())
}

/// Classify exact roots before raw kind/provenance properties are erased by
/// sealing. Absence stays absence; a present root of the wrong kind refuses.
/// Missing or corrupt recorded UID authority also refuses, rather than
/// granting ownership to whatever currently holds the declared spelling.
pub(super) fn classify(
    capture: &CapturedInputs,
    recorded: &RecordedOwnership<'_>,
) -> Result<BTreeMap<ObjectIdentity, ObjectOwnership>, Uncovered> {
    recorded
        .ids
        .validate()
        .map_err(|_| Uncovered::class("recorded-uid", "recorded managed identities are invalid"))?;
    let mut owned = BTreeMap::new();
    let mut inherited_columns = BTreeSet::new();
    // Each declared partition's relation, which the engine's own copies on it
    // are tied to.
    let mut partitions = BTreeMap::new();
    // Asked once per declared table and column (#1870).
    let recorded_names = recorded.ids.index();
    // Each declared `serial`'s exact sequence, by the column that owns it
    // (#1631): the automatic edge from that sequence to that column, and no
    // other, conveys the column's surface.
    let mut serials: BTreeMap<ObjectIdentity, ObjectIdentity> = BTreeMap::new();
    for schema in recorded.namespaces {
        let namespace = identity("pg_namespace", vec![schema.clone()], Vec::new());
        if capture.inputs.contains_key(&namespace) {
            assign(&mut owned, namespace, Surface::Namespace(schema.clone()))?;
        }
    }
    for (name, table) in &recorded.schema.tables {
        let expressions: BTreeSet<_> = table.expression_columns().cloned().collect();
        if recorded_names.table_uid(name).is_none() {
            return Err(Uncovered::class(
                "recorded-uid",
                "declared table lacks its recorded UID",
            ));
        }
        let table_id = relation(name);
        let table_owner = Surface::Table(name.clone());
        direct(
            capture,
            &mut owned,
            table_id.clone(),
            "relkind",
            &["r", "p"],
            table_owner.clone(),
        )?;
        if owned.get(&table_id) == Some(&table_owner) {
            physical_attributes(capture, &mut owned, &table_id, &table_owner, true)?;
            if table.partition_of.is_some() {
                // DEC-1566.1: a partition has no declared columns of its own.
                // Its root's shape authorizes only these physical user columns,
                // under this partition's table UID, never an extra catalog row.
                let chain = pbps_model::partitions::ancestor_chain(name, &recorded.schema.tables)
                    .ok_or_else(|| {
                    Uncovered::object(&table_id, "partition ancestry is unreadable")
                })?;
                if chain
                    .iter()
                    .any(|(ancestor, _)| recorded_names.table_uid(ancestor).is_none())
                {
                    return Err(Uncovered::object(
                        &table_id,
                        "partition ancestor lacks its recorded UID",
                    ));
                }
                let (root_name, root) = chain.last().expect("ancestry includes the current table");
                let inherited_expressions: BTreeSet<_> = chain
                    .iter()
                    .skip(1)
                    .flat_map(|(_, ancestor)| ancestor.expression_columns())
                    .cloned()
                    .collect();
                for column in root.columns.keys() {
                    if recorded_names
                        .column_uid(&root_name.column(column))
                        .is_none()
                    {
                        return Err(Uncovered::object(
                            &table_id,
                            "inherited column lacks its root's recorded UID",
                        ));
                    }
                    let child =
                        identity("column", vec![column.raw().into()], vec![table_id.clone()]);
                    if capture.inputs.contains_key(&child) {
                        if physical_attribute(capture, &child, &table_id)? <= 0 {
                            return Err(Uncovered::object(
                                &child,
                                "inherited user column has a non-user attribute number",
                            ));
                        }
                        assign(&mut owned, child.clone(), table_owner.clone())?;
                        inherited_columns.insert(child.clone());
                        // The declared ancestor's expression authorizes this
                        // physical copy under the partition's table UID, as
                        // for its inherited column (DEC-1587.1, DEC-1566.1).
                        // An explicit own default gets its exact surface below.
                        if !expressions.contains(column) && inherited_expressions.contains(column) {
                            let default = identity("pg_attrdef", Vec::new(), vec![child]);
                            if capture.inputs.contains_key(&default) {
                                assign(&mut owned, default, table_owner.clone())?;
                            }
                        }
                    }
                }
                // A check an ancestor declares is on the partition under the
                // same name, made there or taken from the table by `ATTACH`;
                // no dependency ties the two, only the name and the count of
                // parents it is inherited from (DEC-3075.1).
                let inherited_checks: BTreeSet<_> = chain
                    .iter()
                    .skip(1)
                    .flat_map(|(_, ancestor)| ancestor.checks.keys())
                    .filter(|check| !table.checks.contains_key(*check))
                    .collect();
                for object in capture.inputs.keys().filter(|object| {
                    object.class == "pg_constraint" && object.signature.get(1) == Some(&table_id)
                }) {
                    if !inherited_checks
                        .iter()
                        .any(|check| object.name == [check.raw()])
                        || property(capture, object, "contype")? != Some("c")
                    {
                        continue;
                    }
                    let parents = capture
                        .inputs
                        .get(object)
                        .and_then(|input| input.properties.get("coninhcount"))
                        .and_then(Value::as_u64)
                        .ok_or_else(|| {
                            Uncovered::object(object, "declared check's inheritance is unreadable")
                        })?;
                    if parents > 0 {
                        assign(&mut owned, object.clone(), table_owner.clone())?;
                    }
                }
                partitions.insert(table_id.clone(), table_owner.clone());
            }
        }
        // A policy is an exact declared child of this UID-proven table,
        // not a new binding surface (#1172, #595). Its dependency rows
        // inherit this owner below; the objects it references never do.
        for policy in table.row_policies.keys() {
            let object = identity("pg_policy", vec![policy.clone()], vec![table_id.clone()]);
            if let Some(input) = capture.inputs.get(&object) {
                let fail =
                    || Uncovered::object(&object, "declared policy provenance is unreadable");
                let parent: ObjectIdentity = serde_json::from_value(
                    input.properties.get("polrelid").cloned().ok_or_else(fail)?,
                )
                .map_err(|_| fail())?;
                if owned.get(&table_id) != Some(&table_owner)
                    || parent != table_id
                    || input.properties.get("polname").and_then(Value::as_str)
                        != Some(policy.as_str())
                {
                    return Err(fail());
                }
                assign(&mut owned, object, table_owner.clone())?;
            }
        }
        for (column, declaration) in &table.columns {
            let reference = name.column(column);
            if recorded_names.column_uid(&reference).is_none() {
                return Err(Uncovered::class(
                    "recorded-uid",
                    "declared column lacks its recorded UID",
                ));
            }
            // The captured pg_attribute row has a logical `column` address;
            // its raw catalog class is not the address used by pg_attrdef.
            let column_id = identity(
                "column",
                vec![column.raw().to_owned()],
                vec![table_id.clone()],
            );
            if capture.inputs.contains_key(&column_id) {
                if !owned.contains_key(&table_id) {
                    return Err(Uncovered::object(
                        &column_id,
                        "declared column has no qualified table root",
                    ));
                }
                assign(
                    &mut owned,
                    column_id.clone(),
                    Surface::Column(reference.clone()),
                )?;
            }
            if let ValueSource::Sequence(sequence) = &declaration.value_source {
                serials.insert(
                    relation(&crate::emit::owned_sequence(name, column.raw(), sequence)),
                    column_id.clone(),
                );
            }
            let default_id = identity("pg_attrdef", Vec::new(), vec![column_id]);
            if capture.inputs.contains_key(&default_id)
                && let ValueSource::Sequence(_) = &declaration.value_source
            {
                // The column's own: it goes with the column and its sequence,
                // and holds no text a declaration binds (#1631).
                assign(&mut owned, default_id, Surface::Column(reference))?;
            }
        }
        // One expression inventory includes defaults, generated expressions
        // and partition overrides, while excluding serial's engine-owned text.
        for column in &expressions {
            let reference = name.column(column);
            let column_id = identity("column", vec![column.raw().into()], vec![table_id.clone()]);
            let default_id = identity("pg_attrdef", Vec::new(), vec![column_id.clone()]);
            if capture.inputs.contains_key(&default_id) {
                if !owned.contains_key(&column_id) {
                    return Err(Uncovered::object(
                        &default_id,
                        "declared expression has no qualified column root",
                    ));
                }
                // Generated attrdefs and partition overrides are independent
                // binding surfaces; their column's owner must not replace them.
                assign(&mut owned, default_id, Surface::Default(reference))?;
            }
        }
        for check in table.checks.keys() {
            let found = capture
                .inputs
                .keys()
                .filter(|object| {
                    object.class == "pg_constraint"
                        && object.name.len() == 1
                        && object.name[0] == check.raw()
                        && object.signature.get(1) == Some(&table_id)
                })
                .cloned()
                .collect::<Vec<_>>();
            for object in found {
                direct(
                    capture,
                    &mut owned,
                    object,
                    "contype",
                    &["c"],
                    Surface::Check {
                        table: name.clone(),
                        name: check.clone(),
                    },
                )?;
            }
        }
        for index in table.indexes.keys() {
            let object = identity(
                "pg_class",
                vec![name.schema.clone(), index.raw().to_owned()],
                Vec::new(),
            );
            if capture.inputs.contains_key(&object) {
                let metadata = identity("pg_index", Vec::new(), vec![object.clone()]);
                let parent = capture
                    .inputs
                    .get(&metadata)
                    .and_then(|row| row.properties.get("indrelid"))
                    .and_then(|value| serde_json::from_value::<ObjectIdentity>(value.clone()).ok())
                    .ok_or_else(|| {
                        Uncovered::object(&object, "declared index parent is unreadable")
                    })?;
                if parent != table_id {
                    return Err(Uncovered::object(
                        &object,
                        "declared index belongs to a different table",
                    ));
                }
            }
            let index_owner = Surface::Index {
                table: name.clone(),
                name: index.clone(),
            };
            direct(
                capture,
                &mut owned,
                object.clone(),
                "relkind",
                &["i", "I"],
                index_owner.clone(),
            )?;
            if owned.get(&object) == Some(&index_owner) {
                physical_attributes(capture, &mut owned, &object, &index_owner, false)?;
            }
        }
        // An exclusion constraint is an index surface of its own name: the
        // constraint and the index PostgreSQL builds for it are created and
        // dropped together, so both belong to it (#2448 C1b).
        for exclusion in table.exclude.keys() {
            let index_owner = Surface::Index {
                table: name.clone(),
                name: exclusion.clone(),
            };
            let index = identity(
                "pg_class",
                vec![name.schema.clone(), exclusion.raw().to_owned()],
                Vec::new(),
            );
            direct(
                capture,
                &mut owned,
                index.clone(),
                "relkind",
                &["i", "I"],
                index_owner.clone(),
            )?;
            // The index relation's own columns arrive with it, as a plain
            // index's do; left unowned they read as an unexplained arrival.
            if owned.get(&index) == Some(&index_owner) {
                physical_attributes(capture, &mut owned, &index, &index_owner, false)?;
            }
            let found = capture
                .inputs
                .keys()
                .filter(|object| {
                    object.class == "pg_constraint"
                        && object.name.len() == 1
                        && object.name[0] == exclusion.raw()
                        && object.signature.get(1) == Some(&table_id)
                })
                .cloned()
                .collect::<Vec<_>>();
            for object in found {
                direct(
                    capture,
                    &mut owned,
                    object,
                    "contype",
                    &["x"],
                    index_owner.clone(),
                )?;
            }
        }
        // A key constraint is independently declared. Its automatic table
        // edge does not qualify any other constraint or ordinary index.
        for (constraint_name, kind) in table
            .unique
            .keys()
            .map(|name| (name.raw(), "u"))
            .chain(table.foreign_keys.keys().map(|name| (name.raw(), "f")))
            .chain(
                table
                    .primary_key
                    .as_ref()
                    .and_then(|key| key.name.as_ref().map(pbps_model::ObjectLocalName::raw))
                    .map(|name| (name, "p")),
            )
        {
            let found = capture
                .inputs
                .keys()
                .filter(|object| {
                    object.class == "pg_constraint"
                        && object.name.len() == 1
                        && object.name[0] == constraint_name
                        && object.signature.get(1) == Some(&table_id)
                })
                .cloned()
                .collect::<Vec<_>>();
            for object in found {
                direct(
                    capture,
                    &mut owned,
                    object,
                    "contype",
                    &[kind],
                    Surface::Table(name.clone()),
                )?;
            }
        }
        if table
            .primary_key
            .as_ref()
            .is_some_and(|key| key.name.is_none())
            && owned.get(&table_id) == Some(&table_owner)
        {
            // The declaration leaves the spelling to PostgreSQL (DEC-61).
            // Only the unique primary constraint of this qualified table and
            // its measured internal index edge can supply the missing root.
            let mut primary = None;
            for object in capture.inputs.keys().filter(|object| {
                object.class == "pg_constraint" && object.signature.get(1) == Some(&table_id)
            }) {
                if property(capture, object, "contype")? != Some("p") {
                    continue;
                }
                if primary.replace(object.clone()).is_some() {
                    return Err(Uncovered::object(
                        &table_id,
                        "declared unnamed primary key has multiple catalog roots",
                    ));
                }
            }
            let constraint = primary.ok_or_else(|| {
                Uncovered::object(&table_id, "declared unnamed primary key is absent")
            })?;
            let fail =
                || Uncovered::object(&constraint, "primary key index provenance is unreadable");
            let constraint_row = capture.inputs.get(&constraint).ok_or_else(fail)?;
            let parent: ObjectIdentity = serde_json::from_value(
                constraint_row
                    .properties
                    .get("conrelid")
                    .cloned()
                    .ok_or_else(fail)?,
            )
            .map_err(|_| fail())?;
            let index: ObjectIdentity = serde_json::from_value(
                constraint_row
                    .properties
                    .get("conindid")
                    .cloned()
                    .ok_or_else(fail)?,
            )
            .map_err(|_| fail())?;
            let index_row = capture.inputs.get(&index).ok_or_else(fail)?;
            let metadata = identity("pg_index", Vec::new(), vec![index.clone()]);
            let metadata_row = capture.inputs.get(&metadata).ok_or_else(fail)?;
            if parent != table_id
                || index.class != "pg_class"
                || !matches!(
                    index_row.properties.get("relkind").and_then(Value::as_str),
                    Some("i" | "I")
                )
                || metadata_row.properties.get("indrelid")
                    != Some(&serde_json::to_value(&table_id).map_err(|_| fail())?)
                || metadata_row.properties.get("indexrelid")
                    != Some(&serde_json::to_value(&index).map_err(|_| fail())?)
                || metadata_row.properties.get("indisprimary") != Some(&Value::Bool(true))
                || !capture.inputs.contains_key(&identity(
                    "pg_depend",
                    vec!["i".into()],
                    vec![index, constraint.clone()],
                ))
            {
                return Err(fail());
            }
            assign(&mut owned, constraint, table_owner)?;
        }
    }
    // A declared enum or domain is matched by its recorded UID, never by
    // whatever holds the spelling. Its array type goes with it below, by the
    // measured internal edge (#2407).
    for name in recorded.schema.types.keys() {
        if recorded_names.type_uid(name).is_none() {
            return Err(Uncovered::class(
                "recorded-uid",
                "declared type lacks its recorded UID",
            ));
        }
        let root = identity(
            "pg_type",
            vec![name.schema().to_owned(), name.name().to_owned()],
            Vec::new(),
        );
        direct(
            capture,
            &mut owned,
            root,
            "typtype",
            &["e", "d"],
            Surface::Type(name.clone()),
        )?;
    }
    for (id, module) in &recorded.schema.modules {
        match (id, module.kind) {
            (ModuleId::Named(name), ModuleKind::View) => {
                let root = relation(name);
                let surface = Surface::Module(id.clone());
                direct(
                    capture,
                    &mut owned,
                    root.clone(),
                    "relkind",
                    &["v"],
                    surface.clone(),
                )?;
                if owned.get(&root) == Some(&surface) {
                    // DROP/CREATE replaces the view's positive physical
                    // attributes too, including a column's old ACL. References
                    // and negative system attributes gain no mutation authority.
                    physical_attributes(capture, &mut owned, &root, &surface, false)?;
                }
            }
            (ModuleId::Routine(_), ModuleKind::Procedure | ModuleKind::Function) => {
                // A target DROP lookup is resolved in this snapshot. A
                // scratch-created identity is never authority for a target
                // overload with the same declared signature.
                let root = if let Some(signature) = recorded.dropped.get(id) {
                    capture.dropped().get(signature).and_then(Option::as_ref)
                } else {
                    recorded.routines.get(id)
                };
                if let Some(root) = root {
                    let expected = if module.kind == ModuleKind::Procedure {
                        "p"
                    } else {
                        "f"
                    };
                    direct(
                        capture,
                        &mut owned,
                        root.clone(),
                        "prokind",
                        &[expected],
                        Surface::Module(id.clone()),
                    )?;
                }
            }
            (ModuleId::Trigger { on, name }, ModuleKind::Trigger) => {
                let object = identity("pg_trigger", vec![name.clone()], vec![relation(on)]);
                if capture.inputs.contains_key(&object) {
                    assign(&mut owned, object, Surface::Module(id.clone()))?;
                }
            }
            _ => {
                return Err(Uncovered::class(
                    "managed-module",
                    "declared module identity and kind disagree",
                ));
            }
        }
    }

    // What the engine keeps on a partition for one of an ancestor's objects,
    // by the dependency that ties it to that partition.
    let on_partition: BTreeMap<_, _> = capture
        .inputs
        .keys()
        .filter(|id| id.class == "pg_depend" && id.name == ["S"])
        .filter_map(|id| match id.signature.as_slice() {
            [made, partition] => Some((made, partitions.get(partition)?)),
            _ => None,
        })
        .collect();
    // Only measured, kind-specific internal edges inherit root authority.
    // A normal reference never does, and automatic links need an independently
    // declared exact surface above. Repeated passes cover row type -> array.
    loop {
        let mut changed = false;
        for dependency in capture.inputs.keys().filter(|id| id.class == "pg_depend") {
            let ([kind], [made, maker]) =
                (dependency.name.as_slice(), dependency.signature.as_slice())
            else {
                continue;
            };
            if !matches!(kind.as_str(), "i" | "a" | "P")
                || owned.contains_key(made)
                || !capture.inputs.contains_key(made)
            {
                continue;
            }
            let Some(mut owner) = owned.get(maker).cloned() else {
                continue;
            };
            let allowed = if kind == "P" {
                // A partition's copy of a declared index, key, foreign key or
                // trigger is the partition's, whether the engine built it or
                // took one the table already had: `P` ties it to what it
                // copies, `S` to the partition (DEC-3075.1). Which index an
                // `ATTACH` takes is read from the engine, never predicted.
                match on_partition.get(made) {
                    Some(partition) => {
                        owner = (*partition).clone();
                        true
                    }
                    None => false,
                }
            } else if kind == "a" {
                // PostgreSQL 18's not-null constraint has an automatic edge
                // to the exact independently qualified column, including a
                // partition's inherited user column (DEC-1566.1), and a
                // declared `serial`'s sequence one
                // to the column it is declared on. Other automatic edges,
                // including ordinary indexes and triggers, never convey
                // ownership.
                (made.class == "pg_constraint"
                    && maker.class == "column"
                    && (matches!(owner, Surface::Column(_)) || inherited_columns.contains(maker))
                    && property(capture, made, "contype")? == Some("n")
                    && made.signature.get(1) == maker.signature.first())
                    || (serials.get(made) == Some(maker)
                        && matches!(owner, Surface::Column(_))
                        && property(capture, made, "relkind")? == Some("S"))
            } else {
                match (made.class.as_str(), maker.class.as_str(), &owner) {
                    (
                        "pg_type",
                        "pg_class" | "pg_type",
                        Surface::Table(_) | Surface::Module(ModuleId::Named(_)) | Surface::Type(_),
                    ) => true,
                    ("pg_rewrite", "pg_class", Surface::Module(ModuleId::Named(_))) => {
                        made.name.len() == 1
                            && made.name[0] == "_RETURN"
                            && made.signature.first() == Some(maker)
                    }
                    ("pg_class", "column", Surface::Column(_)) => {
                        property(capture, made, "relkind")? == Some("S")
                    }
                    ("pg_class", "pg_constraint", Surface::Table(_)) => {
                        matches!(property(capture, made, "relkind")?, Some("i" | "I"))
                    }
                    // A constraint's internal triggers, a foreign key's on its
                    // own and on the referenced table or the one a deferrable
                    // exclusion rechecks by, are identified by that constraint
                    // and go with its surface: the table's, or the exclusion's
                    // own index surface (#3127).
                    ("pg_trigger", "pg_constraint", Surface::Table(_) | Surface::Index { .. }) => {
                        made.signature.get(1) == Some(maker)
                    }
                    ("pg_attrdef", "column", Surface::Column(_)) => true,
                    // The copy of a foreign key that stands for one partition
                    // of the table it references, on the referencing table: it
                    // comes and goes with that partition (DEC-3075.1).
                    ("pg_constraint", "pg_constraint", Surface::Table(_)) => {
                        let referenced = capture
                            .inputs
                            .get(made)
                            .and_then(|input| input.properties.get("confrelid"))
                            .and_then(|value| {
                                serde_json::from_value::<ObjectIdentity>(value.clone()).ok()
                            });
                        match referenced.as_ref().and_then(|table| partitions.get(table)) {
                            Some(partition) => {
                                owner = partition.clone();
                                true
                            }
                            None => false,
                        }
                    }
                    _ => false,
                }
            };
            if allowed {
                // A generated relation (a key's index, an identity sequence)
                // has attribute rows that go with it, as a declared index's do,
                // and a sequence's system attributes as a declared table's do:
                // the closing read finds them under the name the target gave
                // the sequence, which the scratch's need not be (#616). An
                // index has none.
                if made.class == "pg_class" {
                    physical_attributes(capture, &mut owned, made, &owner, false)?;
                    physical_attributes(capture, &mut owned, made, &owner, true)?;
                }
                assign(&mut owned, made.clone(), owner)?;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Metadata rows describe their exact owned subject. A dependency row is
    // owned by its subject, not by the object it merely references.
    for object in capture.inputs.keys() {
        if owned.contains_key(object) {
            continue;
        }
        let subject = match object.class.as_str() {
            // Defaults and rewrite rules need their own independently proven
            // surface or measured internal edge above. Their containing
            // column/relation is insufficient authority.
            // A partitioned table's key, and a partition's place under its
            // parent, are its own: the partition's, not the parent's (#616).
            "pg_index" | "pg_sequence" | "pg_depend" | "pg_partitioned_table" | "pg_inherits" => {
                object.signature.first()
            }
            // An enum's labels are its own rows, and a domain's constraints
            // name it as their type (#2407).
            "pg_enum" => object.signature.first(),
            "pg_constraint" => object
                .signature
                .get(2)
                .filter(|domain| domain.class == "pg_type" && !domain.name.is_empty()),
            _ => None,
        };
        if let Some(owner) = subject
            .and_then(|subject| owned.get(subject))
            .filter(|owner| {
                !matches!(object.class.as_str(), "pg_enum" | "pg_constraint")
                    || matches!(owner, Surface::Type(_))
            })
            .cloned()
        {
            assign(&mut owned, object.clone(), owner)?;
        }
    }
    Ok(capture
        .inputs
        .keys()
        .map(|object| {
            (
                object.clone(),
                owned
                    .get(object)
                    .cloned()
                    .map_or(ObjectOwnership::Unqualified, ObjectOwnership::Surface),
            )
        })
        .collect())
}
