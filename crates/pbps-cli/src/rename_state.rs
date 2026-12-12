//! Which form a rename is, decided once (#3325 part a1b).
//!
//! A rename given by command meets the declarations in one of a few states, and
//! each state has one answer: carry the names ([`Form::Command`], the command
//! renames the declaration's own key itself; [`Form::EditedFirst`], the user did),
//! leave it to the identity resolver ([`Form::Resolver`]), or refuse with a typed
//! reason ([`Why`]). Deciding it in [`decide`], from four facts about the old and
//! the new name, is what keeps a tenth state from becoming a tenth `if` somewhere
//! else: a message is made from the reason and the subject, never decided in place.
//!
//! The declarations are only read here. A refusal writes nothing, not even the
//! intent or identity files, because nothing past this point has run.

use std::collections::BTreeMap;
use std::path::PathBuf;

use pbps_dialect::Dialect;
use pbps_load::LoadedFile;
use pbps_model::{ColumnName, IdsFile, Intent, RoleName, Schema, Table, TableName};

use crate::rename_files::Renamed;
use crate::{FmtInput, output};

/// What a rename given by command turns out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    /// The old name is declared and the new one is not: the command renames the
    /// declaration's own key, then carries the names the way the edited form does.
    Command,
    /// The user changed the key first: only the names that still say the old one
    /// are carried.
    EditedFirst,
    /// Neither form: the identity resolver says what it always said, and a rename
    /// that is not a column, table or role stays as it was.
    Resolver,
}

/// Why a rename is refused. Each has an id and one message, made by [`finding`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    SameName,
    NewName,
    Partition,
    NewExists,
    BothDeclared,
    NeitherDeclared,
    NotRecorded,
    AlreadyRecorded,
    Unknown,
}

impl Why {
    fn id(self) -> &'static str {
        match self {
            Self::SameName => "rename.same-name",
            Self::NewName => "rename.new-name",
            Self::Partition => "rename.partition",
            Self::NewExists => "rename.new-exists",
            Self::BothDeclared => "rename.both-declared",
            Self::NeitherDeclared => "rename.neither-declared",
            Self::NotRecorded => "rename.not-recorded",
            Self::AlreadyRecorded => "rename.already-recorded",
            Self::Unknown => "rename.unknown",
        }
    }
}

/// What is known about one rename: the old and the new name, each declared in
/// the files as they stand and recorded in the identity files, and the shape of
/// the two names.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Facts {
    pub old_declared: bool,
    pub new_declared: bool,
    pub old_recorded: bool,
    pub new_recorded: bool,
    pub same_name: bool,
    pub new_name_ok: bool,
    /// The old name is a partition's, which pbps can create and not change.
    pub old_is_partition: bool,
}

/// The one place a state becomes an answer.
///
/// Every combination of the four facts that is not named keeps what the identity
/// resolver says about it: those are states with a wording of their own already,
/// or none a command can reach.
pub(crate) fn decide(facts: Facts) -> Result<Form, Why> {
    if facts.same_name {
        return Err(Why::SameName);
    }
    if !facts.new_name_ok {
        return Err(Why::NewName);
    }
    match (
        facts.old_declared,
        facts.new_declared,
        facts.old_recorded,
        facts.new_recorded,
    ) {
        // A new name recorded and no longer declared: its declaration was deleted
        // by hand without a `drop`. The resolver refuses once the key is changed
        // (it knows the other owner), before anything is written; the test
        // `a_new_name_recorded_for_a_deleted_declaration_is_refused_before_any_write`
        // pins both.
        (true, false, true, _) if facts.old_is_partition => Err(Why::Partition),
        (true, false, true, _) => Ok(Form::Command),
        (false, true, true, false) => Ok(Form::EditedFirst),
        (true, true, true, true) => Err(Why::NewExists),
        (true, true, true, false) => Err(Why::BothDeclared),
        (false, false, true, false) => Err(Why::NeitherDeclared),
        (true, false, false, false) => Err(Why::NotRecorded),
        (false, true, false, true) => Err(Why::AlreadyRecorded),
        (false, _, false, false) => Err(Why::Unknown),
        _ => Ok(Form::Resolver),
    }
}

/// What a refusal names: the rename itself, and what was found of it in the files.
struct Subject<'a> {
    renamed: &'a Renamed,
    /// The declaration file, where one is known.
    path: Option<PathBuf>,
    file: Option<String>,
    /// Where the new name is declared, when that is not the file above: a table or a
    /// role can be declared under both names in two files.
    other_file: Option<String>,
    /// The old name is a computed column, which has no identity.
    computed: bool,
    /// The collision `validate` would refuse after a table is renamed.
    collision: Option<String>,
}

fn finding(why: Why, s: &Subject<'_>) -> output::Finding {
    let r = s.renamed;
    // A column's names are told beside its table, the others' whole.
    let (kind, scope) = (r.kind, &r.scope);
    let (old, new) = (if scope.is_some() { &r.leaf } else { &r.old }, &r.new);
    let full = |name: &String| match scope {
        Some(scope) => format!("{scope}.{name}"),
        None => name.clone(),
    };
    let file = s.file.as_deref().unwrap_or("its declaration");
    let text = match why {
        Why::SameName => "the old and new names are the same.".to_owned(),
        Why::NewName if scope.is_some() => format!(
            "give the new column name alone, not blank and without a dot: \
             `pbps rename {} label`",
            full(old)
        ),
        Why::NewName => format!("give a {kind} name that is not blank."),
        // The table is the partition, even when the rename is of one of its columns.
        Why::Partition => match scope {
            Some(scope) => format!(
                "`{scope}` is a partition, so its column `{old}` cannot be renamed yet: pbps \
                 can create a partition but not change one, so this rename could not be planned."
            ),
            None => format!(
                "`{old}` is a partition. pbps can create one but not change it yet, so this \
                 rename could not be planned."
            ),
        },
        Why::NewExists if s.collision.is_some() => format!(
            "`{new}` cannot be this table's name, and `validate` would refuse it: {}.",
            s.collision
                .as_deref()
                .unwrap_or_default()
                .trim_end_matches('.')
        ),
        Why::NewExists => match scope {
            Some(scope) => format!("`{scope}` already has a column `{new}`."),
            None => format!("a {kind} `{new}` already exists."),
        },
        Why::BothDeclared => match &s.other_file {
            Some(other) => format!(
                "{file} declares `{old}` and {other} declares `{new}`. Delete `{new}` and run \
                 this again to have pbps rename `{old}`, or delete `{old}` if you renamed it by \
                 hand."
            ),
            None => format!(
                "{file} declares both `{old}` and `{new}`. Delete `{new}` and run this again to \
                 have pbps rename `{old}`, or delete `{old}` if you renamed it by hand."
            ),
        },
        Why::NeitherDeclared => match scope {
            Some(scope) => format!(
                "`{scope}` declares neither `{old}` nor `{new}`. Put `{old}` back, or check the \
                 new name."
            ),
            None => format!(
                "no declaration holds either `{old}` or `{new}`. Put `{old}` back, or check \
                 the new name."
            ),
        },
        Why::NotRecorded if s.computed => format!(
            "`{}` is a computed column, and computed columns have no identity. Edit its key in \
             {file}; no command is needed.",
            full(old)
        ),
        Why::NotRecorded => format!(
            "`{}` is not recorded yet, so there is nothing to rename. Change its name in \
             {file}; no command is needed.",
            full(old)
        ),
        Why::AlreadyRecorded => format!(
            "`{new}` is already recorded and nothing is called `{old}`. Either this rename was \
             recorded before, or a name is mistyped. Nothing was written, and pbps does not \
             carry the names of a rename that is already recorded."
        ),
        // The one state that is a mistyped name says so, in the words the identity
        // resolver has always used for an intent that names nothing.
        Why::Unknown => format!(
            "there is no {kind} `{}`: this intent matches nothing in either the declarations \
             or the identity file, likely a typo",
            full(old)
        ),
    };
    let finding = output::Finding::error(why.id(), text);
    // A file is named where the message is about what it declares.
    let about_a_file = matches!(
        why,
        Why::NewExists | Why::BothDeclared | Why::NeitherDeclared | Why::NotRecorded
    );
    match &s.path {
        Some(path) if about_a_file => finding.at(path, None),
        _ => finding,
    }
}

/// One change to a declaration's own name, made in memory before the walk runs.
#[derive(Debug, Clone)]
pub(crate) enum Change {
    Table {
        from: TableName,
        to: TableName,
    },
    Role {
        from: RoleName,
        to: RoleName,
    },
    Column {
        table: TableName,
        from: ColumnName,
        to: ColumnName,
    },
}

/// What was decided for a batch of intents.
pub(crate) struct Decided {
    /// For each intent, in the order given.
    pub forms: Vec<Form>,
    /// The keys to change: each [`Form::Command`] rename, with a column's table
    /// as the files hold it ([`apply`] renames columns before their table).
    pub changes: Vec<(usize, Change)>,
    /// Every refusal, so that the user learns of all of them in one run.
    pub refused: Vec<output::Finding>,
}

fn table_in<'a>(file: &'a LoadedFile, name: &TableName) -> Option<&'a Table> {
    let LoadedFile::Table(t) = file else {
        return None;
    };
    if t.name == *name {
        return Some(&t.table);
    }
    t.partitions
        .iter()
        .find(|(child, _)| child == name)
        .map(|(_, table)| table)
}

/// What the files and the identity files hold, indexed once for a batch.
struct Held<'a> {
    staged: &'a [FmtInput],
    ids: &'a IdsFile,
    /// Each table the files declare, a partition too, with its file and whether it is one.
    tables: BTreeMap<&'a TableName, (usize, bool)>,
    roles: BTreeMap<&'a RoleName, usize>,
    /// The table a rename moves away from, by the name it moves to: the batch's
    /// and the declarations' own (`renamed_from:`, still pending). A column intent
    /// names the new table, while the identity files still hold the old one, and
    /// the files hold it too when the command makes the rename.
    table_was: BTreeMap<&'a TableName, &'a TableName>,
}

/// What was found of one rename.
struct Looked {
    facts: Facts,
    /// The file that holds the object, by its place among the files read.
    file: Option<usize>,
    /// The file that holds the new name, by the same count.
    new_file: Option<usize>,
    /// The change of key this would be, spelled as the files hold the names.
    change: Change,
    computed: bool,
}

impl<'a> Held<'a> {
    fn new(
        staged: &'a [FmtInput],
        ids: &'a IdsFile,
        renamed: &'a [Option<Renamed>],
        pending: &'a [Intent],
    ) -> Self {
        let mut held = Self {
            staged,
            ids,
            tables: BTreeMap::new(),
            roles: BTreeMap::new(),
            table_was: BTreeMap::new(),
        };
        for (index, input) in staged.iter().enumerate() {
            match &input.loaded {
                LoadedFile::Table(t) => {
                    held.tables.insert(&t.name, (index, false));
                    for (child, _) in &t.partitions {
                        held.tables.insert(child, (index, true));
                    }
                }
                LoadedFile::Role(r) => {
                    held.roles.insert(&r.name, index);
                }
                LoadedFile::Extension(_)
                | LoadedFile::Dependency(_)
                | LoadedFile::Type(_)
                | LoadedFile::Search(_)
                | LoadedFile::Sequence(_)
                | LoadedFile::Module(_) => {}
            }
        }
        // The batch's last, so what the user just asked for wins a name both give.
        let batch = renamed.iter().flatten().filter_map(|r| match &r.change {
            Change::Table { from, to } => Some((to, from)),
            Change::Role { .. } | Change::Column { .. } => None,
        });
        let annotated = pending.iter().filter_map(|intent| {
            let Intent::RenameTable { from, to } = intent else {
                return None;
            };
            Some((to, from))
        });
        held.table_was.extend(annotated.chain(batch));
        held
    }

    /// The one place that knows how to ask, for each kind of name, whether it is
    /// declared, whether it is recorded, whether it is a partition and whether the
    /// new name is well formed.
    fn look(&self, change: &Change) -> Looked {
        match change {
            Change::Table { from, to } => {
                let old = self.tables.get(from).copied();
                Looked {
                    facts: Facts {
                        old_declared: old.is_some(),
                        new_declared: self.tables.contains_key(to),
                        old_recorded: self.ids.tables.values().any(|t| t == from),
                        new_recorded: self.ids.tables.values().any(|t| t == to),
                        same_name: from == to,
                        new_name_ok: !pbps_model::name::is_blank(&to.name),
                        old_is_partition: old.is_some_and(|(_, child)| child),
                    },
                    file: old.or(self.tables.get(to).copied()).map(|(index, _)| index),
                    new_file: self.tables.get(to).map(|(index, _)| *index),
                    change: change.clone(),
                    computed: false,
                }
            }
            Change::Role { from, to } => Looked {
                facts: Facts {
                    old_declared: self.roles.contains_key(from),
                    new_declared: self.roles.contains_key(to),
                    old_recorded: self.ids.roles.values().any(|r| r == from),
                    new_recorded: self.ids.roles.values().any(|r| r == to),
                    same_name: from == to,
                    new_name_ok: !pbps_model::name::is_blank(to.raw()),
                    old_is_partition: false,
                },
                file: self.roles.get(from).or(self.roles.get(to)).copied(),
                new_file: self.roles.get(to).copied(),
                change: change.clone(),
                computed: false,
            },
            Change::Column { table, from, to } => {
                // Where the files hold the table: under the new name when the user
                // already changed it, under the old one when this batch renames it
                // by command.
                let was = self.table_was.get(table).copied();
                let file_table = if self.tables.contains_key(table) {
                    table
                } else {
                    was.unwrap_or(table)
                };
                let holder = self.tables.get(file_table).copied();
                let found =
                    holder.and_then(|(index, _)| table_in(&self.staged[index].loaded, file_table));
                let stored =
                    |name: &ColumnName| found.is_some_and(|t| t.columns.contains_key(name));
                let computed =
                    |name: &ColumnName| found.is_some_and(|t| t.computed.contains_key(name));
                let recorded = |name: &ColumnName| {
                    self.ids.columns.values().any(|c| {
                        c.name == *name
                            && (c.table == *table
                                || c.table == *file_table
                                || Some(&c.table) == was)
                    })
                };
                // A computed column has no identity, so a stored one that was recorded
                // under its name and was renamed away has not been declared "again" by
                // it (the walk lists what refers to the name). It counts as the old name
                // only when nothing was recorded under it, to say why it cannot be
                // renamed.
                Looked {
                    facts: Facts {
                        old_declared: stored(from) || (computed(from) && !recorded(from)),
                        new_declared: stored(to) || computed(to),
                        old_recorded: recorded(from),
                        new_recorded: recorded(to),
                        same_name: from == to,
                        new_name_ok: !pbps_model::name::is_blank(to.raw())
                            && !to.raw().contains('.'),
                        old_is_partition: holder.is_some_and(|(_, child)| child),
                    },
                    file: holder.map(|(index, _)| index),
                    new_file: None,
                    change: Change::Column {
                        table: file_table.clone(),
                        from: from.clone(),
                        to: to.clone(),
                    },
                    computed: computed(from),
                }
            }
        }
    }
}

/// What `validate` would refuse once a table is given its new name, if anything:
/// whatever holds the name, or one the table's own derived names would then meet. The
/// question `validate` asks of the same names, from the same code.
fn collision_after(
    change: &Change,
    schema: &pbps_model::Schema,
    dialect: &dyn Dialect,
) -> Option<String> {
    let Change::Table { from, to } = change else {
        return None;
    };
    pbps_dialect::collision_a_table_rename_makes(schema, dialect, from, to)
}

/// Decides every rename of a column, table or role, from the files as read,
/// whatever its kind. Reads only; nothing is cloned but names.
pub(crate) fn decide_all(
    staged: &[FmtInput],
    ids: &IdsFile,
    renamed: &[Option<Renamed>],
    pending: &[Intent],
    schema: &pbps_model::Schema,
    dialect: &dyn Dialect,
    shown: impl Fn(&std::path::Path) -> String,
) -> Decided {
    let held = Held::new(staged, ids, renamed, pending);
    let mut out = Decided {
        forms: vec![Form::Resolver; renamed.len()],
        changes: Vec::new(),
        refused: Vec::new(),
    };
    for (at, renamed) in renamed.iter().enumerate() {
        let Some(renamed) = renamed else {
            continue;
        };
        let looked = held.look(&renamed.change);
        let path = looked.file.map(|index| staged[index].path.clone());
        let mut subject = Subject {
            renamed,
            file: path.as_deref().map(&shown),
            other_file: looked
                .new_file
                .filter(|index| Some(*index) != looked.file)
                .map(|index| shown(&staged[index].path)),
            path,
            computed: looked.computed,
            collision: None,
        };
        match decide(looked.facts) {
            Ok(Form::Command) => {
                if let Some(problem) = collision_after(&looked.change, schema, dialect) {
                    subject.collision = Some(problem);
                    out.refused.push(finding(Why::NewExists, &subject));
                    continue;
                }
                out.forms[at] = Form::Command;
                out.changes.push((at, looked.change));
            }
            Ok(form) => out.forms[at] = form,
            Err(why) => out.refused.push(finding(why, &subject)),
        }
    }
    out
}

/// Renames the declaration's own key, in the file that holds it and in the
/// declared schema the walk consults, moving what is there and copying nothing
/// of it. Columns are renamed before their table is. A column keeps its place among the columns; a table's pending column
/// renames go with it, since the renderer keeps one only while its table name
/// matches the file's.
pub(crate) fn apply(changes: &[(usize, Change)], files: &mut [LoadedFile], declared: &mut Schema) {
    // Columns first, while their table is still under the name the files hold: a
    // table renamed by this batch is found by its old name.
    for change in changes {
        let Change::Column { table, from, to } = &change.1 else {
            continue;
        };
        for file in files.iter_mut() {
            if let LoadedFile::Table(t) = file {
                if t.name == *table {
                    rekey(&mut t.table, from, to);
                }
                for (child, partition) in &mut t.partitions {
                    if child == table {
                        rekey(partition, from, to);
                    }
                }
            }
        }
        if let Some(t) = declared.tables.get_mut(table) {
            rekey(t, from, to);
        }
    }
    for change in changes {
        match &change.1 {
            Change::Table { from, to } => {
                for file in files.iter_mut() {
                    if let LoadedFile::Table(t) = file
                        && t.name == *from
                    {
                        t.name = to.clone();
                        // The loader names the file's table as each partition's parent.
                        for (_, partition) in &mut t.partitions {
                            if let Some(of) = &mut partition.partition_of {
                                of.parent = to.clone();
                            }
                        }
                        for intent in &mut t.intents {
                            if let Intent::RenameColumn { table, .. } = intent
                                && table == from
                            {
                                *table = to.clone();
                            }
                        }
                    }
                }
                if let Some(table) = declared.tables.remove(from) {
                    declared.tables.insert(to.clone(), table);
                }
                // As the loader makes them when the user edits the key: each partition
                // names its parent by the key it has now, so whatever follows a
                // partition to its root (a contract entry, a column's owner) finds it.
                for table in declared.tables.values_mut() {
                    if let Some(of) = &mut table.partition_of
                        && of.parent == *from
                    {
                        of.parent = to.clone();
                    }
                }
            }
            Change::Role { from, to } => {
                for file in files.iter_mut() {
                    if let LoadedFile::Role(r) = file
                        && r.name == *from
                    {
                        r.name = to.clone();
                    }
                }
                if let Some(role) = declared.roles.remove(from) {
                    declared.roles.insert(to.clone(), role);
                }
            }
            Change::Column { .. } => {}
        }
    }
}

/// The column's key changed where it stands, so the canonical file keeps its
/// order; the map is rebuilt from its own entries, not copied.
fn rekey(table: &mut Table, from: &ColumnName, to: &ColumnName) {
    table.columns = std::mem::take(&mut table.columns)
        .into_iter()
        .map(|(name, column)| {
            if name == *from {
                (to.clone(), column)
            } else {
                (name, column)
            }
        })
        .collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(
        old_declared: bool,
        new_declared: bool,
        old_recorded: bool,
        new_recorded: bool,
    ) -> Facts {
        Facts {
            old_declared,
            new_declared,
            old_recorded,
            new_recorded,
            same_name: false,
            new_name_ok: true,
            old_is_partition: false,
        }
    }

    /// Every one of the sixteen states has an answer, and the named ones are the
    /// ones plan2 §2.4 names.
    #[test]
    fn every_state_of_the_four_facts_has_the_answer_the_table_gives() {
        let answers = [
            ((true, false, true, false), Ok(Form::Command)),
            ((true, false, true, true), Ok(Form::Command)),
            ((false, true, true, false), Ok(Form::EditedFirst)),
            ((true, true, true, true), Err(Why::NewExists)),
            ((true, true, true, false), Err(Why::BothDeclared)),
            ((false, false, true, false), Err(Why::NeitherDeclared)),
            ((true, false, false, false), Err(Why::NotRecorded)),
            ((false, true, false, true), Err(Why::AlreadyRecorded)),
            ((false, false, false, false), Err(Why::Unknown)),
            ((false, true, false, false), Err(Why::Unknown)),
            // Everything else is the resolver's, as it always was.
            ((false, true, true, true), Ok(Form::Resolver)),
            ((false, false, true, true), Ok(Form::Resolver)),
            ((true, true, false, false), Ok(Form::Resolver)),
            ((true, true, false, true), Ok(Form::Resolver)),
            ((true, false, false, true), Ok(Form::Resolver)),
            ((false, false, false, true), Ok(Form::Resolver)),
        ];
        for ((a, b, c, d), expected) in answers {
            assert_eq!(decide(facts(a, b, c, d)), expected, "{a} {b} {c} {d}");
        }
    }

    #[test]
    fn the_shape_of_the_names_is_judged_before_the_state() {
        let mut same = facts(true, false, true, false);
        same.same_name = true;
        assert_eq!(decide(same), Err(Why::SameName));
        let mut bad = facts(true, false, true, false);
        bad.new_name_ok = false;
        assert_eq!(decide(bad), Err(Why::NewName));
        let mut partition = facts(true, false, true, false);
        partition.old_is_partition = true;
        assert_eq!(decide(partition), Err(Why::Partition));
        // A partition whose key was edited first is the planner's to refuse, as before.
        let mut edited = facts(false, true, true, false);
        edited.old_is_partition = true;
        assert_eq!(decide(edited), Ok(Form::EditedFirst));
    }

    /// A column of a partition names the table, not the column, as the partition.
    #[test]
    fn a_column_of_a_partition_says_the_table_is_the_partition() {
        let column = |table: &str| {
            Renamed::of(&Intent::RenameColumn {
                table: table.parse().unwrap(),
                from: "ts".into(),
                to: "x".into(),
            })
            .unwrap()
        };
        let say = |renamed: &Renamed| {
            let subject = Subject {
                renamed,
                path: None,
                file: None,
                other_file: None,
                computed: false,
                collision: None,
            };
            finding(Why::Partition, &subject).message
        };
        let said = say(&column("app.ev_2026_11"));
        assert!(
            said.contains("`app.ev_2026_11` is a partition, so its column `ts` cannot be renamed"),
            "{said}"
        );
        assert!(!said.contains("`ts` is a partition"), "{said}");
        // The table form is unchanged.
        let table = Renamed::of(&Intent::RenameTable {
            from: "app.ev_2026_11".parse().unwrap(),
            to: "app.ev_p".parse().unwrap(),
        })
        .unwrap();
        assert!(say(&table).contains("`app.ev_2026_11` is a partition. pbps can create one"));
    }
}
