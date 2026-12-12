//! Catalog questions follow recorded identities, not a rename destination's occupant.

use pbps_model::{IdsFile, IdsIndex, ObjectName};

/// Asked once per declared table, so both files are indexed once
/// rather than scanned per question (#1870).
pub(super) struct Identity<'a> {
    project: IdsIndex<'a>,
    recorded: &'a IdsFile,
    recorded_names: IdsIndex<'a>,
}

pub(super) enum Table {
    /// This environment has recorded the identity under this physical name.
    Recorded(ObjectName),
    /// No recorded identity establishes whether this name exists yet.
    Unrecorded(ObjectName),
    /// Another recorded identity still occupies the name this declaration reuses.
    Future,
}

impl<'a> Identity<'a> {
    pub fn new(project: &'a IdsFile, recorded: &'a IdsFile) -> Self {
        Self {
            project: project.index(),
            recorded,
            recorded_names: recorded.index(),
        }
    }

    pub fn table(&self, declared: &ObjectName) -> Table {
        if let Some(recorded) = self
            .project
            .table_uid(declared)
            .and_then(|uid| self.recorded.tables.get(uid))
        {
            return Table::Recorded(recorded.clone());
        }
        if self.recorded_names.table_uid(declared).is_some() {
            Table::Future
        } else {
            Table::Unrecorded(declared.clone())
        }
    }
}
