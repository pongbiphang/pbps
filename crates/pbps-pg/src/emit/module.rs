//! Emits the module family of changes (DEC-2790.4).

// The moved arms use the parent emitter's private helpers, which stay there.
use super::*;

pub(super) fn emit(pg: &Postgres, module: &ModuleChange) -> Sql {
    match module {
        // A module edit is a rebuild unless a connected plan proved this one
        // may be replaced: which edits `CREATE OR REPLACE` can express, and
        // what it silently leaves stale, is decided by text §8.2 forbids
        // parsing, so a scratch and the catalog answer it (ADR-0009 §3).
        ModuleChange::CreateModule { id, module } => Ok(vec![create_module(pg, id, module)?]),
        // Two statements, not one, so that the plan a human approves says
        // `DROP` where a `DROP` will run. Everything the catalog attached to
        // the old object goes with it, and carrying that across is the
        // connected plan's obligation, not the emitter's: only a connection can
        // see an ACL, an owner or a `reloptions` (ADR-0009 §3).
        ModuleChange::AlterModule {
            id,
            module,
            edit,
            restate,
        } => match edit {
            ModuleEdit::Rebuild => Ok(vec![
                drop_module(pg, id, module.kind)?,
                create_module(pg, id, module)?,
            ]),
            ModuleEdit::Replace => Ok(vec![replace_routine(pg, id, module, restate)?]),
        },
        ModuleChange::DropModule { id, kind } => Ok(vec![drop_module(pg, id, *kind)?]),
    }
}
