//! Exact inputs for the supported local PostgreSQL generated expressions.
use std::collections::BTreeSet;

use crate::Lexicon;
use pbps_model::module::{CodeToken, code_tokens};
use pbps_model::operation::{
    Address, Binding, BindingRead, Effects, Facet, Incarnation, Lifetime, NameKind, Named,
    OpeningBindings, Operation, OwnerError, Owners, Snapshot, Spelling, Version, column_key,
    expression_key, table_key,
};
use pbps_model::{
    Change, Column, ColumnChange, ColumnName, ColumnRef, Table, TableChange, TableName, Uid,
    ValueSource,
};

fn operands(lex: Lexicon, text: &str) -> Option<BTreeSet<ColumnName>> {
    // A masked literal or comment can hide syntax. Leave those forms to the
    // existing reader, along with calls, casts and qualified names.
    if lex.header(text) != text {
        return None;
    }
    let mut names = BTreeSet::new();
    let (mut depth, mut operand) = (0usize, true);
    for token in code_tokens(text, lex.quoted_identifiers, lex.identifier_continues) {
        match (operand, token) {
            (true, CodeToken::Open) => depth += 1,
            (false, CodeToken::Close) => depth = depth.checked_sub(1)?,
            (false, CodeToken::Arithmetic) => operand = true,
            (true, CodeToken::Integer) => operand = false,
            (true, CodeToken::Name(name, true)) => {
                names.insert(name.into());
                operand = false;
            }
            (true, CodeToken::Name(name, false)) => {
                let name = name.to_ascii_lowercase();
                if (lex.reserved)(&name) {
                    return None;
                }
                names.insert(name.into());
                operand = false;
            }
            _ => return None,
        }
    }
    (!operand && depth == 0).then_some(names)
}

fn expression(column: &Column) -> Option<&str> {
    if let ValueSource::Generated(generated) = &column.value_source {
        Some(&generated.expression)
    } else {
        None
    }
}

fn shape(uid: &Uid, incarnation: Incarnation) -> Version {
    Version {
        object: column_key(uid),
        facet: Facet::Shape,
        incarnation,
    }
}

fn definition(uid: &Uid, incarnation: Incarnation) -> Version {
    Version {
        object: expression_key(uid),
        facet: Facet::Definition,
        incarnation,
    }
}

fn own_uid(result: Result<Uid, OwnerError>) -> Result<Option<Uid>, OwnerError> {
    if matches!(result, Err(OwnerError::Unmanaged { .. })) {
        Ok(None)
    } else {
        result.map(Some)
    }
}

fn proved_inputs(
    lex: Lexicon,
    text: &str,
    table: &Table,
    mut owner: impl FnMut(&ColumnName) -> Result<Option<Uid>, OwnerError>,
) -> Result<Option<Vec<(ColumnName, Uid)>>, OwnerError> {
    let Some(names) = operands(lex, text) else {
        return Ok(None);
    };
    let mut out = Vec::new();
    for name in names {
        // Inherited child columns have no recorded owner and are not proved.
        let Some(column) = table.columns.get(&name) else {
            return Ok(None);
        };
        let Some(uid) = owner(&name)?.filter(|_| expression(column).is_none()) else {
            return Ok(None);
        };
        out.push((name, uid));
    }
    Ok(Some(out))
}

fn table_of<'a>(side: Snapshot<'a>, uid: &Uid) -> Option<(&'a ColumnRef, &'a Table)> {
    let address = side.ids.columns.get(uid)?;
    Some((address, side.schema.tables.get(&address.table)?))
}

fn column<'a>(side: Snapshot<'a>, uid: &Uid) -> Option<&'a Column> {
    let (address, table) = table_of(side, uid)?;
    table.columns.get(&address.name)
}

/// Whether a column keeps its type and collation through the plan.
fn kept(before: Snapshot<'_>, after: Snapshot<'_>, uid: &Uid) -> bool {
    column(before, uid)
        .zip(column(after, uid))
        .is_some_and(|(a, b)| a.ty == b.ty && a.collation == b.collation)
}

/// The columns a text reads, as far as this producer proves it: the
/// operands of a proved form, resolved to their owners. An unproved text
/// reads nothing here, and the producer binds nothing for it either.
fn read_by(
    lex: Lexicon,
    text: &str,
    owner: impl Fn(&ColumnName) -> Result<Option<Uid>, OwnerError>,
) -> Result<BTreeSet<Uid>, OwnerError> {
    let mut out = BTreeSet::new();
    for name in operands(lex, text).unwrap_or_default() {
        out.extend(owner(&name)?);
    }
    Ok(out)
}

/// Whether the producer leaves a consumer to the existing reader: its last
/// expression (the new one, or the opening one when the plan keeps it)
/// reads a column the plan retypes or drops.
///
/// PostgreSQL refuses to retype or drop a column a generated expression
/// still reads. DEC-1391.1 refuses each such plan by name at `plan --db`,
/// and the connected cycle check refuses the rest. Facts about the consumer
/// would refuse the same plans at offline `plan`, in other words: a binding
/// to a retyped input's new shape is a cycle that names columns by key, and
/// an opening binding held across the retype or drop is refused as held.
/// Until one judge explains every refusal (#3350), the producer states
/// nothing about such a consumer: no release, no binding, no opening read
/// (DEC-2993.14). A consumer whose last expression stops reading the column
/// keeps its facts, so its release still orders the retype or drop after
/// it. Both sides decide with this one rule, the step side from the
/// declarations and the opening side from the plan, and both read the last
/// expression by its final names, so they agree.
fn leaves(
    last: &BTreeSet<Uid>,
    retyped: impl Fn(&Uid) -> bool,
    dropped: impl Fn(&Uid) -> bool,
) -> bool {
    last.iter().any(|uid| retyped(uid) || dropped(uid))
}

pub fn generated_opening(
    lex: Lexicon,
    operations: &[Operation],
    before: Snapshot<'_>,
    owners: &dyn Owners,
) -> Result<OpeningBindings, OwnerError> {
    let tables: BTreeSet<_> = operations
        .iter()
        .filter_map(|op| {
            if let Change::Column(
                ColumnChange::DropColumn { uid, .. }
                | ColumnChange::AlterColumnExpression { uid, .. }
                | ColumnChange::AlterColumnType { uid, .. },
            ) = op.change()
            {
                before.ids.columns.get(uid).map(|column| &column.table)
            } else {
                None
            }
        })
        .collect();
    // The opening side sees the plan, not the declarations: a column is
    // retyped when a step changes its type or collation and dropped when a
    // step drops it, and a consumer's last expression is the text its
    // expression step installs, read by its final names.
    let retyped: BTreeSet<&Uid> = operations
        .iter()
        .filter_map(|op| {
            let Change::Column(ColumnChange::AlterColumnType {
                uid,
                from,
                to,
                from_collation,
                to_collation,
                ..
            }) = op.change()
            else {
                return None;
            };
            (from != to || from_collation != to_collation).then_some(uid)
        })
        .collect();
    let mut dropped = BTreeSet::new();
    let mut replaced = std::collections::BTreeMap::new();
    for op in operations {
        if let Change::Column(change) = op.change() {
            if let ColumnChange::DropColumn { uid, .. } = change {
                dropped.insert(uid);
            } else if let ColumnChange::AlterColumnExpression {
                uid, column, to, ..
            } = change
            {
                replaced.insert(uid, (&column.table, to.as_str()));
            }
        }
    }
    let mut result = OpeningBindings::new();
    for name in tables {
        let Some(table) = before.schema.tables.get(name) else {
            continue;
        };
        let owner =
            |column: &ColumnName| own_uid(owners.column(&name.column(column), Spelling::Base));
        for (name, column) in &table.columns {
            let Some(text) = expression(column) else {
                continue;
            };
            let Some(uid) = owner(name)? else {
                continue;
            };
            let last = if let Some((table, to)) = replaced.get(&uid) {
                read_by(lex, to, |column| {
                    own_uid(owners.column(&table.column(column), Spelling::Final))
                })?
            } else if dropped.contains(&uid) {
                BTreeSet::new()
            } else {
                read_by(lex, text, owner)?
            };
            if leaves(
                &last,
                |input| retyped.contains(input),
                |input| dropped.contains(input),
            ) {
                continue;
            }
            if let Some(inputs) = proved_inputs(lex, text, table, owner)? {
                let consumer = definition(&uid, Incarnation::Base);
                let bindings = inputs
                    .into_iter()
                    .map(|(_, uid)| Binding {
                        consumer: consumer.clone(),
                        input: shape(&uid, Incarnation::Base),
                    })
                    .collect();
                result.insert(consumer, Ok(BindingRead::Observed(bindings)));
            }
        }
    }
    Ok(result)
}

struct Install<'a> {
    before: Snapshot<'a>,
    after: Snapshot<'a>,
    owners: &'a dyn Owners,
    op: &'a Operation,
    lex: Lexicon,
}

impl Install<'_> {
    fn create(
        &self,
        fx: &mut Effects,
        uid: &Uid,
        address: &TableName,
        value: &Column,
    ) -> Result<(), OwnerError> {
        fx.lifetimes
            .push(Lifetime::Starts(shape(uid, Incarnation::Final)));
        // A complete-table placeholder reads no column and a later step installs Final.
        if let Some(text) = expression(value)
            && column(self.after, uid).and_then(expression) == Some(text)
        {
            self.bind(fx, uid, address, text)?;
        }
        Ok(())
    }

    fn bind(
        &self,
        fx: &mut Effects,
        uid: &Uid,
        address: &TableName,
        text: &str,
    ) -> Result<(), OwnerError> {
        let consumer = definition(uid, Incarnation::Final);
        let Some((column_id, table)) = table_of(self.after, uid) else {
            return Ok(());
        };
        let owners = self.op.input_owners(self.owners);
        let (name, scope) = if let at @ Spelling::Input(_) = self.op.origin().spelling() {
            (address, at)
        } else {
            (&column_id.table, Spelling::Final)
        };
        let owner = |column: &ColumnName| own_uid(owners.column(&name.column(column), scope));
        let Some(inputs) = proved_inputs(self.lex, text, table, owner)? else {
            return Ok(());
        };
        // See `leaves`: this covers a consumer the step creates, whose
        // inputs are read in the step's own spelling.
        let opening = |uid: &Uid| kept(self.before, self.after, uid);
        let fresh = |uid: &Uid| column(self.before, uid).is_none();
        if !inputs.iter().all(|(_, uid)| opening(uid) || fresh(uid)) {
            return Ok(());
        }
        // The definition starts only where its bindings are stated. An
        // unproved text binds nothing, and the complete-table recipe's
        // placeholder (`NULL::type`, a cast) is never proved, so a declared
        // text equal to it cannot start the definition twice: once at
        // `CREATE TABLE` and again at the `SET EXPRESSION` that follows.
        fx.lifetimes.push(Lifetime::Starts(consumer.clone()));
        for (_, uid) in inputs {
            let input = shape(
                &uid,
                if opening(&uid) {
                    Incarnation::Base
                } else {
                    Incarnation::Final
                },
            );
            fx.lifetimes.push(Lifetime::Binds(Binding {
                consumer: consumer.clone(),
                input,
            }));
        }
        Ok(())
    }
}

/// The column names a step's generated expression reads, for slot replay
/// (`Dialect::expression_reads`): each operand of a proved text, owned by the
/// step's own spelling. An expression the step installs inside its own
/// `CREATE TABLE` reads names the same statement makes, so it needs none.
pub fn name_reads(
    lex: Lexicon,
    op: &Operation,
    owners: &dyn Owners,
) -> Result<Vec<Named>, OwnerError> {
    let (table, text) =
        if let Change::Column(ColumnChange::AlterColumnExpression { column, to, .. }) = op.change()
        {
            (&column.table, to.as_str())
        } else if let Change::Column(ColumnChange::AddColumn { table, column, .. }) = op.change()
            && let Some(text) = expression(column)
        {
            (table, text)
        } else {
            return Ok(Vec::new());
        };
    let owners = op.input_owners(owners);
    if owners.address_qualified() {
        return Ok(Vec::new());
    }
    let scope = if let at @ Spelling::Input(_) = op.origin().spelling() {
        at
    } else {
        Spelling::Final
    };
    let mut out = Vec::new();
    for name in operands(lex, text).unwrap_or_default() {
        let Some(uid) = own_uid(owners.column(&table.column(&name), scope))? else {
            continue;
        };
        out.push(Named {
            holder: column_key(&uid),
            address: Address {
                kind: NameKind::Column,
                schema: table.schema.clone(),
                table: Some(table_key(&owners.table(table, scope)?)),
                name: name.into_raw(),
                signature: None,
            },
        });
    }
    Ok(out)
}

pub fn generated_effects(
    lex: Lexicon,
    fx: &mut Effects,
    op: &Operation,
    owners: &dyn Owners,
    before: Snapshot<'_>,
    after: Snapshot<'_>,
) -> Result<(), OwnerError> {
    use ColumnChange::{AddColumn, AlterColumnExpression, AlterColumnType, DropColumn};
    use Incarnation::{Base, Final};
    use Lifetime::{Ends, Starts};
    if owners.address_qualified() {
        return Ok(());
    }
    let install = Install {
        before,
        after,
        owners,
        op,
        lex,
    };
    let has_reader = |table: &Table| {
        table
            .columns
            .values()
            .any(|column| expression(column).is_some())
    };
    if let Change::Table(TableChange::CreateTable { name, table, .. }) = op.change()
        && table.partition_of.is_none()
        && after.schema.tables.get(name).is_some_and(has_reader)
    {
        for (column, value) in &table.columns {
            if let Some(uid) = own_uid(owners.column(&name.column(column), Spelling::Final))? {
                install.create(fx, &uid, name, value)?;
            }
        }
    } else if let Change::Column(step) = op.change()
        && let Some(uid) = if let AddColumn { uid, .. }
        | AlterColumnExpression { uid, .. }
        | AlterColumnType { uid, .. }
        | DropColumn { uid, .. } = step
        {
            Some(uid)
        } else {
            None
        }
        && [before, after]
            .into_iter()
            .any(|side| table_of(side, uid).is_some_and(|(_, table)| has_reader(table)))
    {
        if let AddColumn { table, column, .. } = step {
            install.create(fx, uid, table, column)?;
        } else if let AlterColumnExpression {
            column: address,
            to,
            ..
        } = step
        {
            let last = read_by(lex, to, |column| {
                own_uid(owners.column(&address.table.column(column), Spelling::Final))
            })?;
            let exists = |side: Snapshot<'_>, input: &Uid| column(side, input).is_some();
            if leaves(
                &last,
                |input| {
                    exists(before, input) && exists(after, input) && !kept(before, after, input)
                },
                |input| exists(before, input) && !exists(after, input),
            ) {
                return Ok(());
            }
            if column(before, uid).and_then(expression).is_some() {
                fx.lifetimes.push(Ends(definition(uid, Base)));
            }
            install.bind(fx, uid, &address.table, to)?;
        } else if let Some(before) = column(before, uid) {
            if matches!(step, DropColumn { .. }) {
                fx.lifetimes.push(Ends(shape(uid, Base)));
                if expression(before).is_some() {
                    fx.lifetimes.push(Ends(definition(uid, Base)));
                }
            } else if matches!(step, AlterColumnType { from, to, from_collation, to_collation, .. }
                if from != to || from_collation != to_collation)
            {
                fx.lifetimes
                    .extend([Ends(shape(uid, Base)), Starts(shape(uid, Final))]);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_operands_of_complete_local_expressions_are_proved() {
        let lex = Lexicon::ANSI;
        assert_eq!(
            operands(lex, "((INPUT + 2) * \"Mixed \"\" Name\")"),
            Some(["input".into(), "Mixed \" Name".into()].into())
        );
        assert_eq!(operands(lex, "(2 + 4)"), Some(BTreeSet::new()));
        for text in [
            "input()",
            "app.input()",
            "'input'",
            "input::int",
            "input + other.field",
            "input /*",
            "input +",
            "\"unterminated",
            "input + 1.5",
        ] {
            assert_eq!(operands(lex, text), None, "{text}");
        }
    }

    #[test]
    fn a_partition_column_without_a_recorded_owner_cannot_supply_an_input() {
        let mut child = Table::default();
        child
            .columns
            .insert("inherited".into(), Column::new("int".parse().unwrap()));
        assert_eq!(
            proved_inputs(Lexicon::ANSI, "inherited + 1", &child, |_| Ok(None)).unwrap(),
            None
        );
    }
}
