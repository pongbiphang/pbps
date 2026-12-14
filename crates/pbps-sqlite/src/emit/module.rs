//! The module family: views and triggers, which SQLite changes by drop and
//! create (#2950, #3093).

use pbps_dialect::Released;
use pbps_model::{Module, ModuleChange, ModuleId, ModuleKind, TableName};

use super::{Sql, closed, qualified, statement};
use crate::lexis;
use crate::validate::{self, unsupported};

pub(super) fn emit(change: &ModuleChange) -> Sql {
    match change {
        ModuleChange::CreateModule { id, module } => Ok(vec![create(id, module)?]),
        // Two statements: neither `CREATE OR REPLACE VIEW` nor the same for a
        // trigger is SQL SQLite knows. Between them the name is free, which the
        // first statement says it releases, and the plan's transaction holds
        // both, so no write runs without the trigger.
        ModuleChange::AlterModule { id, module, .. } => {
            let create = create(id, module)?;
            Ok(vec![drop(id, module.kind)?, create])
        }
        ModuleChange::DropModule { id, kind } => Ok(vec![drop(id, *kind)?]),
    }
}

fn name_of(id: &ModuleId) -> TableName {
    let name = id.object_name();
    TableName::new(name.schema, name.name)
}

pub(crate) fn create(
    id: &ModuleId,
    module: &Module,
) -> Result<pbps_dialect::Statement, pbps_dialect::DialectError> {
    // The declaration's own refusals: a kind SQLite lacks, a second statement,
    // a body that does not start like a query, a trigger that does not end at
    // its `END`.
    if let Some(error) = validate::module(id, module).into_iter().next() {
        return Err(error);
    }
    let name = qualified(&name_of(id))?;
    let sql = if module.kind == ModuleKind::Trigger {
        // The definition is everything after the name, the table among it, and
        // ends at its `END` (validated above), so nothing of it can take the
        // terminator into a comment. The engine stores it as written after the
        // name, without the schema (measured, DEC-3093.1).
        let definition = module.definition.trim_matches(lexis::is_space);
        ["CREATE TRIGGER ", &name, " ", definition].concat()
    } else {
        ["CREATE VIEW ", &name, " AS ", &closed(&module.definition)].concat()
    };
    Ok(statement(sql))
}

fn drop(
    id: &ModuleId,
    kind: ModuleKind,
) -> Result<pbps_dialect::Statement, pbps_dialect::DialectError> {
    let verb = match kind {
        ModuleKind::View => "DROP VIEW ",
        ModuleKind::Trigger => "DROP TRIGGER ",
        ModuleKind::Procedure => return Err(unsupported("procedures")),
        ModuleKind::Function => {
            return Err(unsupported(
                "functions; application-defined functions live in the host process",
            ));
        }
    };
    let sql = [verb, &qualified(&name_of(id))?].concat();
    Ok(statement(sql).releasing(Released::Module(id.clone())))
}
