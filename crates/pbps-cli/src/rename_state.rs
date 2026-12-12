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
//!
//! A batch is decided as a batch (DEC-3325.9). [`Held`] indexes the files and the identity
//! files once, so that no rename looks anything up by scanning; each rename is judged by
//! [`decide`] against the files as they are; and [`decide_all`] then judges what the
//! command's own key changes would make of the names they move, so that two renames meeting
//! on one name are refused by name, as an intent, before any file is rekeyed. What a change
//! needs is carried to [`apply`] with it (the file that holds the key), so applying never
//! searches either.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use pbps_load::LoadedFile;
use pbps_model::{ColumnName, ColumnRef, IdsFile, Intent, RoleName, Schema, Table, TableName};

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
    /// Two renames of one batch name the same destination. Each is fine alone, since the
    /// name is unused in the files; together they would make one name of two objects.
    Meets,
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
            Self::Meets => "rename.meets",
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
    /// The name the files declare, whichever side of the rename that is (the old one, or the
    /// new one when the key was edited first), is a partition's, which pbps can create and
    /// not change.
    pub is_partition: bool,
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
        (true, false, true, _) | (false, true, true, false) if facts.is_partition => {
            Err(Why::Partition)
        }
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
    /// The rename of the same batch that already takes the new name ([`Why::Meets`]).
    rival: Option<&'a Renamed>,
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
        Why::NewName if scope.is_some() => {
            // A command to paste: the raw name as one shell argument, never the display
            // spelling, which a space or a quote in a name would split or change.
            let argument = match &r.change {
                Change::Column { table, from, .. } => {
                    // Joined by hand: the argument is for a shell, not a message's text.
                    let mut name = table.raw().to_string();
                    name.push('.');
                    name.push_str(from.raw());
                    crate::report::shell_arg(&name)
                }
                Change::Table { .. } | Change::Role { .. } => None,
            }
            .unwrap_or_else(|| crate::report::placeholder("table.column"));
            format!(
                "give the new column name alone, not blank and without a dot: \
                 `pbps rename {argument} label`"
            )
        }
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
        // Said of the later of the two, naming the earlier: the batch is wrong, not a file.
        Why::Meets => {
            let other = s.rival.map(|rival| {
                let leaf = if rival.scope.is_some() {
                    &rival.leaf
                } else {
                    &rival.old
                };
                match &rival.scope {
                    Some(scope) => format!("{scope}.{leaf}"),
                    None => leaf.clone(),
                }
            });
            format!(
                "this batch renames both `{}` and `{}` to `{}`, and one name holds one {kind}. \
                 Give them different new names, or drop one of the two.",
                other.unwrap_or_default(),
                full(old),
                full(new)
            )
        }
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
    /// The keys to change: each [`Form::Command`] rename, with the file that holds its key
    /// (a column's file is its table's) and a column's table as the files hold it
    /// ([`apply`] renames columns before their table).
    pub changes: Vec<(usize, Change)>,
    /// Every refusal, so that the user learns of all of them in one run.
    pub refused: Vec<output::Finding>,
}

/// What the files and the identity files hold, indexed once for a batch.
struct Held<'a> {
    /// What the identity files record, by name, built once for the batch.
    ids: pbps_model::ids::IdsIndex<'a>,
    /// Each table the files declare, a partition too, by name: found by lookup, never by
    /// searching a file's partitions or a table's columns.
    tables: BTreeMap<&'a TableName, Declared<'a>>,
    roles: BTreeMap<&'a RoleName, usize>,
    /// The table a rename moves away from, by the name it moves to: the batch's
    /// and the declarations' own (`renamed_from:`, still pending). A column intent
    /// names the new table, while the identity files still hold the old one, and
    /// the files hold it too when the command makes the rename.
    table_was: BTreeMap<&'a TableName, &'a TableName>,
    /// The tables an approved rebuild replaces its source with (`pbps rebuild-table`), by
    /// identity. Such a partition is created anew by the rebuild, so a rename of it is one
    /// that can be planned, unlike any other partition's (DEC-2298.12).
    rebuilt: BTreeSet<&'a pbps_model::Uid>,
}

/// Where a table is declared.
#[derive(Clone, Copy)]
struct Declared<'a> {
    /// The file, by its place among the files read.
    file: usize,
    partition: bool,
    table: &'a Table,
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
            ids: ids.index(),
            tables: BTreeMap::new(),
            roles: BTreeMap::new(),
            table_was: BTreeMap::new(),
            rebuilt: ids
                .rebuilds
                .values()
                .flat_map(|rebuild| rebuild.replacement.tables.keys())
                .collect(),
        };
        for (index, input) in staged.iter().enumerate() {
            match &input.loaded {
                LoadedFile::Table(t) => {
                    held.tables.insert(
                        &t.name,
                        Declared {
                            file: index,
                            partition: false,
                            table: &t.table,
                        },
                    );
                    for (child, table) in &t.partitions {
                        held.tables.insert(
                            child,
                            Declared {
                                file: index,
                                partition: true,
                                table,
                            },
                        );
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
                        old_recorded: self.ids.table_uid(from).is_some(),
                        new_recorded: self.ids.table_uid(to).is_some(),
                        same_name: from == to,
                        new_name_ok: !pbps_model::name::is_blank(&to.name),
                        is_partition: old
                            .or(self.tables.get(to).copied())
                            .is_some_and(|held| held.partition)
                            && !self
                                .ids
                                .table_uid(from)
                                .is_some_and(|uid| self.rebuilt.contains(uid)),
                    },
                    file: old.or(self.tables.get(to).copied()).map(|held| held.file),
                    new_file: self.tables.get(to).map(|held| held.file),
                    change: change.clone(),
                    computed: false,
                }
            }
            Change::Role { from, to } => Looked {
                facts: Facts {
                    old_declared: self.roles.contains_key(from),
                    new_declared: self.roles.contains_key(to),
                    old_recorded: self.ids.role_uid(from).is_some(),
                    new_recorded: self.ids.role_uid(to).is_some(),
                    same_name: from == to,
                    new_name_ok: !pbps_model::name::is_blank(to.raw()),
                    is_partition: false,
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
                let found = holder.map(|held| held.table);
                let stored =
                    |name: &ColumnName| found.is_some_and(|t| t.columns.contains_key(name));
                let computed =
                    |name: &ColumnName| found.is_some_and(|t| t.computed.contains_key(name));
                // By the index's own lookup, once for each distinct table a column may be
                // recorded under: the names the intent and the files give, and the old
                // table's when the batch renames it.
                let recorded = |name: &ColumnName| {
                    let mut seen: [Option<&TableName>; 3] = [Some(table), None, None];
                    if file_table != table {
                        seen[1] = Some(file_table);
                    }
                    if let Some(was) = was.filter(|was| *was != table && *was != file_table) {
                        seen[2] = Some(was);
                    }
                    seen.into_iter().flatten().any(|held| {
                        self.ids
                            .column_uid(&ColumnRef::new(held.clone(), name.clone()))
                            .is_some()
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
                        is_partition: holder.is_some_and(|held| held.partition),
                    },
                    file: holder.map(|held| held.file),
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

/// The name a [`Change`] moves a key to, with what must be unique about it: the kind, and for
/// a column its table as the files hold it. Always made of the change [`Held::look`]
/// resolved, never of the command's spelling: a batch that renames a table may name one of
/// its columns under the old name and another under the new one, and both are columns of
/// one file. Owned, since the resolved change moves on to [`Decided::changes`].
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Destination {
    Table(TableName),
    Role(RoleName),
    Column(TableName, ColumnName),
}

impl Destination {
    /// The new name when `moved_to` is true, the old one otherwise: the same shape, so one
    /// type says both what is taken and what is already moving.
    fn of(change: &Change, moved_to: bool) -> Self {
        match change {
            Change::Table { from, to } => Self::Table(if moved_to { to } else { from }.clone()),
            Change::Role { from, to } => Self::Role(if moved_to { to } else { from }.clone()),
            Change::Column { table, from, to } => {
                Self::Column(table.clone(), if moved_to { to } else { from }.clone())
            }
        }
    }
}

/// Decides every rename of a column, table or role, from the files as read,
/// whatever its kind: first each one by itself, against the files as they are, and then
/// the batch, against the names its own changes would leave (DEC-3325.9). Reads only;
/// nothing is cloned but names.
///
/// The second step exists because the first cannot see it: two renames of one batch to
/// one new name each find that name unused. A chain (`a` to `b`, `b` to `c`) or a swap does
/// not reach it, since the first step already refuses the later name as existing, which is
/// true of the files as they stand. The same rename given twice is one rename.
pub(crate) fn decide_all(
    staged: &[FmtInput],
    ids: &IdsFile,
    renamed: &[Option<Renamed>],
    pending: &[Intent],
    shown: impl Fn(&std::path::Path) -> String,
) -> Decided {
    let held = Held::new(staged, ids, renamed, pending);
    let mut out = Decided {
        forms: vec![Form::Resolver; renamed.len()],
        changes: Vec::new(),
        refused: Vec::new(),
    };
    // Each destination the commands take, with the rename that took it first and the key
    // that rename moves.
    let mut taken: BTreeMap<Destination, (usize, Destination)> = BTreeMap::new();
    // Each key a change moves: the first rename of a key is the one made, as the
    // sequential edit it replaces made it; a later one finds nothing to rename.
    let mut moving: BTreeSet<Destination> = BTreeSet::new();
    for (at, renamed_one) in renamed.iter().enumerate() {
        let Some(renamed_one) = renamed_one else {
            continue;
        };
        let looked = held.look(&renamed_one.change);
        let path = looked.file.map(|index| staged[index].path.clone());
        let mut subject = Subject {
            renamed: renamed_one,
            file: path.as_deref().map(&shown),
            other_file: looked
                .new_file
                .filter(|index| Some(*index) != looked.file)
                .map(|index| shown(&staged[index].path)),
            path,
            computed: looked.computed,
            rival: None,
        };
        match decide(looked.facts) {
            Ok(Form::Command) => {
                out.forms[at] = Form::Command;
                let file = looked
                    .file
                    .expect("a rename the command makes found its old name declared");
                let source = Destination::of(&looked.change, false);
                match taken.entry(Destination::of(&looked.change, true)) {
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert((at, Destination::of(&looked.change, false)));
                    }
                    // The same rename twice is one rename; another from the same new name
                    // is a rename that would meet it.
                    std::collections::btree_map::Entry::Occupied(first) => {
                        let (first, first_source) = first.get();
                        if *first_source != source {
                            subject.rival = renamed[*first].as_ref();
                            out.refused.push(finding(Why::Meets, &subject));
                            continue;
                        }
                    }
                }
                if moving.insert(source) {
                    out.changes.push((file, looked.change));
                }
            }
            Ok(form) => out.forms[at] = form,
            Err(why) => out.refused.push(finding(why, &subject)),
        }
    }
    out
}

/// Renames the declaration's own key, in the file that holds it and in the
/// declared schema the walk consults, moving what is there and copying nothing
/// of it. Columns are renamed before their table is. A column keeps its place among the
/// columns; a table's pending column renames go with it, since the renderer keeps one only
/// while its table name matches the file's.
///
/// Each change carries the file that holds its key, so nothing is searched for: the
/// column changes of a table are made in one pass over its columns, and what refers to a
/// renamed table in the declared schema is found in one pass over it for the batch. A
/// command's change is never of a partition (it is refused first), so the file's own table
/// is the one a column change is of.
pub(crate) fn apply(changes: &[(usize, Change)], files: &mut [LoadedFile], declared: &mut Schema) {
    // Columns first, while their table is still under the name the files hold: a
    // table renamed by this batch is found by its old name.
    let mut in_file: BTreeMap<usize, BTreeMap<&ColumnName, &ColumnName>> = BTreeMap::new();
    let mut in_declared: BTreeMap<&TableName, BTreeMap<&ColumnName, &ColumnName>> = BTreeMap::new();
    for (file, change) in changes {
        if let Change::Column { table, from, to } = change {
            in_file.entry(*file).or_default().insert(from, to);
            in_declared.entry(table).or_default().insert(from, to);
        }
    }
    for (file, renames) in &in_file {
        if let Some(LoadedFile::Table(t)) = files.get_mut(*file) {
            rekey(&mut t.table, renames);
        }
    }
    for (table, renames) in &in_declared {
        if let Some(t) = declared.tables.get_mut(*table) {
            rekey(t, renames);
        }
    }
    let mut tables: BTreeMap<&TableName, &TableName> = BTreeMap::new();
    for (file, change) in changes {
        match change {
            Change::Table { from, to } => {
                tables.insert(from, to);
                if let Some(LoadedFile::Table(t)) = files.get_mut(*file)
                    && t.name != *from
                {
                    // A partition is a key of its parent's file (one an approved rebuild
                    // replaces, the only kind that gets here): its own entry is rekeyed,
                    // and the file's table, its other partitions and its intents stay.
                    for (child, _) in &mut t.partitions {
                        if child == from {
                            *child = to.clone();
                        }
                    }
                } else if let Some(LoadedFile::Table(t)) = files.get_mut(*file) {
                    t.name = to.clone();
                    // The loader names the file's table as each partition's parent.
                    for (_, partition) in &mut t.partitions {
                        if let Some(of) = &mut partition.partition_of {
                            of.parent = to.clone();
                        }
                    }
                    // Only this file's own intents: the file is the one renamed.
                    for intent in &mut t.intents {
                        if let Intent::RenameColumn { table, .. } = intent
                            && table == from
                        {
                            *table = to.clone();
                        }
                    }
                }
                if let Some(table) = declared.tables.remove(from) {
                    declared.tables.insert(to.clone(), table);
                }
            }
            Change::Role { from, to } => {
                if let Some(LoadedFile::Role(r)) = files.get_mut(*file) {
                    r.name = to.clone();
                }
                if let Some(role) = declared.roles.remove(from) {
                    declared.roles.insert(to.clone(), role);
                }
            }
            Change::Column { .. } => {}
        }
    }
    if tables.is_empty() {
        return;
    }
    // As the loader makes them when the user edits the key: each partition names its
    // parent by the key it has now, so whatever follows a partition to its root (a
    // contract entry, a column's owner) finds it. One pass for the whole batch.
    for table in declared.tables.values_mut() {
        if let Some(of) = &mut table.partition_of
            && let Some(to) = tables.get(&of.parent)
        {
            of.parent = (*to).clone();
        }
    }
}

/// The columns' keys changed where they stand, so the canonical file keeps its order; the
/// map is rebuilt from its own entries, not copied, once for however many of them change.
fn rekey(table: &mut Table, renames: &BTreeMap<&ColumnName, &ColumnName>) {
    table.columns = std::mem::take(&mut table.columns)
        .into_iter()
        .map(|(name, column)| match renames.get(&name) {
            Some(to) => ((*to).clone(), column),
            None => (name, column),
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
            is_partition: false,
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
        partition.is_partition = true;
        assert_eq!(decide(partition), Err(Why::Partition));
        // And one whose key was edited first, asked of the name the files declare.
        let mut edited = facts(false, true, true, false);
        edited.is_partition = true;
        assert_eq!(decide(edited), Err(Why::Partition));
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
                rival: None,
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
