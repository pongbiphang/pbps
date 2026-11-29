//! The module family: views, which SQLite changes by drop and create (#2950).
//! A trigger is read and compared (#3093); creating, changing or dropping one
//! is not built yet and refused by name.

use pbps_dialect::Released;
use pbps_model::{Module, ModuleChange, ModuleId, ModuleKind, TableName};

use super::{Sql, closed, qualified, statement};
use crate::validate::{self, not_built, unsupported};

pub(super) fn emit(change: &ModuleChange) -> Sql {
    match change {
        ModuleChange::CreateModule { id, module } if module.kind == ModuleKind::Trigger => {
            Err(trigger_change("creating", id))
        }
        ModuleChange::AlterModule { id, module } if module.kind == ModuleKind::Trigger => {
            Err(trigger_change("changing", id))
        }
        ModuleChange::CreateModule { id, module } => Ok(vec![create(id, module)?]),
        // Two statements: `CREATE OR REPLACE VIEW` is a syntax error. Between
        // them the name is free, which the first statement says it releases.
        ModuleChange::AlterModule { id, module } => {
            let create = create(id, module)?;
            Ok(vec![drop(id)?, create])
        }
        ModuleChange::DropModule { id, kind } => match kind {
            ModuleKind::View => Ok(vec![drop(id)?]),
            ModuleKind::Procedure => Err(unsupported("procedures")),
            ModuleKind::Function => Err(unsupported(
                "functions; application-defined functions live in the host process",
            )),
            ModuleKind::Trigger => Err(trigger_change("dropping", id)),
        },
    }
}

/// The refusal of a change to a trigger. A plan never reaches a statement with
/// one: nothing here would be right to run, and nothing is left to fail at
/// apply.
fn trigger_change(doing: &str, id: &ModuleId) -> pbps_dialect::DialectError {
    not_built(format!("{doing} the trigger `{}`", id.shown()))
}

fn name_of(id: &ModuleId) -> TableName {
    let name = id.object_name();
    TableName::new(name.schema, name.name)
}

fn create(
    id: &ModuleId,
    module: &Module,
) -> Result<pbps_dialect::Statement, pbps_dialect::DialectError> {
    // The declaration's own refusals: a kind SQLite lacks, a second statement,
    // a body that does not start like a query.
    if let Some(error) = validate::module(id, module).into_iter().next() {
        return Err(error);
    }
    let sql = [
        "CREATE VIEW ",
        &qualified(&name_of(id))?,
        " AS ",
        &closed(&module.definition),
    ]
    .concat();
    Ok(statement(sql))
}

fn drop(id: &ModuleId) -> Result<pbps_dialect::Statement, pbps_dialect::DialectError> {
    let sql = ["DROP VIEW ", &qualified(&name_of(id))?].concat();
    Ok(statement(sql).releasing(Released::Module(id.clone())))
}
