//! The pins of the operators a plan's exclusion constraints name (DEC-2447.14, #2448 C1b).
//!
//! E's route for a type and G2's for a class, run for an operator through the kernel in
//! [`crate::provider`]: seal at plan, check before every statement, a placeholder for an
//! operator of a package the plan itself brings and the proof of it after the rehearsal.
//! What is an operator's own is how one is read ([`crate::operator_read`]) and where a plan
//! names one: a key's `operator:` of an exclusion constraint, which the engine writes
//! `OPERATOR(schema.symbol)`. An operator of `pg_catalog` is the engine's and needs no pin.

use std::collections::BTreeSet;

use pbps_db::{Conn, DbError};
use pbps_model::ConstraintChange;
use pbps_model::IndexChange;
use pbps_model::TableChange;
use pbps_model::{
    Change, ChangeSet, ProviderKind, ProviderMember, ProviderPin, Schema, Table, TypeProvider,
};

use crate::operator_read::{self, Operator, OperatorRead, Wanted};
use crate::pins::Within;
use crate::provider::{self, Noun, PinKind};

/// The words of a refusal about an operator.
pub const OPERATOR: Noun = Noun {
    object: "operator",
    consumer: "an exclusion constraint",
};

/// One place a package's operator is named, and what holds the key.
#[derive(Debug, Clone)]
pub struct Use {
    pub wanted: Wanted,
    pub holder: String,
}

/// The package operators a table's exclusion constraints name.
pub(crate) fn uses_in_table(name: &pbps_model::TableName, table: &Table, out: &mut Vec<Use>) {
    for (constraint, x) in &table.exclude {
        for key in &x.keys {
            let Some(schema) = key.operator.schema() else {
                continue;
            };
            out.push(Use {
                wanted: Wanted {
                    schema: schema.to_owned(),
                    symbol: key.operator.as_symbol().to_owned(),
                },
                holder: format!(
                    "exclusion constraint `{}` on `{}`",
                    constraint.shown(),
                    name.shown()
                ),
            });
        }
    }
}

pub(crate) fn uses(schemas: &[&Schema]) -> Vec<Use> {
    let mut out = Vec::new();
    if let Some(desired) = schemas.last() {
        for (name, table) in &desired.tables {
            uses_in_table(name, table, &mut out);
        }
    }
    out
}

/// The operators the changes of a plan name, which a sealed plan must carry a pin for.
// Only these two changes carry an exclusion, or a table with exclusions.
#[allow(clippy::wildcard_enum_match_arm)]
fn named_by(changes: &ChangeSet) -> Vec<Use> {
    let mut out = Vec::new();
    for planned in &changes.changes {
        match &planned.change {
            Change::Constraint(ConstraintChange::SetExclusion {
                table,
                name,
                to: Some(x),
                ..
            }) => {
                let mut one = Table::default();
                one.exclude.insert(name.clone(), (**x).clone());
                uses_in_table(table, &one, &mut out);
            }
            Change::Table(TableChange::CreateTable { name, table, .. }) => {
                uses_in_table(name, table, &mut out)
            }
            // A parent's exclusion, built through the rebuild recipe (DEC-2448.7).
            Change::Index(IndexChange::BuildPartitionedIndex(build)) => {
                if let pbps_model::PartitionIndexDefinition::Exclusion(x) = &build.definition {
                    let mut one = Table::default();
                    one.exclude.insert(build.name.clone(), x.clone());
                    uses_in_table(&build.parent.name, &one, &mut out);
                }
            }
            _ => {}
        }
    }
    out
}

/// A refusal about an operator, with the first constraint that names it.
fn held_by(uses: &[Use], operator: &Wanted, why: String) -> String {
    match uses.iter().find(|u| &u.wanted == operator) {
        Some(used) => format!("{why} (named by {})", used.holder),
        None => why,
    }
}

/// The kind of pin an operator is, for the kernel in [`crate::provider`].
pub(crate) struct OperatorPins;

impl PinKind for OperatorPins {
    type Wanted = Wanted;
    type Item = Operator;
    type Read = OperatorRead;
    type Use = Use;
    const NOUN: Noun = OPERATOR;
    const KIND: ProviderKind = ProviderKind::Operator;

    fn uses(schemas: &[&Schema]) -> Vec<Use> {
        uses(schemas)
    }
    fn used(used: &Use) -> &Wanted {
        &used.wanted
    }
    fn named_by(changes: &ChangeSet) -> BTreeSet<Wanted> {
        named_by(changes).into_iter().map(|u| u.wanted).collect()
    }
    fn adding(changes: &ChangeSet) -> Vec<Use> {
        named_by(changes)
    }
    async fn read(conn: &mut Conn, within: Within, wanted: &[Wanted]) -> Vec<OperatorRead> {
        operator_read::read(conn, within, wanted).await
    }
    fn present(read: &OperatorRead) -> Option<&Operator> {
        match read {
            OperatorRead::Present(op) => Some(op),
            OperatorRead::Absent | OperatorRead::Unreadable(_) => None,
        }
    }
    fn is_absent(read: &OperatorRead) -> bool {
        matches!(read, OperatorRead::Absent)
    }
    fn refusal(read: &OperatorRead, wanted: &Wanted) -> Option<String> {
        read.refusal(wanted)
    }
    fn item_wanted(op: &Operator) -> &Wanted {
        &op.wanted
    }
    fn extension(op: &Operator) -> Option<&(String, String)> {
        op.extension.as_ref()
    }
    /// Holding the oldest overload, which is what a symbol no constraint uses is held by.
    fn pin(op: &Operator) -> ProviderPin {
        ProviderPin {
            kind: ProviderKind::Operator,
            schema: op.wanted.schema.clone(),
            name: op.wanted.symbol.clone(),
            method: String::new(),
            oid: op.overloads.first().copied().unwrap_or_default(),
            digest: op.digest.clone(),
            planned: false,
            provider: op
                .extension
                .as_ref()
                .map(|(extension, version)| TypeProvider {
                    extension: extension.clone(),
                    version: version.clone(),
                    moved_to: None,
                }),
        }
    }
    async fn pins(conn: &mut Conn, op: &Operator) -> Result<Vec<ProviderPin>, DbError> {
        Ok(held(op, &operator_read::used(conn, &op.wanted).await?))
    }
    /// The overload the sealed pin holds, while the symbol still has it; another's OID,
    /// which the comparison refuses, once it does not. Not which overload is oldest: an
    /// update may drop one nothing uses.
    fn read_again(op: &Operator, sealed: &ProviderPin) -> ProviderPin {
        let held = Self::pin(op);
        ProviderPin {
            oid: if op.overloads.contains(&sealed.oid) {
                sealed.oid
            } else {
                held.oid
            },
            ..held
        }
    }
    fn placeholder(wanted: &Wanted, provider: TypeProvider) -> ProviderPin {
        ProviderPin {
            kind: ProviderKind::Operator,
            schema: wanted.schema.clone(),
            name: wanted.symbol.clone(),
            method: String::new(),
            oid: 0,
            digest: String::new(),
            planned: true,
            provider: Some(provider),
        }
    }
    fn wanted_of(pin: &ProviderPin) -> Wanted {
        Wanted {
            schema: pin.schema.clone(),
            symbol: pin.name.clone(),
        }
    }
    fn in_schema(wanted: &Wanted, schema: &str) -> Wanted {
        Wanted {
            schema: schema.to_owned(),
            ..wanted.clone()
        }
    }
    fn qualified(wanted: &Wanted) -> (&str, &str) {
        (&wanted.schema, &wanted.symbol)
    }
    fn held_by(uses: &[Use], wanted: &Wanted, why: String) -> String {
        held_by(uses, wanted, why)
    }
    /// The manifest lists an operator with its operand types, which the pin does not hold, so
    /// any overload of the name stands in.
    fn is_member(pin: &ProviderPin, member: &ProviderMember) -> bool {
        member.class == "operator" && member.names == [pin.schema.clone(), pin.name.clone()]
    }
}

/// One pin for each overload a constraint uses, since a plan names a symbol and what stands
/// on it is an overload; the oldest when none is used (DEC-2447.15).
fn held(op: &Operator, used: &[i64]) -> Vec<ProviderPin> {
    if used.is_empty() {
        return vec![OperatorPins::pin(op)];
    }
    let pin = |&oid| ProviderPin {
        oid,
        ..OperatorPins::pin(op)
    };
    used.iter().map(pin).collect()
}

/// Reads and checks every package operator the desired schema names; one missing from the
/// target in the schema of exactly one declared package is that package's placeholder
/// (DEC-2447.12).
pub(crate) async fn seal(
    conn: &mut Conn,
    schemas: &[&Schema],
    changes: Option<&ChangeSet>,
) -> Result<Vec<ProviderPin>, DbError> {
    provider::seal_kind::<OperatorPins>(conn, schemas, changes).await
}

/// The proof after the rehearsal for each placeholder: the package the plan creates, or
/// moves and updates, must list an operator of exactly that schema and symbol among its
/// sealed members.
pub fn proof(
    pins: &[ProviderPin],
    created: &[pbps_model::ExtensionPin],
    changed: &[pbps_model::ExtensionChangePin],
) -> Result<(), String> {
    provider::proof_kind::<OperatorPins>(pins, created, changed)
}

/// Refuses a sealed plan whose operators are not what it was sealed over: one the plan names
/// with no pin, an operator that is gone, or one that changed.
pub async fn check(
    conn: &mut Conn,
    within: Within,
    expected: &[ProviderPin],
    changes: &ChangeSet,
) -> Result<(), DbError> {
    provider::check_kind::<OperatorPins>(conn, within, expected, changes).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::ConstraintChange;
    use pbps_model::TableChange;
    use pbps_model::{ExclusionConstraint, ExclusionKey, ExclusionTiming, IndexColumn, IndexKey};

    fn exclusion(operators: &[Option<&str>]) -> ExclusionConstraint {
        ExclusionConstraint {
            method: pbps_model::IndexMethod::Gist,
            keys: operators
                .iter()
                .map(|schema| ExclusionKey {
                    key: IndexColumn {
                        key: IndexKey::Column("body".into()),
                        descending: false,
                        opclass: None,
                        collation: None,
                        opclass_parameters: Default::default(),
                    },
                    operator: match schema {
                        Some(s) => pbps_model::OperatorRef::in_schema(s, "%").unwrap(),
                        None => pbps_model::OperatorRef::symbol("=").unwrap(),
                    },
                })
                .collect(),
            include: vec![],
            filter: None,
            storage_parameters: Default::default(),
            timing: ExclusionTiming::Immediate,
        }
    }

    /// Only a package's operator is named for a pin: the engine's own `pg_catalog` operator
    /// is not, a new constraint and a new table both name theirs, and a change that drops one
    /// names none.
    #[test]
    fn a_plan_names_the_package_operators_of_a_new_exclusion_and_never_the_engines() {
        let table = pbps_model::TableName::new("app", "docs");
        let set = |from, to| {
            Change::Constraint(ConstraintChange::SetExclusion {
                table: table.clone(),
                name: "no_dup".into(),
                from,
                to,
                rehearsal: None,
            })
        };
        let planned = |c| ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(c)],
        };
        let named = |c| {
            OperatorPins::named_by(&planned(c))
                .into_iter()
                .map(|w| format!("{}.{}", w.schema, w.symbol))
                .collect::<Vec<_>>()
        };
        let both = exclusion(&[Some("ext"), None]);
        assert_eq!(named(set(None, Some(Box::new(both.clone())))), ["ext.%"]);
        assert!(named(set(None, Some(Box::new(exclusion(&[None]))))).is_empty());
        assert!(named(set(Some(Box::new(both.clone())), None)).is_empty());
        // A parent's exclusion built by a rebuild's recipe names its operators as an added one
        // does (DEC-2448.7); a recipe of another kind names none.
        let relation = |uid: &str, name: &str| pbps_model::RebuildRelation {
            uid: uid.parse().unwrap(),
            name: name.parse().unwrap(),
        };
        let recipe = |definition| {
            Change::Index(IndexChange::BuildPartitionedIndex(Box::new(
                pbps_model::BuildPartitionedIndex {
                    parent: relation("t_000001", "app.docs"),
                    name: "no_dup".into(),
                    definition,
                    clones: vec![pbps_model::PartitionIndexClone {
                        leaf: relation("t_000002", "app.docs_1"),
                        name: "docs_1_excl".into(),
                    }],
                },
            )))
        };
        assert_eq!(
            named(recipe(pbps_model::PartitionIndexDefinition::Exclusion(
                both.clone()
            ))),
            ["ext.%"]
        );
        assert!(
            named(recipe(pbps_model::PartitionIndexDefinition::Unique(
                pbps_model::UniqueConstraint {
                    columns: vec!["k".into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                }
            )))
            .is_empty()
        );
        let mut created = Table::default();
        created.exclude.insert("no_dup".into(), both);
        assert_eq!(
            named(Change::Table(TableChange::CreateTable {
                uid: "t_000001".parse().unwrap(),
                name: table,
                table: Box::new(created),
                beside_default: None,
                moves_at_most: None,
            })),
            ["ext.%"]
        );
    }

    /// A plan pins each overload a constraint uses, and the oldest when none is used. After
    /// the package's update, an overload the symbol lost is nothing to a pin that does not
    /// hold it, and refuses the one that does, though every digest is the update's to change.
    #[test]
    fn an_update_may_take_only_an_overload_no_constraint_uses() {
        let wanted = Wanted {
            schema: "ext".into(),
            symbol: "%".into(),
        };
        let read = |version: &str, overloads: &[i64], digest: &str| {
            OperatorRead::Present(Box::new(Operator {
                wanted: wanted.clone(),
                overloads: overloads.iter().copied().collect(),
                extension: Some(("alpha".into(), version.into())),
                mixed: false,
                digest: digest.into(),
            }))
        };
        let sealed = |used: &[i64]| {
            held(
                OperatorPins::present(&read("1.0", &[1, 2, 3], "a")).unwrap(),
                used,
            )
        };
        let oids = |pins: &[ProviderPin]| pins.iter().map(|p| p.oid).collect::<Vec<_>>();
        assert_eq!(oids(&sealed(&[])), [1]);
        let pins = sealed(&[2, 3]);
        assert_eq!(oids(&pins), [2, 3]);

        let definition = |version: &str| pbps_model::Extension {
            schema: "ext".into(),
            version: version.into(),
        };
        let update = ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(Change::Extension(
                pbps_model::ExtensionChange::UpdateExtension {
                    uid: "e_aaaaaa".parse().unwrap(),
                    name: "alpha".into(),
                    from: definition("1.0"),
                    to: definition("1.1"),
                    requires: Default::default(),
                    releases: Default::default(),
                },
            ))],
        };
        let judged = |pins: &[ProviderPin], now: OperatorRead, changes: &ChangeSet| {
            provider::judge::<OperatorPins>(
                &pins.iter().collect::<Vec<_>>(),
                &std::collections::BTreeMap::from([(wanted.clone(), now)]),
                changes,
            )
            .is_ok()
        };
        let none = ChangeSet::default();
        assert!(judged(&pins, read("1.0", &[1, 2, 3], "a"), &none));
        // Before the update the digest is compared, over every overload.
        assert!(!judged(&pins, read("1.0", &[2, 3], "b"), &update));
        // After it: the unused oldest is gone, and one is new.
        assert!(judged(&pins, read("1.1", &[2, 3, 9], "b"), &update));
        // Either used one gone, replaced or not, is refused.
        assert!(!judged(&pins, read("1.1", &[1, 3, 9], "b"), &update));
        assert!(!judged(&pins, read("1.1", &[1, 2, 9], "b"), &update));
        // With none used, the oldest is what is held.
        assert!(judged(&sealed(&[]), read("1.1", &[1, 9], "b"), &update));
        assert!(!judged(&sealed(&[]), read("1.1", &[2, 3], "b"), &update));
    }

    /// The review before a plan keeps no pin, so it asks about no constraint: a role that
    /// may not read `pg_constraint` passes the review and not the seal. Revoking that read
    /// in a database of the test's own stands in for watching the statements.
    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; PBPS_TEST_PG_DB"]
    async fn only_a_seal_asks_which_overloads_a_constraint_uses() {
        let base = std::env::var("PBPS_TEST_PG_DB").expect("live PostgreSQL fixture setting");
        let open = async |settings: &str| {
            pbps_db::Conn::connect(pbps_db::Driver::Postgres, settings)
                .await
                .unwrap()
        };
        let mut admin = open(&base).await;
        let name = format!(
            "pbps_ext2447_seal_{}",
            crate::catalog::probe_token().replace('-', "_")
        );
        admin
            .execute(&format!("CREATE DATABASE {name} TEMPLATE template0"))
            .await
            .unwrap();
        admin
            .execute(&format!("CREATE ROLE {name} LOGIN PASSWORD 'priv'"))
            .await
            .unwrap();
        let mut owner = open(&format!("{base} dbname={name}")).await;
        for sql in [
            "CREATE SCHEMA ext".to_owned(),
            "CREATE EXTENSION pg_trgm SCHEMA ext VERSION '1.6'".to_owned(),
            format!("GRANT USAGE ON SCHEMA ext TO {name}"),
            "REVOKE SELECT ON pg_catalog.pg_constraint FROM PUBLIC".to_owned(),
        ] {
            owner.execute(&sql).await.unwrap();
        }
        let words: Vec<_> = base
            .split_whitespace()
            .filter(|w| !w.starts_with("user=") && !w.starts_with("password="))
            .collect();
        let settings = format!(
            "{} user={name} password=priv dbname={name}",
            words.join(" ")
        );
        let mut reader = open(&settings).await;

        let mut table = Table::default();
        table
            .exclude
            .insert("no_dup".into(), exclusion(&[Some("ext")]));
        let mut desired = Schema::default();
        desired.tables.insert("app.docs".parse().unwrap(), table);
        desired.extensions.insert(
            "pg_trgm".into(),
            pbps_model::Extension {
                schema: "ext".into(),
                version: "1.6".into(),
            },
        );
        let none = ChangeSet::default();
        crate::class_pins::review(&mut reader, &[&desired])
            .await
            .unwrap();
        let refused = crate::class_pins::seal(&mut reader, &[&desired], &none)
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains("pg_constraint"), "{refused}");
        let sealed = crate::class_pins::seal(&mut owner, &[&desired], &none).await;
        assert_eq!(sealed.unwrap().len(), 1);

        drop((reader, owner));
        for sql in [
            format!("DROP DATABASE {name} WITH (FORCE)"),
            format!("DROP ROLE {name}"),
        ] {
            admin.execute(&sql).await.unwrap();
        }
    }

    /// A placeholder is proved only by an operator of that schema and symbol among the
    /// package's sealed members, whatever its operand types; a class, or another schema's
    /// operator of the same symbol, does not stand in.
    #[test]
    fn a_placeholder_is_proved_by_a_member_operator_of_that_schema_and_symbol_only() {
        let pin = OperatorPins::placeholder(
            &Wanted {
                schema: "ext".into(),
                symbol: "%".into(),
            },
            TypeProvider {
                extension: "pg_trgm".into(),
                version: "1.6".into(),
                moved_to: None,
            },
        );
        let member = |class: &str, schema: &str, args: &[&str]| ProviderMember {
            class: class.into(),
            names: vec![schema.into(), "%".into()],
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        };
        let created = |members: Vec<ProviderMember>| {
            vec![pbps_model::ExtensionPin {
                uid: "e_000001".parse().unwrap(),
                name: "pg_trgm".into(),
                definition: pbps_model::Extension {
                    schema: "ext".into(),
                    version: "1.6".into(),
                },
                manifest: pbps_model::ExtensionProvider {
                    definition: pbps_model::Extension {
                        schema: "ext".into(),
                        version: "1.6".into(),
                    },
                    requires: Default::default(),
                    members: members.into_iter().collect(),
                },
            }]
        };
        let proved = |members| proof(std::slice::from_ref(&pin), &created(members), &[]);
        // Any overload of the symbol stands in, whatever its operand types.
        proved(vec![member("operator", "ext", &["text", "text"])]).unwrap();
        proved(vec![
            member("operator", "ext", &["text", "text"]),
            member("operator", "ext", &["citext", "citext"]),
        ])
        .unwrap();
        // Negatives: another schema's operator, a member of another class, and no member.
        assert!(proved(vec![member("operator", "other", &["text", "text"])]).is_err());
        assert!(proved(vec![member("operator class", "ext", &[])]).is_err());
        assert!(proved(vec![]).is_err());
        // And a package the plan neither creates nor changes proves nothing.
        assert!(proof(std::slice::from_ref(&pin), &[], &[]).is_err());
    }
}
