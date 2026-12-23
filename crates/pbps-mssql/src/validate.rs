//! What SQL Server will refuse, checked before anything is generated.
//!
//! These are the errors worth catching in `pbps validate`, where the user sees
//! the file and the line, rather than at apply time as a message from the server
//! about a table it half-created. Every check here is a rule of the engine, not a
//! matter of taste — style opinions belong in `fmt`, not in an error.

use pbps_dialect::{Dialect as _, DialectError};
use pbps_model::ColumnName;
use pbps_model::{
    GrantTarget, Module, ModuleId, ModuleKind, ObjectName, Permission, Role, Schema, Table,
    TableName, Value,
};
use unicode_normalization::{UnicodeNormalization as _, char::is_combining_mark};

use crate::ident;
use crate::rows::ValueKind;
use crate::types::{self, DIALECT};

/// SQL Server's limit on the number of key columns in one index.
const MAX_INDEX_KEY_COLUMNS: usize = 32;

/// A declared text search object. PostgreSQL has them; SQL Server's full-text search
/// is configured by catalogs and stoplists that this tool does not hold, so the file
/// is refused by name and the remedy (#2728). The loader is dialect-blind and cannot.
pub(crate) fn search(name: &pbps_model::SearchRef) -> Vec<DialectError> {
    vec![invalid(format!(
        "`{}` declares a PostgreSQL text search object; SQL Server's full-text search is \
         configured by catalogs and stoplists that this tool does not hold, so remove the file",
        name.kind.key()
    ))]
}

/// A declared standalone sequence. SQL Server has them, but this tool does not read or plan
/// them yet (they arrive with the SQL Server part of #2721), so the file is refused by name
/// and the remedy rather than ignored. The loader is dialect-blind and cannot refuse it.
pub(crate) fn sequence(name: &pbps_model::ObjectName) -> Vec<DialectError> {
    vec![invalid(format!(
        "`{}` declares a standalone sequence; this tool does not manage SQL Server sequences \
         yet (they arrive with a later part of #2721), so remove the file",
        name.shown()
    ))]
}

fn invalid(message: impl Into<String>) -> DialectError {
    DialectError::Invalid {
        dialect: DIALECT,
        message: message.into(),
    }
}

/// The permissions SQL Server has, among the words the model spells
/// (ADR-0010 §6, DECISIONS 210). Measured on SQL Server 2025:
/// `sys.fn_builtin_permissions(DEFAULT)` names none of the other five —
/// `usage`, `create`, `truncate`, `trigger`, `maintain` — in any class, and
/// `GRANT USAGE ON dbo.t TO r` is not even a failed grant but a parse error
/// (Msg 102, "Incorrect syntax near 'USAGE'"), the same for each of the five
/// on an object and on a schema. Three places apply this one table:
/// `validate` refuses the word, `emit` will not render it, and the catalog
/// read-back reports it rather than fold it — so a word the model holds and
/// this engine lacks cannot reach a statement or a declaration by any path.
pub(crate) const PERMISSIONS: [Permission; 8] = [
    Permission::Select,
    Permission::Insert,
    Permission::Update,
    Permission::Delete,
    Permission::References,
    Permission::Execute,
    Permission::Alter,
    Permission::ViewDefinition,
];

/// Whether SQL Server has `p` at all, on any securable.
pub(crate) fn has_permission(p: Permission) -> bool {
    PERMISSIONS.contains(&p)
}

/// The words this engine has, for a message.
pub(crate) fn permission_words() -> String {
    PERMISSIONS
        .iter()
        .map(|p| p.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Every problem with a role (ADR-0005): the names it uses have to be ones
/// this dialect can write into `GRANT` and `CREATE ROLE`, each permission has
/// to be one this engine has at all (ADR-0010 §6), and then one the engine
/// defines on what the target *is*. `public` and the fixed database roles are
/// the engine's own and cannot be created, dropped or renamed; declaring one
/// would plan a statement the engine refuses.
pub fn role(name: &pbps_model::RoleName, role: &Role, schema: &Schema) -> Vec<DialectError> {
    let mut errs = Vec::new();
    if let Err(e) = ident::quote(name.raw()) {
        errs.push(e);
    }
    // SQL Server 2025 refuses these in role names even when bracket-quoted;
    // the generic identifier quoter must still accept them for other objects.
    if let Some(c) = name.raw().chars().find(|c| matches!(c, '\\' | '\u{ffff}')) {
        let reason = if c == '\\' {
            "a backslash (U+005C)"
        } else {
            "U+FFFF"
        };
        errs.push(invalid(format!(
            "role `{name}` cannot contain {reason}",
            name = name.shown(),
        )));
    }
    if FIXED_ROLES
        .iter()
        .any(|f| f.eq_ignore_ascii_case(name.raw()))
    {
        errs.push(invalid(format!(
            "`{name}` is a built-in database role, which cannot be created, dropped or renamed; \
             declare a role of your own and grant to that",
            name = name.shown(),
        )));
    }
    for (target, permissions) in &role.grants {
        let parts: Vec<&str> = match target {
            GrantTarget::Object(o) => vec![&o.schema, &o.name],
            // Nothing overloads here, so a grant that names a signature names
            // a securable this engine cannot resolve (ADR-0009 §1). Refused
            // rather than narrowed to the bare name: the two spellings would
            // mean the same object on this dialect and different ones on
            // another, and quietly picking is how a grant lands on the wrong
            // overload the day a project moves.
            GrantTarget::Routine(r) => {
                errs.push(invalid(format!(
                    "role `{name}`: `{r}` names an argument list; SQL Server identifies a routine \
                     by name alone, so grant on `{}` instead",
                    r.name.shown(),
                    r = r.shown(),
                    name = name.shown(),
                )));
                vec![&r.name.schema, &r.name.name]
            }
            GrantTarget::Sequence(c) => {
                errs.push(invalid(format!("role `{}`: `{}` is a serial sequence target, which SQL Server does not support", name.shown(), target.shown())));
                vec![&c.table.schema, &c.table.name, c.name.raw()]
            }
            GrantTarget::Schema(s) => vec![s],
        };
        for part in parts {
            if let Err(e) = ident::quote(part) {
                errs.push(e);
            }
        }
        // A word the model spells for the other engine (ADR-0010 §6). Refused
        // by name, on any target — the engine's parser stops at the word (Msg
        // 102) before it looks at the securable — and left out of the kind
        // check below, which would otherwise report the same grant twice.
        for p in permissions.iter().filter(|p| !has_permission(**p)) {
            errs.push(invalid(format!(
                "role `{name}`: `{}` on `{target}` is not a permission SQL Server has; it is                  PostgreSQL's (ADR-0010 §6), and this engine takes {}",
                p.as_str(),
                permission_words(),
                target = target.shown(),
                name = name.shown(),
            )));
        }
        // `GRANT EXECUTE` on a table, `GRANT SELECT` on a procedure: the
        // engine refuses each (Msg 4606), and in a staged apply the grants
        // run after the other changes, so it would refuse it on a database
        // already changed. The permission is checked against the kind of the
        // target here, where nothing has run. An object the declarations do
        // not have is the model's finding, not this one's.
        let GrantTarget::Object(object) = target else {
            continue;
        };
        let Some(kind) = target_kind(object, schema) else {
            continue;
        };
        let Some(applicable) = kind.permissions() else {
            errs.push(invalid(format!(
                "grants on `{object}`, a trigger, which takes no permission at all: the engine \
                 has none on triggers — grant on the table it fires on instead",
                object = object.shown()
            )));
            continue;
        };
        for p in permissions.iter().filter(|p| has_permission(**p)) {
            if !applicable.contains(p) {
                errs.push(invalid(format!(
                    "`{}` does not apply to `{object}`, {}: the engine refuses that GRANT; {} \
                     takes {}",
                    p.as_str(),
                    kind.article(),
                    kind.article(),
                    applicable
                        .iter()
                        .map(|p| p.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    object = object.shown()
                )));
            }
        }
    }
    errs
}

/// The values an integer type holds, for the ones smaller than the model's
/// `i64`. A `bigint` holds every `i64`; a `tinyint` is unsigned and holds
/// none of the negatives, which is the surprise worth naming in the message
/// (DECISIONS 104).
fn int_range(base: &str) -> Option<(i128, i128)> {
    match base {
        "tinyint" => Some((0, 255)),
        "smallint" => Some((i128::from(i16::MIN), i128::from(i16::MAX))),
        "int" => Some((i128::from(i32::MIN), i128::from(i32::MAX))),
        _ => None,
    }
}

/// Why a key's text cannot possibly be read as `base`, or `None` when it
/// might be. Conservative on purpose: this refuses only shapes no spelling
/// of the type has — letters in a number, a GUID of the wrong length — and
/// leaves the rest to the engine, which is asked before anything is written
/// (DECISIONS 101, 103). A text type takes anything.
fn key_shape(base: &str, text: &str) -> Option<&'static str> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let fits = match base {
        "decimal" | "numeric" | "money" | "smallmoney" | "float" | "real" => {
            let n = text.strip_prefix(['-', '+']).map_or(text, |s| {
                if matches!(base, "float" | "real") {
                    s
                } else {
                    s.trim_start_matches(' ')
                }
            });
            let (mantissa, exponent) = match n.split_once(['e', 'E']) {
                Some((m, e)) => (m, Some(e)),
                None => (n, None),
            };
            let mantissa_ok = match mantissa.split_once('.') {
                Some((i, f)) => {
                    (i.is_empty() || digits(i))
                        && (f.is_empty() || digits(f))
                        && !(i.is_empty() && f.is_empty())
                }
                None => digits(mantissa),
            };
            mantissa_ok && exponent.is_none_or(|e| digits(e.strip_prefix(['-', '+']).unwrap_or(e)))
        }
        "date" | "datetime" | "datetime2" | "smalldatetime" | "datetimeoffset" | "time" => {
            text.bytes().any(|b| b.is_ascii_digit())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b" -:T./+Z".contains(&b))
        }
        "uniqueidentifier" => {
            let inner = text
                .strip_prefix('{')
                .and_then(|t| t.strip_suffix('}'))
                .unwrap_or(text);
            let hex = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
            let groups: Vec<&str> = inner.split('-').collect();
            (groups.len() == 5
                && groups
                    .iter()
                    .zip([8usize, 4, 4, 4, 12])
                    .all(|(g, n)| g.len() == n && hex(g)))
                || (groups.len() == 1 && inner.len() == 32 && hex(inner))
        }
        _ => true,
    };
    if fits {
        return None;
    }
    Some(match base {
        "decimal" | "numeric" | "money" | "smallmoney" | "float" | "real" => {
            "a numeric key is a number, like `1.50`"
        }
        "uniqueidentifier" => {
            "a `uniqueidentifier` key is a GUID, like `6F9619FF-8B86-D011-B42D-00C04FC964FF`"
        }
        _ => "a date or time key is written the way the engine reads it back, like `2026-09-03`",
    })
}

/// What a grant target is, as far as the engine's permission rules care.
///
/// A function is three kinds to the engine: a scalar one is executed, an
/// inline table-valued one is queried like a view, and a multi-statement one
/// is queried but never written to. Which one it is stands in its own
/// `RETURNS` clause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    Table,
    View,
    Procedure,
    ScalarFunction,
    InlineFunction,
    MultiStatementFunction,
    Trigger,
}

impl TargetKind {
    /// The permissions the engine defines on this kind, among the ones a
    /// declaration can name. Measured on a live SQL Server 2025 for every
    /// pair (DECISIONS 89); `None` is a trigger, on which `GRANT` names no
    /// object at all (Msg 15151).
    const fn permissions(self) -> Option<&'static [Permission]> {
        use Permission::*;
        Some(match self {
            TargetKind::Table | TargetKind::View | TargetKind::InlineFunction => &[
                Select,
                Insert,
                Update,
                Delete,
                References,
                Alter,
                ViewDefinition,
            ],
            TargetKind::Procedure | TargetKind::ScalarFunction => {
                &[Execute, References, Alter, ViewDefinition]
            }
            TargetKind::MultiStatementFunction => &[Select, References, Alter, ViewDefinition],
            TargetKind::Trigger => return None,
        })
    }

    const fn article(self) -> &'static str {
        match self {
            TargetKind::Table => "a table",
            TargetKind::View => "a view",
            TargetKind::Procedure => "a procedure",
            TargetKind::ScalarFunction => "a scalar function",
            TargetKind::InlineFunction => "an inline table-valued function",
            TargetKind::MultiStatementFunction => "a multi-statement table-valued function",
            TargetKind::Trigger => "a trigger",
        }
    }
}

fn target_kind(object: &ObjectName, schema: &Schema) -> Option<TargetKind> {
    if schema.tables.contains_key(object) {
        return Some(TargetKind::Table);
    }
    // By the name the grant namespace knows, which is the identity's own name
    // (ADR-0009 §1): a grant is written against `app.f`, and on this engine
    // exactly one module answers to it.
    let (_, module) = schema
        .modules
        .iter()
        .find(|(id, _)| id.referenced_name().as_ref() == Some(object))?;
    Some(match module.kind {
        ModuleKind::View => TargetKind::View,
        ModuleKind::Procedure => TargetKind::Procedure,
        ModuleKind::Trigger => TargetKind::Trigger,
        ModuleKind::Function => match returns(&module.definition) {
            Returns::Table => TargetKind::InlineFunction,
            Returns::TableVariable => TargetKind::MultiStatementFunction,
            Returns::Scalar => TargetKind::ScalarFunction,
        },
    })
}

/// What a function's `RETURNS` clause says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Returns {
    /// `RETURNS int`, or no `RETURNS` at all — which the engine refuses on
    /// its own, and which is a scalar function's shape as far as a grant is
    /// concerned.
    Scalar,
    /// `RETURNS TABLE`: an inline table-valued function.
    Table,
    /// `RETURNS @t TABLE (...)`: a multi-statement table-valued function.
    TableVariable,
}

/// Read off the code, not the raw text: the word may sit in a comment or a
/// literal, and only the first `RETURNS` outside them is the clause.
fn returns(definition: &str) -> Returns {
    let code = pbps_model::module::code_only(definition);
    let mut words = code
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ',')
        .filter(|w| !w.is_empty());
    while let Some(w) = words.next() {
        if !w.eq_ignore_ascii_case("returns") {
            continue;
        }
        return match words.next() {
            Some(t) if t.eq_ignore_ascii_case("table") => Returns::Table,
            Some(v) if v.starts_with('@') => match words.next() {
                Some(t) if t.eq_ignore_ascii_case("table") => Returns::TableVariable,
                _ => Returns::Scalar,
            },
            _ => Returns::Scalar,
        };
    }
    Returns::Scalar
}

/// The roles every SQL Server database has, which no declaration may claim.
pub const FIXED_ROLES: [&str; 10] = [
    "public",
    "db_owner",
    "db_accessadmin",
    "db_securityadmin",
    "db_ddladmin",
    "db_backupoperator",
    "db_datareader",
    "db_datawriter",
    "db_denydatareader",
    "db_denydatawriter",
];

/// An operator class on a key of an index, which SQL Server cannot honour:
/// the emitter writes no class, so the declaration would differ from the
/// database for good and every plan would rebuild the index (DEC-1169.1).
/// One check for the indexes of a table and of an indexed view alike, so the
/// two cannot disagree about what the emitter drops.
///
/// A key collation (`collation:`) is PostgreSQL's too and refused the same way
/// (DEC-2448.2): SQL Server's collation is a column's, and a declaration that
/// the emitter silently drops would differ from the database for good.
fn operator_classes(what: &str, index: &pbps_model::Index) -> Vec<DialectError> {
    let mut found = Vec::new();
    for key in &index.columns {
        let shown = pbps_model::escape::Escaped(key.key.text());
        if let Some(class) = &key.opclass {
            found.push(invalid(format!(
                "{what} indexes `{shown}` with `{class}`, and SQL Server has no operator classes \
                 (if `{class}` was meant as a direction, it is `asc` or `desc`)",
                class = class.shown(),
            )));
        }
        if !key.opclass_parameters.is_empty() {
            found.push(invalid(format!(
                "{what} gives `{shown}` operator class parameters, and SQL Server has no operator \
                 classes"
            )));
        }
        if let Some(collation) = &key.collation {
            found.push(invalid(format!(
                "{what} collates `{shown}` by `{}`, and a SQL Server index key takes its column's \
                 collation (declare the collation on the column)",
                pbps_model::escape::Escaped(collation),
            )));
        }
    }
    found
}

/// What an indexed view must satisfy before the engine is asked
/// (DEC-2329.3), each measured on 17.0.4075.5: an index on a view that is not
/// schema bound is refused (1939), the first must be unique and clustered
/// (1940), and a filtered index, an expression key or a method are not a
/// view's. A module that has none of these keys passes untouched.
fn view_indexes(name: &str, module: &Module) -> Vec<DialectError> {
    let options = &module.options;
    if options.indexes.is_empty() && options.clustered.is_none() {
        return Vec::new();
    }
    let mut errs = Vec::new();
    if module.kind != ModuleKind::View || !options.schemabinding {
        errs.push(invalid(format!(
            "{} `{name}` declares indexes, which only a schema-bound view can have \
             (the engine refuses an index on any other view, 1939)",
            module.kind
        )));
    }
    match &options.clustered {
        None => errs.push(invalid(format!(
            "`{name}` declares indexes but no `clustered:`; an indexed view needs a unique \
             clustered index first (1940)"
        ))),
        Some(clustered) => match options.indexes.get(clustered) {
            None => errs.push(invalid(format!(
                "`{name}` names `{}` as its clustered index, which it does not declare",
                clustered.shown()
            ))),
            Some(index) => {
                if !index.unique {
                    errs.push(invalid(format!(
                        "clustered index `{}` on `{name}` is not unique; the clustered index \
                         of a view must be",
                        clustered.shown()
                    )));
                }
                if !index.include.is_empty() {
                    errs.push(invalid(format!(
                        "clustered index `{}` on `{name}` has INCLUDE columns, which a \
                         clustered index cannot",
                        clustered.shown()
                    )));
                }
            }
        },
    }
    for (index_name, index) in &options.indexes {
        let shown = index_name.shown();
        let mut say = |what: &str| {
            errs.push(invalid(format!("index `{shown}` on view `{name}` {what}")));
        };
        if index.columns.is_empty() {
            say("names no key columns");
        }
        if index.columns.iter().any(|c| c.key.column().is_none()) {
            say("has an expression key; SQL Server indexes only columns");
        }
        if index.filter.is_some() {
            say("is filtered, which an index on a view cannot be");
        }
        if !index.method.is_btree() || !index.storage_parameters.is_empty() {
            say("sets a method or storage parameters, which are PostgreSQL's");
        }
        if index.filegroup.is_some() {
            say("names a filegroup, which the declarations hold for a table's indexes only");
        }
        errs.extend(operator_classes(
            &format!("index `{shown}` on view `{name}`"),
            index,
        ));
    }
    errs
}

/// Every problem with a module, not just the first (ADR-0002).
///
/// The checks are few on purpose. Whether the body compiles is the engine's
/// question, and asking it here would mean parsing T-SQL — which this tool does
/// not do. What is checked is what the *emitter* needs to be true in order to
/// produce a statement at all, plus the two shapes that would otherwise become
/// a puzzling engine error on a database that is already half-changed.
pub fn module(id: &ModuleId, module: &Module) -> Vec<DialectError> {
    let mut errs = Vec::new();
    let name = id.object_name();

    for part in [&name.schema, &name.name] {
        if let Err(e) = ident::quote(part) {
            errs.push(e);
        }
    }

    // Nothing overloads on SQL Server, so a signature names an object this
    // engine cannot have (ADR-0009 §1). `Dialect::overloads` says the same
    // thing for the whole-schema check; this one catches a module that
    // reached the emitter another way — a saved plan, a state snapshot.
    if let Some(args) = id.args() {
        let spelled: Vec<String> = args.iter().map(|arg| arg.shown().to_string()).collect();
        errs.push(invalid(format!(
            "{} `{name}` is declared with the argument list `({})`; SQL Server identifies a {} by \
             name alone",
            module.kind,
            spelled.join(","),
            module.kind,
            name = name.shown()
        )));
    }

    let body = module.definition.trim();
    if body.is_empty() {
        errs.push(invalid(format!(
            "{} `{name}` has an empty definition",
            module.kind,
            name = name.shown()
        )));
    }

    // The key is a view's. A function states the option in its own header, and
    // the loader refuses the key there; this catches a module that reached the
    // emitter another way, whose flag the emitter would then ignore.
    if module.options.schemabinding && module.kind != ModuleKind::View {
        errs.push(invalid(format!(
            "{} `{name}` sets `schemabinding`, which only a view carries as an option; a function \
             writes `WITH SCHEMABINDING` in its own header",
            module.kind,
            name = name.shown()
        )));
    }

    errs.extend(view_indexes(&name.raw().to_string(), module));

    // A `GO` is not T-SQL: it is a batch separator the client interprets. One
    // inside a definition would be sent to the server verbatim and rejected —
    // and a user who wrote it meant to split the object into pieces that
    // `CREATE OR ALTER` cannot express.
    //
    // Read off the code, not the raw text: T-SQL allows the word inside a
    // literal or a comment, and a procedure that returns or documents a script
    // is a perfectly ordinary thing to want to manage.
    if pbps_model::module::code_only(body)
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("go"))
    {
        errs.push(invalid(format!(
            "{} `{name}` contains a `GO` batch separator; a module is one batch, and `GO` is a \
             client instruction rather than something the server understands",
            module.kind,
            name = name.shown()
        )));
    }

    // An encrypted module has no readable definition, so pbps could never
    // compare it and would re-state it on every plan. Saying so at validate
    // time is better than a drift report that never goes quiet.
    // Matched on the collapsed text, not the literal string: `WITH\nENCRYPTION`
    // and `WITH  ENCRYPTION` are the same option, and a declaration that slipped
    // past this check would be applied and then come back with a NULL
    // definition — the module would drop out of every snapshot and every later
    // plan would try to create it again.
    if pbps_dialect::Dialect::normalize_definition(&crate::Mssql, body)
        .to_ascii_uppercase()
        .contains("WITH ENCRYPTION")
    {
        errs.push(invalid(format!(
            "{} `{name}` is declared WITH ENCRYPTION, whose definition cannot be read back; \
             pbps cannot manage it (ADR-0002)",
            module.kind,
            name = name.shown()
        )));
    }

    match (module.kind, id) {
        (ModuleKind::Trigger, ModuleId::Trigger { on, .. }) => {
            for part in [&on.schema, &on.name] {
                if let Err(e) = ident::quote(part) {
                    errs.push(e);
                }
            }
        }
        (ModuleKind::Trigger, _) => errs.push(invalid(format!(
            "trigger `{name}` does not say which table it is on (`on:`)",
            name = name.shown()
        ))),
        (kind, ModuleId::Trigger { on, .. }) => errs.push(invalid(format!(
            "`{name}` is a {kind} and cannot be `on: {on}`; only a trigger names a table",
            name = name.shown(),
            on = on.shown()
        ))),
        (_, ModuleId::Named(_) | ModuleId::Routine(_)) => {}
    }

    errs
}

/// Every problem with the table, not just the first.
///
/// Stopping at the first would turn fixing a table into as many round trips as
/// it has mistakes.
/// The checks that may read a computed column that is not persisted, as
/// notes rather than errors (#1450).
///
/// Measured on 17.0: SQL Server refuses a CHECK over a non-persisted computed
/// column with 1764, "Computed Column 'c' in table 't' is invalid for use in
/// 'CHECK CONSTRAINT' because it is not persisted", the CHECK half of the rule
/// 8183 states for NOT NULL. Whether a check *reads* the column is a question
/// of what the name binds to, which only the engine answers: with computed
/// columns named `len` and `int`, `LEN(a) > 0` and `CAST(a AS int) > 0` are
/// accepted, and `len > 0` and `[int] > 0` are refused (measured on 17.0,
/// comment on #2156). `may_name` reads code and not literals, but it cannot
/// tell a column from a function or a type of the same name, so refusing on it
/// would refuse those valid checks. Offline, it says what it could not settle,
/// and `plan --dev` and the apply leave the answer to the engine.
pub(crate) fn checks_over_computed_columns(schema: &pbps_model::Schema) -> Vec<String> {
    let mut notes = Vec::new();
    for (name, table) in &schema.tables {
        for (check, c) in &table.checks {
            for (column, computed) in &table.computed {
                if !computed.persisted && check_may_read_computed(&c.expression, column.raw()) {
                    notes.push(format!(
                        "{name}: check constraint `{check}` may read the computed column \
                         `{column}`, which is not `persisted`; SQL Server refuses a CHECK over \
                         one (1764). If it does read it, declare `{column}` with \
                         `persisted: true`; `plan --dev` asks the engine before anything runs",
                        name = name.shown(),
                        column = column.shown(),
                        check = check.shown(),
                    ));
                }
            }
        }
    }
    notes
}

/// Keep this broader catalog comparison in the advisory: other `may_name`
/// callers use its answer to refuse or order plans (DEC-2163.1).
fn check_may_read_computed(expression: &str, column: &str) -> bool {
    if crate::Mssql.may_name(expression, column) {
        return true;
    }
    // Strip literals/comments before folding. Folding raw SQL could turn a
    // fullwidth punctuation character into syntax and change what is code.
    let lexicon = crate::Mssql.lexicon();
    let code = lexicon.code_only(expression);
    if code.is_ascii() && column.is_ascii() {
        return false;
    }
    // Accept extra notes, but only for a possible code name.
    let may_bind = |name: &str| may_be_same_name(name, column);
    // Decode the original delimiters before folding their contents. A
    // fullwidth closer is not doubled in SQL; folding it first would confuse
    // it with a real, escaped closer in the same identifier.
    let continues = |c: char| (lexicon.identifier_continues)(c) || is_combining_mark(c);
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        let mut name = String::new();
        if let Some(&(_, close)) = lexicon
            .quoted_identifiers
            .iter()
            .find(|&&(open, _)| open == c)
        {
            while let Some(c) = chars.next() {
                if c == close && chars.next_if_eq(&close).is_none() {
                    break;
                }
                name.push(c);
            }
        } else if continues(c) {
            name.push(c);
            while let Some(c) = chars.next_if(|c| continues(*c)) {
                name.push(c);
            }
            // A numeric constant cannot bind a column. Quoted numeric names
            // above remain candidates, like every other quoted identifier.
            if !name
                .chars()
                .any(|c| c.is_alphabetic() || matches!(c, '_' | '@' | '#' | '$'))
            {
                continue;
            }
        } else {
            continue;
        }
        if may_bind(&name) {
            return true;
        }
    }
    false
}

/// Whether the catalog may bind `a` and `b` to one name, whatever its
/// collation: their folds are equal, or either still holds a letter the fold
/// leaves alone. NFKD is not a catalog collation: the letters of
/// `LATIN_UNDECOMPOSED` are measured and mapped, any other left over cannot
/// prove no binding.
pub(crate) fn may_be_same_name(a: &str, b: &str) -> bool {
    let unresolved = |c: char| !c.is_ascii() && c.is_alphabetic();
    let (a, b) = (computed_note_fold(a), computed_note_fold(b));
    a == b || a.chars().any(unresolved) || b.chars().any(unresolved)
}

/// Latin letters NFKD leaves alone, with what a CI_AI catalog binds each to
/// (lower case; the fold lowercases first). Every entry was measured on
/// SQL Server 17.0 as a column name read by its mapping, on both
/// `Latin1_General_100_CI_AI` and `SQL_Latin1_General_CP1_CI_AI`, upper case
/// form included: bound on both. ŀ/Ŀ bind `l` too, through the middle dot
/// NFKD leaves, which the fold drops.
///
/// Measured and left out, because the engine does not bind them to ASCII, or
/// binds them on one collation only: ŋ, ŧ, ꞁ (neither), ȼ/Ȼ and Ƀ
/// (`Latin1_General_100` only; ƀ goes with Ƀ because the fold lowercases one
/// to the other), ŉ (NFKD gives ʼn). Left out, a letter stays "unresolved"
/// and `may_be_same_name` stays conservative about it. `ẞ` lowercases to ß and
/// so folds to `ss` though the engine binds it to neither: an over-equation,
/// the safe side.
const LATIN_UNDECOMPOSED: [(char, &str); 14] = [
    ('ł', "l"),  // ł/Ł → l
    ('æ', "ae"), // æ/Æ → ae
    ('ß', "ss"), // ß → ss
    ('ø', "o"),  // ø/Ø → o
    ('đ', "d"),  // đ/Đ → d
    ('ð', "d"),  // ð/Ð → d
    ('þ', "th"), // þ/Þ → th
    ('œ', "oe"), // œ/Œ → oe
    ('ħ', "h"),  // ħ/Ħ → h
    ('ı', "i"),  // dotless i → i
    ('ĸ', "k"),  // kra → k
    ('ƒ', "f"),  // ƒ/Ƒ → f
    ('ǥ', "g"),  // ǥ/Ǥ → g
    ('ɨ', "i"),  // ɨ/Ɨ → i
];

pub(crate) fn computed_note_fold(text: &str) -> String {
    // Compatibility decomposition supplies the width mapping, including
    // halfwidth kana; canonical decomposition alone supplies neither.
    text.nfkd()
        .flat_map(char::to_lowercase)
        // NFKD writes ŀ/Ŀ as `l` and a middle dot, which the engine ignores
        // (ŀ binds `l`, measured); the dot is no identifier character.
        .filter(|c| !is_combining_mark(*c) && *c != '\u{b7}')
        .flat_map(|c| match c {
            // Katakana letters and iteration marks share hiragana's order.
            '\u{30a1}'..='\u{30f6}' | '\u{30fd}'..='\u{30fe}' => {
                vec![char::from_u32(u32::from(c) - 0x60).unwrap()]
            }
            _ => match LATIN_UNDECOMPOSED.iter().find(|(letter, _)| *letter == c) {
                Some((_, ascii)) => ascii.chars().collect(),
                None => vec![c],
            },
        })
        .collect()
}

pub fn table(name: &TableName, table: &Table) -> Vec<DialectError> {
    table_sources(name, table, Default::default())
}

/// The length is `ident::quote`'s own measure: UTF-16 code units against
/// SQL Server's `sysname` limit, so a supplementary-plane character counts two
/// and a name that passes here is one `quote` will not refuse at emit.
fn not_an_identifier(name: &str) -> bool {
    name.trim().is_empty()
        || name.encode_utf16().count() > ident::MAX_IDENT_CHARS
        || name.contains('\0')
}

/// What a declared filegroup must satisfy before any engine is asked
/// (#2813, DEC-2813.1). Whether the filegroup exists is a fact about a
/// database, checked when planned against one.
///
/// - A name is a SQL Server identifier: not empty, at most 128 UTF-16 code units.
/// - **The clustered object has none of its own.** Its rows are the table's,
///   so `filegroup:` on the table says where it sits, and a second place for
///   the same fact could disagree with the first.
/// - **A nonclustered object that names its table's filegroup is refused.**
///   It sits there when it names none, so the two spellings would be one
///   placement written two ways, and a read-back, which writes the shorter,
///   would differ from the declaration for ever.
fn filegroup_problems(table: &Table) -> Vec<DialectError> {
    let mut errs = Vec::new();
    if let Some(name) = table.filegroup.as_ref().map(|f| f.as_str())
        && not_an_identifier(name)
    {
        errs.push(invalid(format!(
            "the table names the filegroup `{}`, which is not a SQL Server identifier: it is \
             not empty, and at most 128 UTF-16 code units",
            pbps_model::escape::Escaped(name),
        )));
    }
    let mut check = |what: String, own: Option<&pbps_model::Filegroup>, clustered: bool| {
        let Some(fg) = own else { return };
        let name = fg.as_str();
        if not_an_identifier(name) {
            errs.push(invalid(format!(
                "{what} names the filegroup `{}`, which is not a SQL Server identifier: it is \
                 not empty, and at most 128 UTF-16 code units",
                pbps_model::escape::Escaped(name),
            )));
        } else if clustered {
            errs.push(invalid(format!(
                "{what} is the clustered one, whose rows are the table's: declare `filegroup` \
                 on the table instead",
            )));
        } else if table.filegroup.as_ref() == Some(fg) {
            errs.push(invalid(format!(
                "{what} names the filegroup `{}` that its table is on already: it sits there \
                 when it names none, so remove the line",
                pbps_model::escape::Escaped(name),
            )));
        }
    };
    if let Some(pk) = &table.primary_key {
        check(
            "the primary key".to_owned(),
            pk.filegroup.as_ref(),
            table.primary_key_is_clustered(),
        );
    }
    for (n, u) in &table.unique {
        check(
            format!("unique constraint `{}`", n.shown()),
            u.filegroup.as_ref(),
            table.unique_is_clustered(n.raw()),
        );
    }
    for (n, ix) in &table.indexes {
        check(
            format!("index `{}`", n.shown()),
            ix.filegroup.as_ref(),
            table.index_is_clustered(n.raw()),
        );
    }
    errs
}

pub(crate) fn table_sources(
    name: &TableName,
    table: &Table,
    sources: pbps_model::diagnostic::ColumnSources<'_>,
) -> Vec<DialectError> {
    let mut errs = Vec::new();
    errs.extend(table.constraint_name_conflicts().into_iter().map(invalid));
    errs.extend(table.clustered_problems().into_iter().map(invalid));
    errs.extend(filegroup_problems(table));
    if !table.row_security.is_default() {
        errs.push(invalid(
            "`row_security` is a PostgreSQL setting; SQL Server refuses non-default row-security flags",
        ));
    }
    if !table.row_policies.is_empty() {
        errs.push(invalid(
            "`row_policies` are PostgreSQL policies; SQL Server refuses a nonempty policy map",
        ));
    }
    if table.replica_identity.is_some() {
        errs.push(invalid(
            "`replica_identity` is a PostgreSQL logical-replication setting; SQL Server has no \
             replica identity, so remove the line",
        ));
    }
    if !table.storage_parameters.is_empty() {
        errs.push(invalid(
            "`storage_parameters` are PostgreSQL heap parameters; SQL Server takes none of \
             them, so remove the block",
        ));
    }
    if !table.exclude.is_empty() {
        errs.push(invalid(
            "`exclude` declares PostgreSQL exclusion constraints; SQL Server has no such \
             constraint, so remove the block",
        ));
    }
    if table.unlogged {
        errs.push(invalid(
            "`unlogged` is a PostgreSQL table's persistence; SQL Server has no unlogged table, \
             so remove the line",
        ));
    }
    // Index storage parameters are PostgreSQL's too (#1442).
    let keyed = table
        .primary_key
        .iter()
        .map(|pk| ("the primary key".to_owned(), &pk.storage_parameters))
        .chain(table.unique.iter().map(|(n, u)| {
            (
                format!("unique constraint `{n}`", n = n.shown(),),
                &u.storage_parameters,
            )
        }))
        .chain(table.indexes.iter().map(|(n, ix)| {
            (
                format!("index `{n}`", n = n.shown(),),
                &ix.storage_parameters,
            )
        }));
    for (what, parameters) in keyed {
        if !parameters.is_empty() {
            errs.push(invalid(format!(
                "{what} declares `storage_parameters`, which are PostgreSQL index parameters; \
                 remove them"
            )));
        }
    }

    for part in [&name.schema, &name.name] {
        if let Err(e) = ident::quote(part) {
            errs.push(e);
        }
    }
    if table.partition_by.is_some() || table.partition_of.is_some() {
        errs.push(invalid(
            "`partition_by` and `partitions` are PostgreSQL's range partitioning; SQL Server's \
             partitioning is not modelled, so remove them",
        ));
    }
    if let Some(st) = &table.system_time {
        errs.extend(system_time(name, table, st, sources));
    }

    let mut identity_columns = Vec::new();
    for (col_name, col) in &table.columns {
        if let Err(e) = ident::quote(col_name.raw()) {
            errs.push(e);
        }
        // PostgreSQL's (DEC-1168.1): SQL Server's computed columns are a
        // different object, with no declared type, and #1174's to model.
        let supplied = sources.get(col_name.raw(), col);
        for source in supplied {
            match source {
                pbps_model::ValueSource::Generated(_) => errs.push(invalid(format!(
                    "column `{col_name}` is a generated column, which this model holds for PostgreSQL only",
                    col_name = col_name.shown(),
                ))),
                // PostgreSQL's `serial` (#1631): SQL Server numbers a column
                // with an `identity:`.
                pbps_model::ValueSource::Sequence(_) => errs.push(invalid(format!(
                    "column `{col_name}` is a `serial`, which this model holds for PostgreSQL only; declare an `identity:`",
                    col_name = col_name.shown(),
                ))),
                pbps_model::ValueSource::None | pbps_model::ValueSource::Default(_) | pbps_model::ValueSource::Identity(_) => {}
            }
        }
        match types::normalize(&col.ty) {
            Ok(_) => {}
            Err(e) => {
                errs.push(e);
                // Everything below asks questions about the type, and asking
                // them of a type that does not exist only produces noise on top
                // of the real error.
                continue;
            }
        }
        // Measured on 17.0: `COLLATE` is taken on these seven and refused on
        // anything else (447, "Expression type xml is invalid for COLLATE
        // clause"), and an unknown name is 448 (#1175).
        if let Some(collation) = &col.collation {
            let character =
                types::normalize(&col.ty).is_ok_and(|t| types::takes_collation(&t.base));
            if !character {
                errs.push(invalid(format!(
                    "column `{col_name}` is `{}`, which takes no collation; only character \
                     types do",
                    col.ty.shown(),
                    col_name = col_name.shown(),
                )));
            }
            if let Err(e) = crate::emit::collate_clause(Some(collation)) {
                errs.push(e);
            }
        }
        for source in supplied {
            let identity = match source {
                pbps_model::ValueSource::Identity(identity) => identity,
                pbps_model::ValueSource::None
                | pbps_model::ValueSource::Default(_)
                | pbps_model::ValueSource::Sequence(_)
                | pbps_model::ValueSource::Generated(_) => continue,
            };
            identity_columns.push(col_name.clone());
            if !types::can_be_identity(&col.ty) {
                errs.push(invalid(format!(
                    "column `{col_name}` is IDENTITY, which needs an integer type or a decimal with scale 0, not `{}`",
                    col.ty.shown(),
                    col_name = col_name.shown(),
                )));
            }
            if col.nullable {
                errs.push(invalid(format!(
                    "column `{col_name}` is IDENTITY, so it cannot be nullable",
                    col_name = col_name.shown(),
                )));
            }
            if identity.increment == 0 {
                errs.push(invalid(format!(
                    "column `{col_name}` has an IDENTITY increment of 0, which never advances",
                    col_name = col_name.shown(),
                )));
            }
            // An IDENTITY here has a seed and an increment and nothing else:
            // no bounds, cycle or cache to set (#1921, DEC-1921.1).
            if !identity.options.is_default() {
                errs.push(invalid(format!(
                    "column `{col_name}` has an `identity:` with min, max, cycle or cache, \
                     which a SQL Server IDENTITY does not have; it takes only a seed and an \
                     increment",
                    col_name = col_name.shown(),
                )));
            }
            if supplied.iter().any(|source| match source {
                pbps_model::ValueSource::Default(_) => true,
                pbps_model::ValueSource::None
                | pbps_model::ValueSource::Identity(_)
                | pbps_model::ValueSource::Sequence(_)
                | pbps_model::ValueSource::Generated(_) => false,
            }) {
                errs.push(invalid(format!(
                    "column `{col_name}` is IDENTITY, so it cannot also have a default",
                    col_name = col_name.shown(),
                )));
            }
        }
    }
    if identity_columns.len() > 1 {
        errs.push(invalid(format!(
            "a table may have only one IDENTITY column, but `{}` are all marked",
            identity_columns
                .iter()
                .map(|c| c.shown().to_string())
                .collect::<Vec<_>>()
                .join("`, `")
        )));
    }

    // A declared row value travels as a string literal and the engine
    // converts it — right for numbers, dates and text, wrong for bytes:
    // `N'0x01'` into a varbinary stores the characters, not the byte, and a
    // key read back as `0x01` then fails to select its own row. A
    // `sql_variant` fails the other way round: the text goes in, but the
    // variant's own base type does not come back out, so a pulled `int`
    // variant would be written back as an `nvarchar` one. The emitter
    // carries no types (a plan applies with no checkout), so both are
    // refused here, by name, rather than guessed at twice (DECISIONS 70, 87);
    // a spatial value loses its SRID the same way (90).
    // A scalar of the wrong *kind* is refused for the same reason: a bare
    // `1` for a `varchar` column is stored and read back as text, and a
    // declaration that disagrees with its own database on every plan is
    // worse than none (87).
    if let Some(data) = &table.data {
        let base_of = |column: &str| {
            table
                .columns
                .get(column)
                .and_then(|c| types::normalize(&c.ty).ok())
                .map(|t| t.base)
        };
        let unholdable = |base: &str| match base {
            "binary" | "varbinary" | "image" | "timestamp" => Some((
                "a binary column",
                "row values are written as text, and text does not convert to the bytes it \
                 names",
            )),
            "sql_variant" => Some((
                "a `sql_variant` column",
                "row values are written as text, and the variant's own base type does not \
                 survive the trip",
            )),
            "geometry" | "geography" => Some((
                "a spatial column",
                "row values are written as text, and the SRID a spatial value carries is not in \
                 its text — the engine would give it the default one",
            )),
            _ => None,
        };
        if let Some(pk) = &table.primary_key
            && let [key] = pk.columns.as_slice()
            && let Some((what, why)) = base_of(key.raw()).as_deref().and_then(unholdable)
        {
            errs.push(invalid(format!(
                "a `data:` block cannot key its rows by `{key}`, {what}: {why}",
                key = key.shown(),
            )));
        }
        // The key travels as a string literal too, and the engine converts
        // it on the way in. A key an `int` column cannot hold is not caught
        // by the alias query on a table this plan creates — there is no
        // table to ask yet — so the accepted plan failed at its first
        // insert. Checked here, by the kind the column reads back as: an
        // integer key is digits with an optional sign, a `bit` key one of
        // its four spellings, and any text is a text key (DECISIONS 99).
        if let Some(pk) = &table.primary_key
            && let [key_column] = pk.columns.as_slice()
            && let Some(base) = base_of(key_column.raw())
        {
            let kind = ValueKind::of(&base);
            for key in data.rows.keys() {
                let text = key.as_str().trim();
                let fits = match kind {
                    ValueKind::Int => {
                        // SQL Server accepts ASCII spaces after a sign in
                        // quoted numeric keys, but rejects tabs and newlines.
                        let digits = text
                            .strip_prefix(['-', '+'])
                            .map_or(text, |s| s.trim_start_matches(' '));
                        let shaped =
                            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
                        // And within the type: `300` is an integer no `tinyint`
                        // holds, and the engine refuses the insert the same way.
                        shaped
                            && format!("{}{digits}", if text.starts_with('-') { "-" } else { "" })
                                .parse::<i128>()
                                .is_ok_and(|n| {
                                    int_range(&base).is_none_or(|(lo, hi)| (lo..=hi).contains(&n))
                                        && (i128::from(i64::MIN)..=i128::from(i64::MAX))
                                            .contains(&n)
                                })
                    }
                    ValueKind::Bool => {
                        matches!(text, "0" | "1")
                            || text.eq_ignore_ascii_case("true")
                            || text.eq_ignore_ascii_case("false")
                    }
                    ValueKind::Text => key_shape(&base, text).is_none(),
                };
                if !fits {
                    errs.push(invalid(format!(
                        "row key `{key}` cannot be a `{base}`, the type of the key column \
                         `{key_column}`: the engine would refuse the insert — {}",
                        match kind {
                            ValueKind::Int =>
                                "an integer key is digits, with an optional sign, \
                                               within what the type holds",
                            ValueKind::Bool => "a `bit` key is `0`, `1`, `true` or `false`",
                            ValueKind::Text => key_shape(&base, text).unwrap_or_default(),
                        },
                        key_column = key_column.shown(),
                        key = pbps_model::escape::Escaped(&key.to_string()),
                    )));
                }
            }
        }
        for (key, row) in &data.rows {
            for (column, value) in &row.0 {
                let Some(base) = base_of(column.raw()) else {
                    continue;
                };
                if let Some((what, why)) = unholdable(&base) {
                    errs.push(invalid(format!(
                        "row `{key}` sets `{column}`, {what}, which a `data:` block cannot \
                         hold: {why} — leave the column out of the row",
                        column = column.shown(),
                        key = pbps_model::escape::Escaped(&key.to_string()),
                    )));
                    continue;
                }
                let kind = ValueKind::of(&base);
                let agrees = matches!(
                    (kind, value),
                    (_, Value::Null)
                        | (ValueKind::Bool, Value::Bool(_))
                        | (ValueKind::Int, Value::Int(_))
                        | (ValueKind::Text, Value::Text(_))
                );
                if !agrees {
                    let spelling = match kind {
                        ValueKind::Bool => "`true` or `false`",
                        ValueKind::Int => "a bare integer",
                        ValueKind::Text => "a quoted string",
                    };
                    errs.push(invalid(format!(
                        "row `{key}` sets `{column}` to {value}, {}, but `{base}` reads back as \
                         {}: the declaration would disagree with its own database on every \
                         plan — write it as {spelling}",
                        value.kind(),
                        kind.name(),
                        column = column.shown(),
                        key = pbps_model::escape::Escaped(&key.to_string()),
                    )));
                }
                // The right kind, but not a value the type holds: the kind
                // check cannot see it, the spelling probe asks the engine only
                // about text, and the insert would fail at apply (DECISIONS 104).
                if let Value::Int(n) = value
                    && let Some((lo, hi)) = int_range(&base)
                    && !(lo..=hi).contains(&i128::from(*n))
                {
                    errs.push(invalid(format!(
                        "row `{key}` sets `{column}` to {n}, but `{base}` holds {lo} to {hi}: the \
                         engine would refuse the insert",
                        column = column.shown(),
                        key = pbps_model::escape::Escaped(&key.to_string()),
                    )));
                }
            }
        }
    }

    for (name, computed) in &table.computed {
        if let Err(e) = ident::quote(name.raw()) {
            errs.push(e);
        }
        if table.columns.contains_key(name) {
            errs.push(invalid(format!(
                "`{name}` is both a column and a computed column",
                name = name.shown(),
            )));
        }
        if computed.expression.trim().is_empty() {
            errs.push(invalid(format!(
                "computed column `{name}` has an empty expression",
                name = name.shown(),
            )));
        }
        // Measured on 17.0: 8183, "Only UNIQUE or PRIMARY KEY constraints can
        // be created on computed columns, while CHECK, FOREIGN KEY, and NOT
        // NULL constraints require that computed columns be persisted".
        if computed.not_null && !computed.persisted {
            errs.push(invalid(format!(
                "computed column `{name}` is `not_null` but not `persisted`, and SQL Server holds \
                 NOT NULL on persisted computed columns only",
                name = name.shown(),
            )));
        }
    }

    if let Some(pk) = &table.primary_key {
        if let Some(n) = &pk.name
            && let Err(e) = ident::quote(n.raw())
        {
            errs.push(e);
        }
        errs.extend(key_columns(
            "primary key",
            &pk.columns,
            table,
            Computed::Refused,
        ));
        for c in &pk.columns {
            if table.columns.get(c).is_some_and(|c| c.nullable) {
                errs.push(invalid(format!(
                    "primary key column `{c}` is nullable; a primary key column must be NOT NULL",
                    c = c.shown(),
                )));
            }
        }
    }

    for (n, u) in &table.unique {
        if let Err(e) = ident::quote(n.raw()) {
            errs.push(e);
        }
        errs.extend(key_columns(
            &format!("unique constraint `{n}`", n = n.shown(),),
            &u.columns,
            table,
            Computed::Allowed,
        ));
    }

    for (n, fk) in &table.foreign_keys {
        if let Err(e) = ident::quote(n.raw()) {
            errs.push(e);
        }
        errs.extend(key_columns(
            &format!("foreign key `{n}`", n = n.shown(),),
            &fk.columns,
            table,
            Computed::Refused,
        ));
        if fk.columns.len() != fk.references_columns.len() {
            errs.push(invalid(format!(
                "foreign key `{n}` has {} column(s) but references {}; the two sides must line up",
                fk.columns.len(),
                fk.references_columns.len(),
                n = n.shown(),
            )));
        }
        if fk.references_columns.is_empty() {
            errs.push(invalid(format!(
                "foreign key `{n}` names no columns on the referenced table",
                n = n.shown(),
            )));
        }
        // PostgreSQL's action: SQL Server has no `RESTRICT`, and `no_action`
        // checks later, so it is refused rather than mapped (DEC-1633.1).
        for (side, action) in [("on_delete", fk.on_delete), ("on_update", fk.on_update)] {
            if action == pbps_model::ReferentialAction::Restrict {
                errs.push(invalid(format!(
                    "foreign key `{n}` is `{side}: restrict`, a PostgreSQL action; SQL Server \
                     has no RESTRICT, so declare `no_action`, which it checks at the end of the \
                     statement instead",
                    n = n.shown(),
                )));
            }
        }
    }

    for (n, c) in &table.checks {
        if let Err(e) = ident::quote(n.raw()) {
            errs.push(e);
        }
        if c.expression.trim().is_empty() {
            errs.push(invalid(format!(
                "check constraint `{n}` has an empty expression",
                n = n.shown(),
            )));
        }
    }

    for (n, idx) in &table.indexes {
        if let Err(e) = ident::quote(n.raw()) {
            errs.push(e);
        }
        // An expression key is PostgreSQL's (DEC-1169.2): SQL Server indexes a
        // computed column instead (#1174).
        for key in &idx.columns {
            if let Some(expression) = key.key.expression() {
                errs.push(invalid(format!(
                    "index `{n}` has the expression key `{expression}`, and SQL Server indexes \
                     only columns",
                    n = n.shown(),
                    expression = pbps_model::escape::Escaped(expression),
                )));
            }
        }
        let keys: Vec<ColumnName> = idx
            .columns
            .iter()
            .filter_map(|c| c.key.column().cloned())
            .collect();
        errs.extend(key_columns(
            &format!("index `{n}`", n = n.shown(),),
            &keys,
            table,
            Computed::Allowed,
        ));
        if keys.len() > MAX_INDEX_KEY_COLUMNS {
            errs.push(invalid(format!(
                "index `{n}` has {} key columns; SQL Server allows at most {MAX_INDEX_KEY_COLUMNS}",
                keys.len(),
                n = n.shown(),
            )));
        }
        for inc in &idx.include {
            if !table.columns.contains_key(inc) && !table.computed.contains_key(inc) {
                errs.push(invalid(format!(
                    "index `{n}` includes `{inc}`, which is not a column of this table",
                    inc = inc.shown(),
                    n = n.shown(),
                )));
            }
            if keys.contains(inc) {
                errs.push(invalid(format!(
                    "index `{n}` has `{inc}` both as a key column and as an included column",
                    inc = inc.shown(),
                    n = n.shown(),
                )));
            }
        }
        if idx.filter.as_ref().is_some_and(|f| f.trim().is_empty()) {
            errs.push(invalid(format!(
                "index `{n}` has an empty filter expression",
                n = n.shown(),
            )));
        }
        // PostgreSQL's words (DEC-1169.1): SQL Server builds every index this model
        // holds as a B-tree, and has no operator classes to choose among.
        if !idx.method.is_btree() {
            errs.push(invalid(format!(
                "index `{n}` uses the `{}` method, which SQL Server does not have",
                idx.method.as_str(),
                n = n.shown(),
            )));
        }
        errs.extend(operator_classes(
            &format!("index `{n}`", n = n.shown()),
            idx,
        ));
        // The engine's rules for the clustered index, which is the table's
        // rows rather than a copy of some of them — so every column is in it
        // already and it covers every row. Measured on 17.0: `INCLUDE` is
        // refused (10601) and a `WHERE` is a syntax error.
        if table.index_is_clustered(n.raw()) {
            if !idx.include.is_empty() {
                errs.push(invalid(format!(
                    "index `{n}` is the clustered index, which cannot have INCLUDE columns: it \
                     holds every column already",
                    n = n.shown(),
                )));
            }
            if idx.filter.is_some() {
                errs.push(invalid(format!(
                    "index `{n}` is the clustered index, which cannot be filtered: it holds \
                     every row",
                    n = n.shown(),
                )));
            }
        }
    }

    errs
}

/// Whether a key may name a computed column (#1174).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Computed {
    /// An index or unique constraint: the engine indexes a computed column
    /// whose expression is deterministic, and refuses one that is not at
    /// create, inside the transaction.
    Allowed,
    /// A primary or foreign key, which needs the column `PERSISTED` and, for
    /// a key, `NOT NULL`, and which a reference row keyed by it could not
    /// write. Not held yet.
    Refused,
}

/// The checks shared by every construct that builds a key out of columns.
/// What the engine takes for `PERIOD FOR SYSTEM_TIME` and its history
/// (#1176, measured on 17.0): two distinct `datetime2` columns, not nullable,
/// the engine's to write. A default is accepted, and kept.
fn system_time(
    name: &TableName,
    table: &Table,
    st: &pbps_model::SystemTime,
    sources: pbps_model::diagnostic::ColumnSources<'_>,
) -> Vec<DialectError> {
    let mut errs = Vec::new();
    if st.start == st.end {
        errs.push(invalid(format!(
            "`system_time` names `{}` as both the start and the end of its period; name two \
             columns",
            st.start.shown()
        )));
    }
    for (role, column) in [("start", &st.start), ("end", &st.end)] {
        let Some(col) = table.columns.get(column) else {
            errs.push(invalid(format!(
                "`system_time` names `{column}` as its period's {role}, but no column of that \
                 name is declared; declare it under `columns:` as `datetime2`, not nullable",
                column = column.shown(),
            )));
            continue;
        };
        // The engine refuses any other type, `datetime` too (Msg 13501).
        if col.ty.base != "datetime2" {
            errs.push(invalid(format!(
                "column `{column}` is the period's {role}, which SQL Server requires to be \
                 `datetime2`, not `{}`",
                col.ty.shown(),
                column = column.shown(),
            )));
        }
        if col.nullable {
            errs.push(invalid(format!(
                "column `{column}` is the period's {role}, which is never NULL; declare it \
                 `nullable: false`",
                column = column.shown(),
            )));
        }
        if sources
            .get(column.raw(), col)
            .iter()
            .any(|source| match source {
                pbps_model::ValueSource::Identity(_) => true,
                // Refused on this engine by name, above.
                pbps_model::ValueSource::None
                | pbps_model::ValueSource::Default(_)
                | pbps_model::ValueSource::Sequence(_)
                | pbps_model::ValueSource::Generated(_) => false,
            })
        {
            errs.push(invalid(format!(
                "column `{column}` is the period's {role}, which the engine writes, so it \
                 cannot also be an identity",
                column = column.shown(),
            )));
        }
    }
    // One precision for both: the engine refuses two (13513), and reads an
    // omitted one as 7 (measured on 17.0).
    let precision = |column: &str| {
        table.columns.get(column).map(|c| match c.ty.args.first() {
            Some(pbps_model::TypeArg::Int(p)) => *p,
            _ => 7,
        })
    };
    if let (Some(start), Some(end)) = (precision(st.start.raw()), precision(st.end.raw()))
        && start != end
    {
        errs.push(invalid(format!(
            "the period's columns `{}` and `{}` are `datetime2({start})` and `datetime2({end})`, \
             and SQL Server requires one precision for both",
            st.start.shown(),
            st.end.shown()
        )));
    }
    // Every write to a row writes history, and the period's columns are the
    // engine's: rows are not this slice's to manage (#1177).
    if table.data.is_some() {
        errs.push(invalid(
            "a table with `system_time` cannot declare `data:` rows yet: every row written \
             also writes its period and its history",
        ));
    }
    if let Some(v) = &st.versioning {
        // A period alone needs none (measured on 17.0).
        if table.primary_key.is_none() {
            errs.push(invalid(
                "a system-versioned table must have a primary key (SQL Server refuses it \
                 otherwise, 13553); declare one, or leave `versioning` out for the period alone",
            ));
        }
        for part in [&v.history.schema, &v.history.name] {
            if let Err(e) = ident::quote(part) {
                errs.push(e);
            }
        }
        if &v.history == name {
            errs.push(invalid(format!(
                "`system_time` names `{name}` itself as its history table; name another table",
                name = name.shown()
            )));
        }
        // Its index is `ix_` and the name, which the engine cuts at 127
        // characters (measured on 17.0): a longer name has no index name it
        // could read back as the engine's own. Counted as `sysname` counts,
        // in UTF-16 units, as `ident::quote` does: an emoji is two.
        if v.history.name.encode_utf16().count() > 124 {
            errs.push(invalid(format!(
                "history table `{}` has a name longer than 124 characters (UTF-16 units, as \
                 SQL Server counts them), which leaves its index, `ix_` and the name, no room in \
                 SQL Server's 128; name it shorter",
                v.history.shown()
            )));
        }
        // The engine keeps history for at most 1000 years, in any unit
        // (13749 beyond, measured on 17.0 by bisection).
        if let Some(r) = &v.retention {
            let most = match r.unit {
                pbps_model::RetentionUnit::Day => 365_242,
                pbps_model::RetentionUnit::Week => 52_177,
                pbps_model::RetentionUnit::Month => 12_000,
                pbps_model::RetentionUnit::Year => 1_000,
            };
            if r.count > most {
                errs.push(invalid(format!(
                    "a history retention of {r} is longer than SQL Server keeps: at most 1000 \
                     years, which is {most} in this unit"
                )));
            }
        }
    }
    errs
}

/// The foreign keys of `table` that reference a column the referenced table does
/// not declare (#3348), as this dialect refuses them.
pub(crate) fn undeclared_references(
    table: &Table,
    schema: &pbps_model::Schema,
) -> Vec<DialectError> {
    table
        .undeclared_foreign_key_references(schema)
        .into_iter()
        .map(invalid)
        .collect()
}

fn key_columns(
    what: &str,
    columns: &[ColumnName],
    table: &Table,
    computed: Computed,
) -> Vec<DialectError> {
    let mut errs = Vec::new();
    if columns.is_empty() {
        errs.push(invalid(format!("{what} names no columns")));
    }
    let mut seen = Vec::new();
    for c in columns {
        match table.columns.get(c) {
            // Its type is the engine's to infer, so whether it can be a key
            // is the engine's to say.
            None if table.computed.contains_key(c) && computed == Computed::Allowed => {}
            None if table.computed.contains_key(c) => errs.push(invalid(format!(
                "{what} uses the computed column `{c}`, and a key over a computed column is not \
                 held yet",
                c = c.shown(),
            ))),
            None => errs.push(invalid(format!(
                "{what} references `{c}`, which is not a column of this table",
                c = c.shown(),
            ))),
            Some(col) if !types::is_indexable(&col.ty) => errs.push(invalid(format!(
                "{what} uses `{c}`, whose type `{}` cannot be part of a key",
                col.ty.shown(),
                c = c.shown(),
            ))),
            Some(_) => {}
        }
        if seen.contains(&c) {
            errs.push(invalid(format!("{what} names `{c}` twice", c = c.shown(),)));
        }
        seen.push(c);
    }
    errs
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::{
        CheckConstraint, Column, ColumnType, ForeignKey, Identity, Index, IndexColumn, IndexMethod,
        PrimaryKey, UniqueConstraint,
    };

    fn ty(s: &str) -> ColumnType {
        s.parse().unwrap()
    }

    fn base_table() -> (TableName, Table) {
        let mut t = Table::default();
        t.columns
            .insert("id".into(), Column::new(ty("bigint")).not_null());
        t.columns
            .insert("email".into(), Column::new(ty("nvarchar(255)")));
        t.columns
            .insert("body".into(), Column::new(ty("nvarchar(max)")));
        (TableName::new("dbo", "customer"), t)
    }

    fn messages(errs: &[DialectError]) -> String {
        errs.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_well_formed_table_produces_no_errors() {
        let (name, mut t) = base_table();
        t.primary_key = Some(PrimaryKey {
            name: Some("pk_customer".into()),
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        t.unique.insert(
            "uq_email".into(),
            UniqueConstraint {
                columns: vec!["email".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        assert_eq!(messages(&table(&name, &t)), "");
    }

    /// #1450: SQL Server refuses a CHECK over a non-persisted computed column
    /// (1764). Whether a check reads one is the engine's to say, so validation
    /// refuses none of them and notes each one that may.
    #[test]
    fn a_check_that_may_read_an_unpersisted_computed_column_is_noted_not_refused() {
        let computed = |persisted: bool| pbps_model::ComputedColumn {
            expression: "LEN(a) * 2".into(),
            persisted,
            not_null: false,
        };
        let mut table = Table::default();
        table.columns.insert(
            "a".into(),
            Column::new("varchar(10)".parse().unwrap()).not_null(),
        );
        // Named like a built-in function and a type, as measured on 17.0.
        table.computed.insert("len".into(), computed(false));
        table.computed.insert("int".into(), computed(false));
        table.computed.insert("p".into(), computed(true));
        let with = |expression: &str| {
            let mut t = table.clone();
            t.checks.insert(
                "ck".into(),
                pbps_model::CheckConstraint {
                    expression: expression.into(),
                },
            );
            let mut schema = pbps_model::Schema::default();
            schema.tables.insert("dbo.t".parse().unwrap(), t);
            schema
        };
        let errors = |schema: &pbps_model::Schema| {
            schema
                .tables
                .iter()
                .flat_map(|(name, t)| super::table(name, t))
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        };

        // No check is refused: the engine accepted the first two and refused
        // the last two, and validation cannot tell them apart.
        for expression in [
            "LEN(a) > 0",
            "CAST(LEFT(a, 1) AS int) >= 0",
            "len > 0",
            "[int] > 0",
            "p > 0",
            "a <> 'len'",
        ] {
            let schema = with(expression);
            assert!(
                errors(&schema).is_empty(),
                "{expression}: {:?}",
                errors(&schema)
            );
        }

        // A note for each check that may read one, naming it and the remedy.
        for (expression, column) in [
            ("len > 0", "len"),
            ("[int] > 0", "int"),
            ("LEN(a) > 0", "len"),
        ] {
            let notes = checks_over_computed_columns(&with(expression));
            assert!(
                notes.iter().any(|n| n.contains(&format!(
                    "check constraint `ck` may read the computed column `{column}`, which is not `persisted`"
                )) && n.contains(&format!("declare `{column}` with `persisted: true`"))
                    && n.contains("plan --dev")),
                "{expression}: {notes:?}"
            );
        }
        // What `validate` prints: the dialect's own declaration notes.
        assert!(
            crate::Mssql
                .declaration_notes(&with("len > 0"))
                .iter()
                .any(|n| n.contains("may read the computed column `len`"))
        );
        // Shared notes are already prose; every writer preserves this spelling.
        let mut odd = pbps_model::Schema::default();
        odd.tables.insert(
            TableName::new("dbo", "a\\b"),
            with("len > 0").tables.into_values().next().unwrap(),
        );
        assert!(
            checks_over_computed_columns(&odd)
                .iter()
                .any(|n| n.starts_with("dbo.a\\\\b: check constraint `ck`")),
            "{:?}",
            checks_over_computed_columns(&odd)
        );
        // None over a persisted one, a plain column, or a literal.
        for expression in ["p > 0", "a > 0", "a <> 'len'"] {
            let notes = checks_over_computed_columns(&with(expression));
            assert!(notes.is_empty(), "{expression}: {notes:?}");
        }
    }

    #[test]
    fn insensitive_catalog_spellings_of_unpersisted_computed_columns_are_noted() {
        let declared = |column: &str, expression: &str, persisted: bool| {
            let mut table = Table::default();
            table
                .columns
                .insert("other".into(), Column::new("int".parse().unwrap()));
            table.computed.insert(
                column.into(),
                pbps_model::ComputedColumn {
                    expression: "other + 1".into(),
                    persisted,
                    not_null: false,
                },
            );
            table.checks.insert(
                "ck".into(),
                pbps_model::CheckConstraint {
                    expression: expression.into(),
                },
            );
            Schema {
                tables: [("dbo.t".parse().unwrap(), table)].into(),
                ..Schema::default()
            }
        };
        for (column, expression) in [
            ("café", "cafe > 0"),
            ("cafe", "café > 0"),
            ("café", "[CAFE] > 0"),
            ("café", "\"cafe\" > 0"),
            ("café", "cafe\u{301} > 0"),
            ("ｃａｆｅ", "cafe > 0"),
            ("cafe", "ｃａｆｅ > 0"),
            ("かたかな", "カタカナ > 0"),
            ("カタカナ", "かたかな > 0"),
            ("ｶﾀｶﾅ", "カタカナ > 0"),
            ("が", "[ｶﾞ] > 0"),
            ("café]x", "[cafe]]x] > 0"),
            ("café\"x", "\"cafe\"\"x\" > 0"),
            // These collation equivalences have no NFKD decomposition.
            ("ł", "l > 0"),
            ("l", "ł > 0"),
            ("æ", "ae > 0"),
            ("ß", "ss > 0"),
        ] {
            // The broader rule must remain local to the advisory.
            assert!(!crate::Mssql.may_name(expression, column));
            let schema = declared(column, expression, false);
            let notes = crate::Mssql.declaration_notes(&schema);
            assert_eq!(notes.len(), 1, "{column}, {expression}: {notes:?}");
            assert!(notes[0].contains(&format!("may read the computed column `{column}`")));
            assert!(notes[0].contains("1764"));
            assert!(notes[0].contains("persisted: true"));
            assert!(
                super::table(
                    &"dbo.t".parse().unwrap(),
                    schema.tables.values().next().unwrap()
                )
                .is_empty()
            );
            assert!(
                crate::Mssql
                    .declaration_notes(&declared(column, expression, true))
                    .is_empty()
            );
        }
        for (column, expression) in [
            ("café", "other > 0"),
            ("café", "cafeteria > 0"),
            ("café", "decafe > 0"),
            ("café", "cafe_other > 0"),
            ("café", "other <> N'cafe'"),
            ("cafe", "other <> N'café'"),
            ("café", "other > 0 /* cafe */"),
            ("cafe", "other > 0 -- café"),
            ("ł", "N'l' <> N''"),
        ] {
            let notes = crate::Mssql.declaration_notes(&declared(column, expression, false));
            assert!(notes.is_empty(), "{column}, {expression}: {notes:?}");
        }
    }

    #[test]
    fn width_folding_keeps_original_identifier_escape_boundaries() {
        for (column, expression) in [
            ("café］]x", "[cafe］]]x] > 0"),
            ("café＂\"x", "\"cafe＂\"\"x\" > 0"),
            ("café＇x", "[cafe＇x] > 0"),
        ] {
            assert!(
                check_may_read_computed(expression, column),
                "{column}: {expression}"
            );
            assert!(!check_may_read_computed("other > 0", column));
            assert!(!check_may_read_computed("other <> N'cafe］]x'", column));
        }
    }

    /// A computed column needs a name of its own and an expression; `not_null`
    /// needs `persisted` (8183); an index or unique constraint may be over
    /// one, and a primary or foreign key may not yet (#1174).
    #[test]
    fn a_computed_column_is_validated_as_its_own_kind() {
        let computed =
            |expression: &str, persisted: bool, not_null: bool| pbps_model::ComputedColumn {
                expression: expression.into(),
                persisted,
                not_null,
            };
        let found = |t: &Table| {
            super::table(&"dbo.t".parse().unwrap(), t)
                .into_iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        };
        let mut table = Table::default();
        table
            .columns
            .insert("a".into(), Column::new("int".parse().unwrap()).not_null());
        table
            .computed
            .insert("c".into(), computed("a * 2", true, true));
        table.indexes.insert(
            "ix_c".into(),
            pbps_model::Index {
                columns: vec![pbps_model::IndexColumn {
                    key: pbps_model::IndexKey::Column("c".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: Vec::new(),
                unique: true,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        table.unique.insert(
            "uq_c".into(),
            pbps_model::UniqueConstraint {
                columns: vec!["c".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        assert!(found(&table).is_empty(), "{:?}", found(&table));
        for (bad, why) in [
            (computed("", false, false), "empty expression"),
            (computed("a * 2", false, true), "not `persisted`"),
        ] {
            let mut t = table.clone();
            t.computed.insert("c".into(), bad);
            assert!(found(&t).iter().any(|m| m.contains(why)), "{:?}", found(&t));
        }
        let mut clash = table.clone();
        clash
            .computed
            .insert("a".into(), computed("1", false, false));
        assert!(
            found(&clash)
                .iter()
                .any(|m| m.contains("both a column and a computed column"))
        );
        let mut keyed = table.clone();
        keyed.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["c".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        assert!(
            found(&keyed)
                .iter()
                .any(|m| m.contains("key over a computed column")),
            "{:?}",
            found(&keyed)
        );
    }

    /// A generated column is PostgreSQL's in this model, and is refused on
    /// SQL Server by name (DEC-1168.1).
    #[test]
    fn a_generated_column_is_refused_on_sql_server() {
        let mut table = Table::default();
        table
            .columns
            .insert("a".into(), Column::new("int".parse().unwrap()));
        let mut b = Column::new("int".parse().unwrap());
        b.value_source = pbps_model::ValueSource::Generated(pbps_model::Generated {
            expression: "a * 2".into(),
            stored: true,
        });
        let found = |t: &Table| {
            super::table(&"dbo.t".parse().unwrap(), t)
                .into_iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        };
        assert!(found(&table).is_empty());
        table.columns.insert("b".into(), b);
        let refused = found(&table);
        assert!(
            refused.iter().any(|m| m.contains("generated column")),
            "{refused:?}"
        );
    }

    /// A `serial` is PostgreSQL's in this model, and is refused on SQL Server
    /// by name, pointing at the identity that numbers a column there (#1631).
    #[test]
    fn a_serial_column_is_refused_on_sql_server() {
        let mut table = Table::default();
        table
            .columns
            .insert("a".into(), Column::new("int".parse().unwrap()).not_null());
        let found = |t: &Table| {
            super::table(&"dbo.t".parse().unwrap(), t)
                .into_iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        };
        assert!(found(&table).is_empty());
        table.columns.get_mut("a").unwrap().value_source =
            pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence::serial());
        let refused = found(&table);
        assert!(
            refused
                .iter()
                .any(|m| m.contains("`serial`") && m.contains("identity")),
            "{refused:?}"
        );
    }

    /// A replica identity is PostgreSQL's, and is refused on SQL Server by
    /// name; a table without one is unchanged (#1444).
    #[test]
    fn a_replica_identity_is_refused_on_sql_server() {
        let mut table = Table::default();
        table
            .columns
            .insert("a".into(), Column::new("int".parse().unwrap()));
        let found = |t: &Table| {
            super::table(&"dbo.t".parse().unwrap(), t)
                .into_iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        };
        assert!(found(&table).is_empty());
        table.replica_identity = Some(pbps_model::ReplicaIdentity::Full);
        let refused = found(&table);
        assert!(
            refused.iter().any(|m| m.contains("`replica_identity`")),
            "{refused:?}"
        );
    }

    /// #1633: `restrict` is PostgreSQL's, and refused on SQL Server on delete
    /// and on update, each by name, rather than read as `no_action`.
    #[test]
    fn a_restrict_foreign_key_action_is_refused_on_sql_server() {
        use pbps_model::ReferentialAction::{NoAction, Restrict};
        let keyed = |on_delete, on_update| {
            let mut table = Table::default();
            table
                .columns
                .insert("a".into(), Column::new("int".parse().unwrap()).not_null());
            table.foreign_keys.insert(
                "fk_t".into(),
                pbps_model::ForeignKey {
                    columns: vec!["a".into()],
                    references_table: "dbo.p".parse().unwrap(),
                    references_columns: vec!["id".into()],
                    on_delete,
                    on_update,
                },
            );
            super::table(&"dbo.t".parse().unwrap(), &table)
                .into_iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        };
        let refused = keyed(Restrict, NoAction);
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].contains("`on_delete: restrict`"), "{refused:?}");
        let refused = keyed(NoAction, Restrict);
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].contains("`on_update: restrict`"), "{refused:?}");
        assert_eq!(keyed(Restrict, Restrict).len(), 2);
        // Negative: `no_action` passes.
        assert!(keyed(NoAction, NoAction).is_empty());
    }

    /// Range partitioning is PostgreSQL's in this model, and refused on SQL
    /// Server by name, on a parent and on a partition (#1170).
    #[test]
    fn range_partitioning_is_refused_on_sql_server() {
        let found = |t: &Table| {
            super::table(&"dbo.t".parse().unwrap(), t)
                .into_iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        };
        let mut parent = Table::default();
        parent
            .columns
            .insert("a".into(), Column::new("int".parse().unwrap()));
        assert!(found(&parent).is_empty());
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["a".into()],
            strategy: Default::default(),
        });
        let partition = Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: "dbo.p".parse().unwrap(),
                bound: pbps_model::PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Default::default()
        };
        for t in [&parent, &partition] {
            let refused = found(t);
            assert!(
                refused
                    .iter()
                    .any(|m| m.contains("`partition_by` and `partitions`")),
                "{refused:?}"
            );
        }
    }

    /// Storage parameters are PostgreSQL's, and are refused on SQL Server by
    /// name (#1441).
    #[test]
    fn storage_parameters_are_refused_on_sql_server() {
        let mut table = Table::default();
        table
            .columns
            .insert("a".into(), Column::new("int".parse().unwrap()));
        let found = |t: &Table| {
            super::table(&"dbo.t".parse().unwrap(), t)
                .into_iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        };
        assert!(found(&table).is_empty());
        table
            .storage_parameters
            .insert("fillfactor".into(), "70".into());
        let refused = found(&table);
        assert!(
            refused.iter().any(|m| m.contains("`storage_parameters`")),
            "{refused:?}"
        );
        // And an index's (#1442).
        table.storage_parameters.clear();
        table.indexes.insert(
            "ix".into(),
            pbps_model::Index {
                columns: vec![pbps_model::IndexColumn {
                    key: pbps_model::IndexKey::Column("a".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: Vec::new(),
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: [("fillfactor".to_owned(), "70".to_owned())].into(),
                filegroup: None,
            },
        );
        let refused = found(&table);
        assert!(
            refused
                .iter()
                .any(|m| m.contains("index `ix` declares `storage_parameters`")),
            "{refused:?}"
        );
        // And an unlogged table (#1443).
        table.indexes.clear();
        table.unlogged = true;
        let refused = found(&table);
        assert!(
            refused.iter().any(|m| m.contains("`unlogged`")),
            "{refused:?}"
        );
    }

    /// A period and its history are validated as the engine would take them
    /// (#1176, measured on 17.0): two distinct declared `datetime2` columns,
    /// not nullable, no identity; no `data:` rows; a history other than the
    /// table itself. Each is refused by name, and a valid one is clean.
    #[test]
    fn a_period_is_held_to_what_sql_server_takes() {
        use pbps_model::{SystemTime, SystemVersioning};
        let valid = || {
            let mut table = Table::default();
            table
                .columns
                .insert("id".into(), Column::new("int".parse().unwrap()).not_null());
            for c in ["vf", "vt"] {
                table.columns.insert(
                    c.into(),
                    Column::new("datetime2(7)".parse().unwrap()).not_null(),
                );
            }
            table.primary_key = Some(pbps_model::PrimaryKey {
                name: Some("pk_t".into()),
                columns: vec!["id".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            });
            // A default on a period column is accepted by the engine, and kept.
            table.columns.get_mut("vf").unwrap().value_source =
                pbps_model::ValueSource::Default("SYSUTCDATETIME()".into());
            table.system_time = Some(SystemTime {
                start: "vf".into(),
                end: "vt".into(),
                hidden: true,
                versioning: Some(SystemVersioning {
                    history: "hist.t_history".parse().unwrap(),
                    retention: Some("6 months".parse().unwrap()),
                }),
            });
            table
        };
        let found = |t: &Table| {
            super::table(&"dbo.t".parse().unwrap(), t)
                .into_iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        };
        fn st(t: &mut Table) -> &mut SystemTime {
            t.system_time.as_mut().unwrap()
        }
        assert!(found(&valid()).is_empty(), "{:?}", found(&valid()));
        // An omitted precision is 7, the same as a declared one.
        let mut bare = valid();
        bare.columns.get_mut("vf").unwrap().ty = "datetime2".parse().unwrap();
        assert!(found(&bare).is_empty(), "{:?}", found(&bare));
        // A name of 124 UTF-16 units leaves `ix_` room, in emoji too.
        let mut paired = valid();
        st(&mut paired).versioning.as_mut().unwrap().history =
            TableName::new("hist", "\u{1F600}".repeat(62));
        assert!(found(&paired).is_empty(), "{:?}", found(&paired));
        // A name of 124 characters leaves `ix_` room.
        let mut longest = valid();
        st(&mut longest).versioning.as_mut().unwrap().history =
            TableName::new("hist", "h".repeat(124));
        assert!(found(&longest).is_empty(), "{:?}", found(&longest));
        // A period alone needs no key.
        let mut period_only = valid();
        period_only.primary_key = None;
        st(&mut period_only).versioning = None;
        assert!(found(&period_only).is_empty(), "{:?}", found(&period_only));
        // The longest retention the engine takes, in each unit, is valid.
        for longest in ["365242 days", "52177 weeks", "12000 months", "1000 years"] {
            let mut t = valid();
            st(&mut t).versioning.as_mut().unwrap().retention = Some(longest.parse().unwrap());
            assert!(found(&t).is_empty(), "{longest}: {:?}", found(&t));
        }
        type Break = fn(&mut Table);
        let cases: [(Break, &str); 14] = [
            (|t| st(t).end = "vf".into(), "as both the start and the end"),
            (|t| st(t).end = "missing".into(), "no column of that name"),
            (
                |t| t.columns.get_mut("vt").unwrap().ty = "datetime".parse().unwrap(),
                "`datetime2`, not `datetime`",
            ),
            (
                |t| t.columns.get_mut("vf").unwrap().nullable = true,
                "declare it `nullable: false`",
            ),
            (
                |t| {
                    t.columns.get_mut("vf").unwrap().value_source =
                        pbps_model::ValueSource::Identity(pbps_model::Identity {
                            seed: 1,
                            increment: 1,
                            options: Default::default(),
                        })
                },
                "cannot also be an identity",
            ),
            (
                |t| {
                    t.data = Some(pbps_model::TableData {
                        mode: pbps_model::DataMode::Exact,
                        rows: Default::default(),
                    })
                },
                "cannot declare `data:` rows",
            ),
            (
                |t| st(t).versioning.as_mut().unwrap().history = "dbo.t".parse().unwrap(),
                "itself as its history table",
            ),
            (
                |t| {
                    st(t).versioning.as_mut().unwrap().retention =
                        Some("365243 days".parse().unwrap())
                },
                "longer than SQL Server keeps",
            ),
            (|t| t.primary_key = None, "must have a primary key"),
            (
                |t| {
                    st(t).versioning.as_mut().unwrap().history =
                        TableName::new("hist", "h".repeat(125))
                },
                "longer than 124 characters",
            ),
            (
                |t| {
                    st(t).versioning.as_mut().unwrap().history =
                        TableName::new("hist", "\u{1F600}".repeat(63))
                },
                "longer than 124 characters",
            ),
            (
                |t| t.columns.get_mut("vt").unwrap().ty = "datetime2(3)".parse().unwrap(),
                "requires one precision for both",
            ),
            (
                |t| {
                    st(t).versioning.as_mut().unwrap().retention =
                        Some("2147483648 days".parse().unwrap())
                },
                "which is 365242 in this unit",
            ),
            (
                |t| {
                    st(t).versioning.as_mut().unwrap().history =
                        TableName::new("hist", "a]b".repeat(60))
                },
                "",
            ),
        ];
        for (break_it, says) in cases {
            let mut t = valid();
            break_it(&mut t);
            let refused = found(&t);
            assert!(
                !refused.is_empty() && refused.iter().any(|m| m.contains(says)),
                "{says}: {refused:?}"
            );
        }
    }

    /// A GIN method or an operator class is PostgreSQL's, and is refused on
    /// SQL Server by name; an index with neither is unchanged (DEC-1169.1).
    #[test]
    fn an_index_method_or_operator_class_is_refused_on_sql_server() {
        let mut table = Table::default();
        table
            .columns
            .insert("a".into(), Column::new("int".parse().unwrap()));
        let index = |method: IndexMethod, opclass: Option<&str>| Index {
            columns: vec![IndexColumn {
                key: pbps_model::IndexKey::Column("a".into()),
                descending: false,
                opclass: opclass.map(|c| c.parse().unwrap()),
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: Vec::new(),
            unique: false,
            filter: None,
            method,
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let messages = |ix: Index| {
            let mut t = table.clone();
            t.indexes.insert("ix".into(), ix);
            super::table(&"dbo.t".parse().unwrap(), &t)
                .into_iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        };
        assert!(messages(index(IndexMethod::Btree, None)).is_empty());
        let gin = messages(index(IndexMethod::Gin, None));
        assert!(gin.iter().any(|m| m.contains("`gin` method")), "{gin:?}");
        let mut expression = index(IndexMethod::Btree, None);
        expression.columns[0].key = pbps_model::IndexKey::Expression("a + 1".into());
        let expression = messages(expression);
        assert!(
            expression
                .iter()
                .any(|m| m.contains("indexes only columns")),
            "{expression:?}"
        );
        // A qualified class is PostgreSQL's too, refused the same way.
        let qualified = messages(index(IndexMethod::Btree, Some("ext.int4_ops")));
        assert!(
            qualified
                .iter()
                .any(|m| m.contains("`ext.int4_ops`") && m.contains("no operator classes")),
            "{qualified:?}"
        );
        // A class's own options are PostgreSQL's too (#2449 PR R2), refused by name; a
        // BRIN index and its class are refused with them.
        let mut options = index(IndexMethod::Brin, Some("int4_bloom_ops"));
        options.columns[0]
            .opclass_parameters
            .insert("false_positive_rate".into(), "0.01".into());
        let options = messages(options);
        assert!(
            options
                .iter()
                .any(|m| m.contains("operator class parameters")),
            "{options:?}"
        );
        assert!(
            options.iter().any(|m| m.contains("`brin` method")),
            "{options:?}"
        );
        // A key collation is PostgreSQL's, refused by name; Gist likewise.
        let mut collated = index(IndexMethod::Btree, None);
        collated.columns[0].collation = Some("C".to_owned());
        let collated = messages(collated);
        assert!(
            collated.iter().any(|m| m.contains("collates `a` by `C`")),
            "{collated:?}"
        );
        let gist = messages(index(IndexMethod::Gist, None));
        assert!(gist.iter().any(|m| m.contains("`gist` method")), "{gist:?}");
        let brin = messages(index(IndexMethod::Brin, None));
        assert!(brin.iter().any(|m| m.contains("`brin` method")), "{brin:?}");
        let class = messages(index(IndexMethod::Btree, Some("dsc")));
        assert!(
            class
                .iter()
                .any(|m| m.contains("no operator classes") && m.contains("`asc` or `desc`")),
            "{class:?}"
        );
    }

    /// The clustered index holds every row and every column, so SQL Server
    /// refuses a filter and INCLUDE on it (#1178); and the selector must name
    /// something this table declares.
    #[test]
    fn a_clustered_index_can_be_neither_filtered_nor_including() {
        use pbps_model::Clustered;
        let (name, mut t) = base_table();
        let index = |include: Vec<pbps_model::ColumnName>, filter: Option<&str>| Index {
            columns: vec![IndexColumn {
                key: pbps_model::IndexKey::Column("id".into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include,
            unique: false,
            filter: filter.map(Into::into),
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        };
        t.clustered = Some(Clustered::Index("cx".into()));
        t.indexes.insert("cx".into(), index(Vec::new(), None));
        assert_eq!(messages(&table(&name, &t)), "");
        t.indexes
            .insert("cx".into(), index(vec!["email".into()], Some("id > 0")));
        let said = messages(&table(&name, &t));
        assert!(said.contains("cannot have INCLUDE columns"), "{said}");
        assert!(said.contains("cannot be filtered"), "{said}");
        // Negative: the same index, not clustered, is an ordinary filtered
        // covering index.
        t.clustered = None;
        assert_eq!(messages(&table(&name, &t)), "");
        t.clustered = Some(Clustered::Index("cx_missing".into()));
        assert!(messages(&table(&name, &t)).contains("does not declare"));
    }

    /// A filegroup is a SQL Server identifier; the clustered object has none
    /// of its own, since its rows are the table's; and a nonclustered one that
    /// names its table's own is one placement written two ways, which a
    /// read-back would write the shorter of (#2813, DEC-2813.1).
    #[test]
    fn a_filegroup_is_an_identifier_and_the_clustered_object_takes_the_tables() {
        use pbps_model::{Clustered, Filegroup};
        let fg = |n: &str| Some(Filegroup::new(n));
        let (name, mut t) = base_table();
        t.filegroup = fg("fgx");
        t.primary_key = Some(PrimaryKey {
            name: Some("pk_customer".into()),
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        t.unique.insert(
            "uq_email".into(),
            UniqueConstraint {
                columns: vec!["email".into()],
                storage_parameters: Default::default(),
                filegroup: fg("fgy"),
            },
        );
        t.indexes.insert(
            "ix_id".into(),
            Index {
                columns: vec![IndexColumn {
                    key: pbps_model::IndexKey::Column("id".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: Vec::new(),
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: fg("PRIMARY"),
            },
        );
        // Placed apart from the table, on a key, a constraint and an index: fine.
        assert_eq!(messages(&table(&name, &t)), "");
        // Negative: the clustered key has no place of its own.
        t.primary_key.as_mut().unwrap().filegroup = fg("fgy");
        let said = messages(&table(&name, &t));
        assert!(
            said.contains("the primary key is the clustered one"),
            "{said}"
        );
        // Negative: a nonclustered key naming the table's own filegroup, in
        // either case, is refused; and the clustered unique one has none.
        t.primary_key.as_mut().unwrap().filegroup = None;
        t.clustered = Some(Clustered::Heap);
        t.primary_key.as_mut().unwrap().filegroup = fg("FGX");
        let said = messages(&table(&name, &t));
        assert!(said.contains("that its table is on already"), "{said}");
        t.primary_key.as_mut().unwrap().filegroup = None;
        t.clustered = Some(Clustered::Unique("uq_email".into()));
        let said = messages(&table(&name, &t));
        assert!(
            said.contains("unique constraint `uq_email` is the clustered one"),
            "{said}"
        );
        t.clustered = None;
        // Negative: not an identifier.
        for bad in ["", "   ", &"x".repeat(129)] {
            t.filegroup = fg(bad);
            let said = messages(&table(&name, &t));
            assert!(
                said.contains("not a SQL Server identifier"),
                "{bad:?}: {said}"
            );
        }
        t.filegroup = fg(&"x".repeat(128));
        t.unique.clear();
        t.indexes.clear();
        assert_eq!(messages(&table(&name, &t)), "");
    }

    /// The name's length is measured as `ident::quote` measures it, in UTF-16
    /// code units: 65 supplementary-plane characters are 130 units and are
    /// refused here, not later at emit, and 64 are 128 and pass (#2813 review
    /// round 3). Counting `char`s would let the 65 through.
    #[test]
    fn a_filegroup_name_is_measured_in_utf16_units_as_quote_measures_it() {
        let fg = |n: &str| Some(pbps_model::Filegroup::new(n));
        let (name, mut t) = base_table();
        t.unique.clear();
        t.indexes.clear();
        let wide = |n: usize| "\u{1f600}".repeat(n);
        assert!(ident::quote(&wide(65)).is_err() && ident::quote(&wide(64)).is_ok());
        t.filegroup = fg(&wide(65));
        let said = messages(&table(&name, &t));
        assert!(said.contains("not a SQL Server identifier"), "{said}");
        // Negative: the largest name `quote` takes is accepted, here and there.
        t.filegroup = fg(&wide(64));
        assert_eq!(messages(&table(&name, &t)), "");
        // Negative: 128 BMP characters are 128 units, and pass as before.
        t.filegroup = fg(&"\u{4f7f}".repeat(128));
        assert_eq!(messages(&table(&name, &t)), "");
    }

    /// A collation only on the seven character types the engine takes one on
    /// (447 otherwise), and only as a collation name (#1175).
    #[test]
    fn a_collation_is_refused_off_character_types_and_as_a_bad_name() {
        use pbps_model::Collation;
        let (name, mut t) = base_table();
        t.columns.get_mut("email").unwrap().collation =
            Some(Collation::new("Latin1_General_CS_AS"));
        assert_eq!(messages(&table(&name, &t)), "");
        t.columns.get_mut("id").unwrap().collation = Some(Collation::new("Latin1_General_CS_AS"));
        assert!(messages(&table(&name, &t)).contains("takes no collation"));
        t.columns.get_mut("id").unwrap().collation = None;
        t.columns.get_mut("email").unwrap().collation = Some(Collation::new("Latin1 General"));
        assert!(messages(&table(&name, &t)).contains("not a SQL Server collation name"));
    }

    #[test]
    fn a_key_over_a_missing_column_is_reported() {
        let (name, mut t) = base_table();
        t.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["nope".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        let errs = table(&name, &t);
        assert!(
            messages(&errs).contains("not a column of this table"),
            "{}",
            messages(&errs)
        );
    }

    /// The engine refuses a nullable PK column at CREATE time; catching it at
    /// validate time points at the file instead of at a failed apply.
    #[test]
    fn a_nullable_primary_key_column_is_reported() {
        let (name, mut t) = base_table();
        t.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["email".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        assert!(messages(&table(&name, &t)).contains("must be NOT NULL"));
    }

    #[test]
    fn a_key_over_an_unindexable_type_is_reported() {
        let (name, mut t) = base_table();
        t.unique.insert(
            "uq_body".into(),
            UniqueConstraint {
                columns: vec!["body".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        assert!(messages(&table(&name, &t)).contains("cannot be part of a key"));
    }

    #[test]
    fn identity_rules_are_enforced() {
        let (name, mut t) = base_table();
        let mut c = Column::new(ty("nvarchar(10)"));
        c.value_source = pbps_model::ValueSource::Identity(Identity {
            seed: 1,
            increment: 0,
            options: Default::default(),
        });
        t.columns.insert("seq".into(), c);
        let msg = messages(&table(&name, &t));
        assert!(msg.contains("needs an integer type"), "{msg}");
        assert!(msg.contains("cannot be nullable"), "{msg}");
        assert!(msg.contains("never advances"), "{msg}");
    }

    /// A SQL Server IDENTITY has a seed and an increment and nothing else, so
    /// a declared sequence option is refused by name, never dropped (#1921,
    /// DEC-1921.1). The same identity with none is accepted.
    #[test]
    fn an_identity_with_sequence_options_is_refused_on_sql_server() {
        let (name, mut t) = base_table();
        let mut c = Column::new(ty("int")).not_null();
        c.value_source = pbps_model::ValueSource::Identity(Identity::new(1, 1));
        t.columns.insert("seq".into(), c.clone());
        let msg = messages(&table(&name, &t));
        assert!(!msg.contains("min, max, cycle or cache"), "{msg}");
        for options in [
            pbps_model::SequenceOptions {
                max: Some(100),
                ..Default::default()
            },
            pbps_model::SequenceOptions {
                cycle: true,
                ..Default::default()
            },
            pbps_model::SequenceOptions {
                cache: Some(20),
                ..Default::default()
            },
        ] {
            c.value_source = pbps_model::ValueSource::Identity(Identity {
                seed: 1,
                increment: 1,
                options,
            });
            t.columns.insert("seq".into(), c.clone());
            let msg = messages(&table(&name, &t));
            assert!(
                msg.contains("min, max, cycle or cache"),
                "{options:?}: {msg}"
            );
        }
    }

    /// Refused, not converted: the emitter has no types to convert with.
    #[test]
    fn a_binary_cell_or_key_in_a_data_block_is_refused_by_name() {
        use pbps_model::{DataMode, Row, RowKey, TableData, Value};
        let (name, mut t) = base_table();
        t.columns
            .insert("blob".into(), Column::new(ty("varbinary(8)")));
        let mut row = Row::default();
        row.0.insert("blob".into(), Value::Text("0x01".into()));
        t.data = Some(TableData {
            mode: DataMode::Exact,
            rows: [(RowKey::from("1"), row)].into_iter().collect(),
        });
        let msg = messages(&table(&name, &t));
        assert!(msg.contains("`blob`, a binary column"), "{msg}");

        // The same row with the cell left out is fine: no value flows.
        t.data
            .as_mut()
            .unwrap()
            .rows
            .insert(RowKey::from("1"), Row::default());
        assert!(!messages(&table(&name, &t)).contains("binary"));

        // A binary key is refused whatever the rows set.
        t.columns
            .insert("id".into(), Column::new(ty("binary(4)")).not_null());
        t.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        let msg = messages(&table(&name, &t));
        assert!(msg.contains("key its rows by `id`"), "{msg}");
    }

    /// Refused, not normalized: the differ has no column types to normalize
    /// with, and a cell read back as another kind would drift on every plan.
    #[test]
    fn a_cell_of_the_wrong_kind_for_its_column_is_refused_with_the_spelling_that_fits() {
        use pbps_model::{DataMode, Row, RowKey, TableData, Value};
        let (name, mut t) = base_table();
        t.columns
            .insert("code".into(), Column::new(ty("varchar(10)")));
        t.columns.insert("rank".into(), Column::new(ty("int")));
        t.columns.insert("flag".into(), Column::new(ty("bit")));
        let with = |t: &mut Table, cells: Vec<(&str, Value)>| {
            let mut row = Row::default();
            for (c, v) in cells {
                row.0.insert(c.into(), v);
            }
            t.data = Some(TableData {
                mode: DataMode::Exact,
                rows: [(RowKey::from("1"), row)].into_iter().collect(),
            });
        };
        for (column, value, spelling) in [
            ("code", Value::Int(1), "a quoted string"),
            ("code", Value::Bool(true), "a quoted string"),
            ("rank", Value::Text("1".into()), "a bare integer"),
            ("rank", Value::Bool(true), "a bare integer"),
            ("flag", Value::Int(1), "`true` or `false`"),
            ("flag", Value::Text("true".into()), "`true` or `false`"),
        ] {
            with(&mut t, vec![(column, value)]);
            let msg = messages(&table(&name, &t));
            assert!(
                msg.contains(&format!("sets `{column}` to")) && msg.contains(spelling),
                "{column}: {msg}"
            );
        }
        // The kind that reads back, and NULL in any column, pass.
        with(
            &mut t,
            vec![
                ("code", Value::Text("1".into())),
                ("rank", Value::Int(1)),
                ("flag", Value::Bool(true)),
            ],
        );
        let msg = messages(&table(&name, &t));
        assert!(!msg.contains("reads back"), "{msg}");
        with(
            &mut t,
            vec![
                ("code", Value::Null),
                ("rank", Value::Null),
                ("flag", Value::Null),
            ],
        );
        let msg = messages(&table(&name, &t));
        assert!(!msg.contains("reads back"), "{msg}");
    }

    /// The right kind is not enough: `256` is an integer no `tinyint` holds,
    /// and a negative one is the surprise. Keys the same.
    #[test]
    fn an_integer_outside_what_its_column_holds_is_refused_with_the_bounds() {
        use pbps_model::{DataMode, Row, RowKey, TableData, Value};
        let (name, mut t) = base_table();
        t.columns.insert("tiny".into(), Column::new(ty("tinyint")));
        t.columns
            .insert("small".into(), Column::new(ty("smallint")));
        t.columns.insert("wide".into(), Column::new(ty("int")));
        t.columns.insert("big".into(), Column::new(ty("bigint")));
        let with = |t: &mut Table, cells: Vec<(&str, i64)>| {
            let mut row = Row::default();
            for (c, v) in cells {
                row.0.insert(c.into(), Value::Int(v));
            }
            t.data = Some(TableData {
                mode: DataMode::Exact,
                rows: [(RowKey::from("1"), row)].into_iter().collect(),
            });
        };
        with(
            &mut t,
            vec![
                ("tiny", 255),
                ("small", -32768),
                ("wide", 2_147_483_647),
                ("big", i64::MIN),
            ],
        );
        assert!(!messages(&table(&name, &t)).contains("holds"));
        with(
            &mut t,
            vec![("tiny", 256), ("small", 32768), ("wide", -2_147_483_649)],
        );
        let msg = messages(&table(&name, &t));
        assert!(
            msg.contains("sets `tiny` to 256, but `tinyint` holds 0 to 255"),
            "{msg}"
        );
        assert!(msg.contains("sets `small` to 32768"), "{msg}");
        assert!(msg.contains("sets `wide` to -2147483649"), "{msg}");
        with(&mut t, vec![("tiny", -1)]);
        assert!(messages(&table(&name, &t)).contains("`tinyint` holds 0 to 255"));

        // A key too: shaped like an integer and still not one the type holds.
        t.columns
            .insert("k".into(), Column::new(ty("tinyint")).not_null());
        t.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["k".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        t.data = Some(TableData {
            mode: DataMode::Exact,
            rows: [
                (RowKey::from("255"), Row::default()),
                (RowKey::from("300"), Row::default()),
                (RowKey::from("-1"), Row::default()),
            ]
            .into_iter()
            .collect(),
        });
        let msg = messages(&table(&name, &t));
        assert!(msg.contains("row key `300` cannot be a `tinyint`"), "{msg}");
        assert!(msg.contains("row key `-1` cannot be a `tinyint`"), "{msg}");
        assert!(!msg.contains("row key `255`"), "{msg}");
    }

    #[test]
    fn signed_numeric_keys_allow_spaces_but_not_sql_expressions() {
        use pbps_model::{DataMode, Row, RowKey, TableData};
        for base in ["float", "real"] {
            assert!(key_shape(base, "- 1").is_some());
            assert!(key_shape(base, "+1").is_none());
        }
        for base in ["int", "decimal(10,2)"] {
            let (name, mut t) = base_table();
            t.columns
                .insert("k".into(), Column::new(ty(base)).not_null());
            t.primary_key = Some(pbps_model::PrimaryKey {
                name: None,
                columns: vec!["k".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            });
            for (key, accepted) in [
                ("- 1", true),
                ("+  1", true),
                ("-\t1", false),
                ("-\n1", false),
                ("- /* c */ 1", false),
                ("-(-1)", false),
                ("- -1", false),
                ("- 2147483649", base != "int"),
            ] {
                t.data = Some(TableData {
                    mode: DataMode::Exact,
                    rows: [(RowKey::from(key), Row::default())].into_iter().collect(),
                });
                let msg = messages(&table(&name, &t));
                assert_eq!(!msg.contains("row key"), accepted, "{base} {key:?}: {msg}");
            }
        }
    }

    /// The key is a literal like any cell, and a table this plan creates has
    /// no engine to ask about it; the kind of the key column decides.
    #[test]
    fn a_row_key_the_key_column_cannot_hold_is_refused_by_name() {
        use pbps_model::{DataMode, Row, RowKey, TableData};
        let (name, mut t) = base_table();
        let with = |t: &mut Table, type_name: &str, keys: &[&str]| {
            t.columns
                .insert("k".into(), Column::new(ty(type_name)).not_null());
            t.primary_key = Some(pbps_model::PrimaryKey {
                name: None,
                columns: vec!["k".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            });
            t.data = Some(TableData {
                mode: DataMode::Exact,
                rows: keys
                    .iter()
                    .map(|k| (RowKey::from(*k), Row::default()))
                    .collect(),
            });
        };
        with(&mut t, "int", &["1", "-7", "+3", "007"]);
        assert!(!messages(&table(&name, &t)).contains("row key"));
        with(&mut t, "int", &["not-an-int", "1.5", ""]);
        let msg = messages(&table(&name, &t));
        assert!(
            msg.contains("row key `not-an-int` cannot be a `int`"),
            "{msg}"
        );
        assert!(msg.contains("row key `1.5`"), "{msg}");
        assert!(msg.contains("row key ``"), "{msg}");
        with(&mut t, "bit", &["0", "1", "TRUE", "false"]);
        assert!(!messages(&table(&name, &t)).contains("row key"));
        with(&mut t, "bit", &["yes"]);
        assert!(messages(&table(&name, &t)).contains("row key `yes` cannot be a `bit`"));
        // Text takes anything.
        with(&mut t, "varchar(10)", &["not-an-int", ""]);
        assert!(!messages(&table(&name, &t)).contains("row key"));
        // A type that reads back as text still has shapes it cannot read;
        // those are refused here, and the rest is the engine's to judge
        // before anything is written (DECISIONS 101, 103).
        with(&mut t, "decimal(5,2)", &["1.50", "-.5", "1e3", "007"]);
        assert!(!messages(&table(&name, &t)).contains("row key"));
        with(&mut t, "decimal(5,2)", &["1,5", "abc", "."]);
        let msg = messages(&table(&name, &t));
        assert!(msg.contains("row key `1,5` cannot be a `decimal`"), "{msg}");
        assert!(msg.contains("row key `abc`"), "{msg}");
        assert!(msg.contains("row key `.`"), "{msg}");
        with(
            &mut t,
            "date",
            &["2026-09-03", "20260903", "2026-09-03T10:00:00Z"],
        );
        assert!(!messages(&table(&name, &t)).contains("row key"));
        with(&mut t, "date", &["not-a-date", "tomorrow"]);
        let msg = messages(&table(&name, &t));
        assert!(
            msg.contains("row key `not-a-date` cannot be a `date`"),
            "{msg}"
        );
        with(
            &mut t,
            "uniqueidentifier",
            &[
                "6F9619FF-8B86-D011-B42D-00C04FC964FF",
                "{6f9619ff-8b86-d011-b42d-00c04fc964ff}",
                "6F9619FF8B86D011B42D00C04FC964FF",
            ],
        );
        assert!(!messages(&table(&name, &t)).contains("row key"));
        with(
            &mut t,
            "uniqueidentifier",
            &["not-a-guid", "6F9619FF-8B86-D011-B42D"],
        );
        let msg = messages(&table(&name, &t));
        assert!(
            msg.contains("row key `not-a-guid` cannot be a `uniqueidentifier`"),
            "{msg}"
        );
        assert!(msg.contains("row key `6F9619FF-8B86-D011-B42D`"), "{msg}");
    }

    /// Refused for what it is, not for its kind: the text would go in, but
    /// the variant's base type would not come back out.
    #[test]
    fn a_sql_variant_cell_or_key_in_a_data_block_is_refused_by_name() {
        use pbps_model::{DataMode, Row, RowKey, TableData, Value};
        let (name, mut t) = base_table();
        t.columns.insert("v".into(), Column::new(ty("sql_variant")));
        let mut row = Row::default();
        row.0.insert("v".into(), Value::Int(1));
        t.data = Some(TableData {
            mode: DataMode::Exact,
            rows: [(RowKey::from("1"), row)].into_iter().collect(),
        });
        let msg = messages(&table(&name, &t));
        assert!(msg.contains("`v`, a `sql_variant` column"), "{msg}");
        assert!(!msg.contains("reads back"), "{msg}");

        // Left out of the row, nothing flows and nothing is refused.
        t.data
            .as_mut()
            .unwrap()
            .rows
            .insert(RowKey::from("1"), Row::default());
        assert!(!messages(&table(&name, &t)).contains("sql_variant"));

        // A `sql_variant` key is refused whatever the rows set.
        t.columns
            .insert("id".into(), Column::new(ty("sql_variant")).not_null());
        t.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        let msg = messages(&table(&name, &t));
        assert!(
            msg.contains("key its rows by `id`, a `sql_variant` column"),
            "{msg}"
        );
    }

    /// Every pair measured on the engine (DECISIONS 89): the wrong permission
    /// is refused by the kind of its target, the right one passes, and an
    /// object the declarations lack is left to the model's own rule.
    #[test]
    fn a_permission_the_engine_does_not_define_on_the_target_is_refused_by_kind() {
        use pbps_model::{Module, Permission};
        let mut schema = Schema::default();
        let (t_name, t) = base_table();
        schema.tables.insert(t_name, t);
        let module = |kind: ModuleKind, body: &str| Module {
            kind,
            description: None,
            definition: body.to_owned(),
            options: Default::default(),
        };
        schema.modules.insert(
            ModuleId::Named(TableName::new("dbo", "v")),
            module(ModuleKind::View, "SELECT 1 AS one"),
        );
        schema.modules.insert(
            ModuleId::Named(TableName::new("dbo", "p")),
            module(ModuleKind::Procedure, "AS SELECT 1"),
        );
        schema.modules.insert(
            ModuleId::Named(TableName::new("dbo", "fs")),
            module(ModuleKind::Function, "() RETURNS int AS BEGIN RETURN 1 END"),
        );
        schema.modules.insert(
            ModuleId::Named(TableName::new("dbo", "fi")),
            module(
                ModuleKind::Function,
                "() RETURNS TABLE AS RETURN SELECT 1 AS one",
            ),
        );
        schema.modules.insert(
            ModuleId::Named(TableName::new("dbo", "fm")),
            module(
                ModuleKind::Function,
                "() RETURNS @r TABLE (one int) AS BEGIN INSERT @r VALUES (1); RETURN END",
            ),
        );
        schema.modules.insert(
            ModuleId::Named(TableName::new("dbo", "tr")),
            module(ModuleKind::Trigger, "AFTER INSERT AS SELECT 1"),
        );
        let grant = |target: &str, p: Permission| {
            let mut role = Role::default();
            role.grants
                .insert(target.parse().unwrap(), [p].into_iter().collect());
            super::role(&pbps_model::RoleName::from("r"), &role, &schema)
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        };
        for (target, p, what) in [
            ("dbo.customer", Permission::Execute, "a table"),
            ("dbo.v", Permission::Execute, "a view"),
            ("dbo.p", Permission::Select, "a procedure"),
            ("dbo.fs", Permission::Select, "a scalar function"),
            (
                "dbo.fi",
                Permission::Execute,
                "an inline table-valued function",
            ),
            (
                "dbo.fm",
                Permission::Insert,
                "a multi-statement table-valued function",
            ),
            (
                "dbo.fm",
                Permission::Execute,
                "a multi-statement table-valued function",
            ),
        ] {
            let msg = grant(target, p);
            assert!(
                msg.contains(&format!(
                    "`{}` does not apply to `{target}`, {what}",
                    p.as_str()
                )),
                "{target} {p:?}: {msg}"
            );
        }
        for (target, p) in [
            ("dbo.customer", Permission::Insert),
            ("dbo.v", Permission::Delete),
            ("dbo.p", Permission::Execute),
            ("dbo.fs", Permission::Execute),
            ("dbo.fs", Permission::References),
            ("dbo.fi", Permission::Update),
            ("dbo.fm", Permission::Select),
            ("schema::dbo", Permission::Execute),
            ("schema::dbo", Permission::Select),
        ] {
            let msg = grant(target, p);
            assert!(msg.is_empty(), "{target} {p:?}: {msg}");
        }
        // A trigger takes nothing, whatever is asked.
        let msg = grant("dbo.tr", Permission::Select);
        assert!(
            msg.contains("a trigger, which takes no permission"),
            "{msg}"
        );
        // An object nobody declares is the model's finding; this check has no
        // kind to measure against and says nothing.
        assert!(grant("dbo.ghost", Permission::Execute).is_empty());
    }

    /// The clause is read off the code, past comments and literals, and a
    /// function with no clause is a scalar one to a grant.
    #[test]
    fn a_function_is_scalar_inline_or_multi_statement_by_its_returns_clause() {
        assert_eq!(
            returns("(@a int) RETURNS int AS BEGIN RETURN @a END"),
            Returns::Scalar
        );
        assert_eq!(
            returns("() returns table as return select 1 as one"),
            Returns::Table
        );
        assert_eq!(
            returns("()\nRETURNS @out TABLE (id int)\nAS BEGIN RETURN END"),
            Returns::TableVariable
        );
        assert_eq!(
            returns("() -- RETURNS TABLE, says the comment\nRETURNS int AS BEGIN RETURN 1 END"),
            Returns::Scalar
        );
        assert_eq!(
            returns("() RETURNS nvarchar(10) AS BEGIN RETURN 'RETURNS TABLE' END"),
            Returns::Scalar
        );
        assert_eq!(returns("() AS BEGIN RETURN 1 END"), Returns::Scalar);
    }

    /// Refused for what it is: the text of a spatial value has no SRID.
    #[test]
    fn a_spatial_cell_or_key_in_a_data_block_is_refused_by_name() {
        use pbps_model::{DataMode, Row, RowKey, TableData, Value};
        let (name, mut t) = base_table();
        t.columns
            .insert("shape".into(), Column::new(ty("geography")));
        let mut row = Row::default();
        row.0
            .insert("shape".into(), Value::Text("POINT (1 2)".into()));
        t.data = Some(TableData {
            mode: DataMode::Exact,
            rows: [(RowKey::from("1"), row)].into_iter().collect(),
        });
        let msg = messages(&table(&name, &t));
        assert!(msg.contains("`shape`, a spatial column"), "{msg}");
        t.data
            .as_mut()
            .unwrap()
            .rows
            .insert(RowKey::from("1"), Row::default());
        assert!(!messages(&table(&name, &t)).contains("spatial"));
        t.columns
            .insert("id".into(), Column::new(ty("geometry")).not_null());
        t.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        assert!(messages(&table(&name, &t)).contains("key its rows by `id`, a spatial column"));
    }

    #[test]
    fn two_identity_columns_are_reported() {
        let (name, mut t) = base_table();
        for col in ["a", "b"] {
            let mut c = Column::new(ty("int")).not_null();
            c.value_source = pbps_model::ValueSource::Identity(Identity {
                seed: 1,
                increment: 1,
                options: Default::default(),
            });
            t.columns.insert(col.into(), c);
        }
        assert!(messages(&table(&name, &t)).contains("only one IDENTITY column"));
    }

    #[test]
    fn a_foreign_key_with_mismatched_sides_is_reported() {
        let (name, mut t) = base_table();
        t.foreign_keys.insert(
            "fk_x".into(),
            ForeignKey {
                columns: vec!["id".into(), "email".into()],
                references_table: TableName::new("dbo", "other"),
                references_columns: vec!["id".into()],
                on_delete: Default::default(),
                on_update: Default::default(),
            },
        );
        assert!(messages(&table(&name, &t)).contains("must line up"));
    }

    #[test]
    fn an_index_including_one_of_its_own_keys_is_reported() {
        let (name, mut t) = base_table();
        t.indexes.insert(
            "ix_email".into(),
            Index {
                columns: vec![IndexColumn {
                    key: pbps_model::IndexKey::Column("email".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: vec!["email".into()],
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        let msg = messages(&table(&name, &t));
        assert!(
            msg.contains("both as a key column and as an included column"),
            "{msg}"
        );
    }

    #[test]
    fn empty_expressions_are_reported() {
        let (name, mut t) = base_table();
        t.checks.insert(
            "ck".into(),
            CheckConstraint {
                expression: "  ".into(),
            },
        );
        assert!(messages(&table(&name, &t)).contains("empty expression"));
    }

    /// One pass must surface every problem: the loop must not stop at the first.
    #[test]
    fn all_problems_are_reported_in_one_pass() {
        let (name, mut t) = base_table();
        t.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["nope".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        t.checks.insert(
            "ck".into(),
            CheckConstraint {
                expression: "".into(),
            },
        );
        assert!(table(&name, &t).len() >= 2);
    }

    // ---- modules ----

    fn a_module(kind: ModuleKind, definition: &str) -> Module {
        Module {
            kind,
            description: None,
            definition: definition.to_owned(),
            options: Default::default(),
        }
    }

    fn module_errors(name: &str, m: &Module) -> String {
        module(&name.parse().unwrap(), m)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_well_formed_view_produces_no_errors() {
        assert!(
            module(
                &"dbo.active_customer".parse().unwrap(),
                &a_module(ModuleKind::View, "SELECT customer_id FROM dbo.customer")
            )
            .is_empty()
        );
    }

    /// `GO` is a client instruction, not T-SQL. Sent to the server it is a
    /// syntax error, and the user who wrote it meant something the emitter
    /// cannot express as one CREATE OR ALTER.
    #[test]
    fn a_batch_separator_inside_a_definition_is_refused() {
        let e = module_errors(
            "dbo.v",
            &a_module(ModuleKind::View, "SELECT 1\nGO\nSELECT 2"),
        );
        assert!(e.contains("GO"), "{e}");
    }

    /// The key is a view's: a function writes the option in its own header,
    /// and the flag on one would be ignored by the emitter (DEC-2329.1).
    #[test]
    fn only_a_view_carries_schemabinding_as_an_option() {
        let bound = |kind, definition: &str| {
            let mut m = a_module(kind, definition);
            m.options.schemabinding = true;
            m
        };
        assert!(
            module(
                &"dbo.v".parse().unwrap(),
                &bound(ModuleKind::View, "SELECT id FROM dbo.t")
            )
            .is_empty()
        );
        for (kind, name) in [
            (ModuleKind::Function, "dbo.f"),
            (ModuleKind::Procedure, "dbo.p"),
        ] {
            let e = module_errors(name, &bound(kind, "AS SELECT 1"));
            assert!(e.contains("which only a view carries"), "{e}");
        }
    }

    /// An indexed view is a schema-bound view with a unique clustered index
    /// named first, whose other indexes are plain column indexes (1939, 1940).
    #[test]
    fn an_indexed_view_is_validated_against_what_the_engine_demands() {
        let index = |unique: bool| pbps_model::Index {
            columns: vec![pbps_model::IndexColumn::column("id")],
            include: Vec::new(),
            unique,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let indexed = |bound: bool, clustered: Option<&str>, unique: bool| {
            let mut m = a_module(ModuleKind::View, "SELECT id FROM dbo.t");
            m.options.schemabinding = bound;
            m.options.indexes.insert("ux".into(), index(unique));
            m.options.clustered = clustered.map(Into::into);
            m
        };
        assert_eq!(module_errors("dbo.v", &indexed(true, Some("ux"), true)), "");
        for (m, needle) in [
            (indexed(false, Some("ux"), true), "schema-bound view"),
            (indexed(true, None, true), "no `clustered:`"),
            (
                indexed(true, Some("nope"), true),
                "which it does not declare",
            ),
            (indexed(true, Some("ux"), false), "is not unique"),
        ] {
            let e = module_errors("dbo.v", &m);
            assert!(e.contains(needle), "{needle}: {e}");
        }
        let mut filtered = indexed(true, Some("ux"), true);
        filtered
            .options
            .indexes
            .get_mut(&pbps_model::ObjectLocalName::from("ux"))
            .unwrap()
            .filter = Some("id > 0".into());
        assert!(module_errors("dbo.v", &filtered).contains("is filtered"));
        let mut function = a_module(ModuleKind::Function, "AS SELECT 1");
        function.options.indexes.insert("ux".into(), index(true));
        assert!(module_errors("dbo.f", &function).contains("schema-bound view"));
    }

    /// The emitter writes no operator class, so one on a view's index would
    /// leave the declaration different from the database for good and rebuild
    /// the view on every plan. Refused by name whichever way the loader reads
    /// it, as a table's index is (DEC-1169.1).
    #[test]
    fn an_operator_class_on_an_indexed_views_index_is_refused_by_name() {
        let view = |index: &str| {
            let text = format!(
                "view: dbo.v\nschemabinding: true\nclustered: ux\nindexes:\n  ux:\n    unique: true\n\
                 {index}definition: SELECT id FROM dbo.t\n"
            );
            let loaded = pbps_load::load_module_str(std::path::Path::new("v.yml"), &text)
                .unwrap_or_else(|e| panic!("{e:?}"));
            module_errors("dbo.v", &loaded.module)
        };
        for (how, index) in [
            ("columns", "    columns: [id int4_ops]\n"),
            (
                "keys",
                "    keys:\n      - {column: id, opclass: int4_ops}\n",
            ),
        ] {
            let e = view(index);
            assert!(
                e.contains("index `ux` on view `dbo.v` indexes `id` with `int4_ops`")
                    && e.contains("no operator classes"),
                "{how}: {e}"
            );
        }
        // A plain index, in either spelling and with a direction, is accepted.
        for index in [
            "    columns: [id]\n",
            "    columns: [id desc]\n",
            "    keys:\n      - {column: id, order: desc}\n",
        ] {
            assert_eq!(view(index), "", "{index}");
        }
    }

    /// An encrypted module cannot be read back, so every plan would re-state
    /// it and every drift check would fire.
    #[test]
    fn an_encrypted_module_is_refused() {
        let e = module_errors(
            "dbo.v",
            &a_module(ModuleKind::View, "WITH ENCRYPTION AS SELECT 1"),
        );
        assert!(e.contains("cannot be read back"), "{e}");
    }

    /// `GO` is a client instruction, but the two letters are ordinary text
    /// inside a literal or a comment — and a procedure that returns or
    /// documents a deployment script is a perfectly ordinary thing to manage.
    #[test]
    fn go_inside_a_literal_or_a_comment_is_not_a_batch_separator() {
        for body in [
            "AS SELECT 'first line\nGO\nsecond line' AS script",
            "AS /* the caller runs\nGO\nafterwards */ SELECT 1",
            "AS SELECT 1 -- GO",
        ] {
            let e = module_errors("dbo.p", &a_module(ModuleKind::Procedure, body));
            assert!(!e.contains("batch separator"), "{body}: {e}");
        }
        // A real one is still refused.
        let e = module_errors(
            "dbo.p",
            &a_module(ModuleKind::Procedure, "AS SELECT 1\nGO\nSELECT 2"),
        );
        assert!(e.contains("batch separator"), "{e}");
    }

    /// The option is tokens, not one exact string. A spelling that slipped
    /// through would be applied and then read back as NULL, so the module would
    /// drop out of every snapshot and every later plan would create it again.
    #[test]
    fn encryption_is_recognised_however_it_is_spaced() {
        for body in [
            "WITH  ENCRYPTION AS SELECT 1",
            "WITH\nENCRYPTION AS SELECT 1",
            "WITH\t ENCRYPTION\n AS SELECT 1",
        ] {
            let e = module_errors("dbo.v", &a_module(ModuleKind::View, body));
            assert!(e.contains("cannot be read back"), "{body}: {e}");
        }
        // And a body that merely mentions the words apart is not the option.
        let e = module_errors(
            "dbo.v",
            &a_module(ModuleKind::View, "AS SELECT 'encryption' AS with_note"),
        );
        assert!(!e.contains("cannot be read back"), "{e}");
    }

    #[test]
    fn a_trigger_needs_a_table_and_nothing_else_may_have_one() {
        let e = module_errors(
            "dbo.trg",
            &a_module(ModuleKind::Trigger, "AFTER INSERT AS SELECT 1"),
        );
        assert!(e.contains("which table"), "{e}");

        // A view under a trigger's identity: the loader refuses the `on:`
        // that would build one, and this is the same check for a plan or a
        // state that arrived as JSON.
        let e = module_errors("dbo.customer.v", &a_module(ModuleKind::View, "SELECT 1"));
        assert!(e.contains("only a trigger"), "{e}");
    }

    /// Nothing overloads on SQL Server, so a declared signature names an
    /// object this engine cannot have (ADR-0009 §1).
    #[test]
    fn a_signature_is_refused() {
        let e = module_errors(
            "dbo.f(int,nvarchar(10))",
            &a_module(ModuleKind::Function, "() RETURNS int AS BEGIN RETURN 1 END"),
        );
        assert!(e.contains("argument list `(int,nvarchar(10))`"), "{e}");
        assert!(e.contains("by name alone"), "{e}");
    }

    #[test]
    fn an_empty_definition_is_refused() {
        let e = module_errors("dbo.v", &a_module(ModuleKind::View, "  \n "));
        assert!(e.contains("empty definition"), "{e}");
    }

    // ---- roles (ADR-0005) ----

    /// The model spells PostgreSQL's five too (ADR-0010 §6); this engine has
    /// none of them, on any securable — measured, `GRANT USAGE` is a parse
    /// error before the target is looked at — so each is refused by name,
    /// once, on an object and on a schema alike, and the kind check does not
    /// report the same grant a second time.
    #[test]
    fn a_permission_this_engine_lacks_is_refused_by_name_on_any_target() {
        use pbps_model::Permission;
        let mut schema = Schema::default();
        let (t_name, t) = base_table();
        schema.tables.insert(t_name, t);
        let errors = |target: &str, ps: &[Permission]| {
            let mut role = Role::default();
            role.grants
                .insert(target.parse().unwrap(), ps.iter().copied().collect());
            super::role(&pbps_model::RoleName::from("r"), &role, &schema)
        };
        for p in [
            Permission::Usage,
            Permission::Create,
            Permission::Truncate,
            Permission::Trigger,
            Permission::Maintain,
        ] {
            for target in ["dbo.customer", "schema::dbo"] {
                let errs = errors(target, &[p]);
                assert_eq!(errs.len(), 1, "{target} {p:?}: {errs:?}");
                let msg = errs[0].to_string();
                assert!(
                    msg.contains(&format!("`{}` on `{target}`", p.as_str()))
                        && msg.contains("PostgreSQL's")
                        && msg.contains("view-definition"),
                    "{msg}"
                );
            }
        }
        // Beside a word the engine has: one finding, for the one word.
        let errs = errors("dbo.customer", &[Permission::Select, Permission::Usage]);
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(errs[0].to_string().contains("`usage`"), "{errs:?}");
        // And the engine's own eight are still its own.
        for p in super::PERMISSIONS {
            assert!(super::has_permission(p), "{p:?}");
        }
        assert!(errors("schema::dbo", &super::PERMISSIONS).is_empty());
    }

    #[test]
    fn serial_sequence_targets_are_refused_by_name_even_for_shared_permission_words() {
        let errors = |target: &str, permissions: &[pbps_model::Permission]| {
            let role = Role {
                grants: [(
                    target.parse().unwrap(),
                    permissions.iter().copied().collect(),
                )]
                .into(),
                ..Default::default()
            };
            super::role(&"reader".into(), &role, &Schema::default())
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        };
        for permission in [
            pbps_model::Permission::Usage,
            pbps_model::Permission::Select,
            pbps_model::Permission::Update,
        ] {
            let found = errors("sequence::dbo.customer.id", &[permission]);
            assert!(
                found
                    .iter()
                    .any(|e| e.contains("sequence::dbo.customer.id") && e.contains("SQL Server")),
                "{found:?}"
            );
        }
        assert!(errors("dbo.customer", &[pbps_model::Permission::Select]).is_empty());
    }

    #[test]
    fn a_built_in_role_cannot_be_declared_and_an_ordinary_one_can() {
        let mut role = Role::default();
        role.grants.insert(
            "dbo.customer".parse().unwrap(),
            [pbps_model::Permission::Select].into_iter().collect(),
        );
        assert!(
            super::role(
                &pbps_model::RoleName::from("app_reader"),
                &role,
                &Schema::default()
            )
            .is_empty()
        );
        let errs = super::role(
            &pbps_model::RoleName::from("db_datareader"),
            &role,
            &Schema::default(),
        );
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(errs[0].to_string().contains("built-in"), "{errs:?}");
        // Case is the engine's, not the file's.
        assert!(
            !super::role(
                &pbps_model::RoleName::from("PUBLIC"),
                &role,
                &Schema::default()
            )
            .is_empty()
        );
        // And a target that cannot be quoted is refused where the name is.
        let mut bad = Role::default();
        bad.grants.insert(
            GrantTarget::Schema("a\0b".into()),
            [pbps_model::Permission::Select].into_iter().collect(),
        );
        assert!(
            !super::role(&pbps_model::RoleName::from("ok"), &bad, &Schema::default()).is_empty()
        );
    }
    #[test]
    fn role_names_with_backslash_or_ffff_are_refused_before_grants() {
        for (bad, shown, reason) in [
            ('\\', r"\\", "a backslash (U+005C)"),
            ('\u{ffff}', "\u{ffff}", "U+FFFF"),
        ] {
            for (prefix, suffix) in [("", ""), ("", "reader"), ("app", "reader"), ("app", "")] {
                let name = format!("{prefix}{bad}{suffix}");
                // This restriction belongs to roles, not the identifier quoter.
                assert_eq!(ident::quote(&name).unwrap(), format!("[{name}]"));
                let errors = super::role(&name.into(), &Role::default(), &Schema::default());
                assert_eq!(errors.len(), 1, "{errors:?}");
                assert_eq!(
                    errors[0].to_string(),
                    format!("mssql: role `{prefix}{shown}{suffix}` cannot contain {reason}")
                );
            }
        }
    }

    #[test]
    fn a_refused_role_name_is_escaped_once() {
        let name = pbps_model::RoleName::from("reader\n\r\u{1b}[31m\u{9b}\u{202e}名\\end");
        let errors = super::role(&name, &Role::default(), &Schema::default());
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(
            errors[0].to_string(),
            r"mssql: role `reader\n\r\u{1b}[31m\u{9b}\u{202e}名\\end` cannot contain a backslash (U+005C)"
        );
    }

    #[test]
    fn engine_accepted_role_names_keep_controls_unicode_and_utf16_boundaries() {
        let names = [
            "reader\nline",
            "reader\rline",
            "reader\u{1b}[31m",
            "reader\u{9b}2J",
            "reader\u{202e}名前",
            "名前",
            "😀",
            "\u{fffe}",
            "\u{fdd0}",
            "\u{1fffe}",
            "\u{10ffff}",
            "fullwidth＼reader",
            "small﹨reader",
            "fullwidth］reader",
            "reader's]role",
            "app.reader",
            "/reader",
            "#reader",
            "##reader",
            "@reader",
            " ",
            "\t",
            "\n",
        ];
        for name in names.into_iter().map(str::to_owned).chain([
            "a".repeat(128),
            "名".repeat(128),
            "😀".repeat(64),
            "]".repeat(128),
        ]) {
            let errors = super::role(&name.clone().into(), &Role::default(), &Schema::default());
            assert!(errors.is_empty(), "{name:?}: {errors:?}");
        }
        for name in [
            String::new(),
            "a\0b".into(),
            "a".repeat(129),
            "名".repeat(129),
            "😀".repeat(65),
            format!("{}a", "😀".repeat(64)),
        ] {
            let errors = super::role(&name.clone().into(), &Role::default(), &Schema::default());
            assert_eq!(errors.len(), 1, "{name:?}: {errors:?}");
            assert!(
                matches!(errors[0], DialectError::UnquotableIdent(_)),
                "{errors:?}"
            );
        }
    }

    #[test]
    fn every_cross_kind_constraint_name_collision_is_reported() {
        use pbps_model::{
            CheckConstraint, Column, ForeignKey, Index, IndexColumn, PrimaryKey, ReferentialAction,
            UniqueConstraint,
        };
        let kinds = [
            "primary key",
            "unique constraint",
            "foreign key",
            "check constraint",
        ];
        for first in 0..kinds.len() {
            for second in first + 1..kinds.len() {
                let mut table = Table::default();
                table
                    .columns
                    .insert("id".into(), Column::new("int".parse().unwrap()).not_null());
                for (kind, name) in [(first, "same"), (second, "same")] {
                    match kind {
                        0 => {
                            table.primary_key = Some(PrimaryKey {
                                name: Some(name.into()),
                                columns: vec!["id".into()],
                                storage_parameters: Default::default(),
                                filegroup: None,
                            })
                        }
                        1 => {
                            table.unique.insert(
                                name.into(),
                                UniqueConstraint {
                                    columns: vec!["id".into()],
                                    storage_parameters: Default::default(),
                                    filegroup: None,
                                },
                            );
                        }
                        2 => {
                            table.foreign_keys.insert(
                                name.into(),
                                ForeignKey {
                                    columns: vec!["id".into()],
                                    references_table: "app.parent".parse().unwrap(),
                                    references_columns: vec!["id".into()],
                                    on_delete: ReferentialAction::NoAction,
                                    on_update: ReferentialAction::NoAction,
                                },
                            );
                        }
                        3 => {
                            table.checks.insert(
                                name.into(),
                                CheckConstraint {
                                    expression: "id > 0".into(),
                                },
                            );
                        }
                        _ => unreachable!(),
                    }
                }
                let errors: Vec<String> = super::table(&"app.t".parse().unwrap(), &table)
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                assert_eq!(errors.len(), 1, "{errors:?}");
                for expected in [kinds[first], kinds[second], "`same`"] {
                    assert!(errors[0].contains(expected), "{errors:?}");
                }
            }
        }
        let mut table = Table::default();
        table
            .columns
            .insert("id".into(), Column::new("int".parse().unwrap()).not_null());
        table.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        table.checks.insert(
            "same".into(),
            CheckConstraint {
                expression: "id > 0".into(),
            },
        );
        table.indexes.insert(
            "same".into(),
            Index {
                columns: vec![IndexColumn {
                    key: pbps_model::IndexKey::Column("id".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: vec![],
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        assert!(
            super::table(&"app.t".parse().unwrap(), &table).is_empty(),
            "a check and an ordinary index may share a name"
        );
    }

    /// SQL Server has no exclusion constraint: a declaration of one is refused by
    /// name at validation, and no plan change for one is emitted (DEC-2448.3).
    #[test]
    fn an_exclusion_constraint_is_refused_by_name() {
        let mut table = Table::default();
        table
            .columns
            .insert("a".into(), pbps_model::Column::new("int".parse().unwrap()));
        assert!(
            table_sources(&"dbo.t".parse().unwrap(), &table, Default::default())
                .iter()
                .all(|e| !e.to_string().contains("exclusion")),
            "a table with none is unaffected"
        );
        table.exclude.insert(
            "x".into(),
            pbps_model::ExclusionConstraint {
                method: IndexMethod::Btree,
                keys: Vec::new(),
                include: Vec::new(),
                filter: None,
                storage_parameters: Default::default(),
                timing: pbps_model::ExclusionTiming::Immediate,
            },
        );
        let said: Vec<String> =
            table_sources(&"dbo.t".parse().unwrap(), &table, Default::default())
                .iter()
                .map(ToString::to_string)
                .collect();
        assert!(
            said.iter().any(|m| m.contains("exclusion constraints")),
            "{said:?}"
        );
    }
    /// A declared text search object is refused by name, with the remedy, whichever its
    /// kind: SQL Server's full-text search is configured by catalogs and stoplists this tool
    /// does not hold (#2728). The same dialect still validates a table with none.
    #[test]
    fn a_text_search_declaration_is_refused_for_sql_server_by_kind() {
        use pbps_dialect::Dialect;
        let dialect = crate::Mssql;
        for (kind, key) in [
            (pbps_model::SearchKind::Config, "text_search_config"),
            (pbps_model::SearchKind::Dictionary, "text_search_dictionary"),
        ] {
            let name = pbps_model::SearchRef::new(kind, "dbo.docs".parse().unwrap());
            let object = match kind {
                pbps_model::SearchKind::Config => pbps_model::SearchObject::Config {
                    parser: "pg_catalog.\"default\"".parse().unwrap(),
                    mappings: Default::default(),
                },
                pbps_model::SearchKind::Dictionary => pbps_model::SearchObject::Dictionary {
                    template: "pg_catalog.simple".parse().unwrap(),
                    options: Default::default(),
                },
            };
            let said: Vec<String> = dialect
                .validate_search(&name, &object, &pbps_model::Schema::default())
                .iter()
                .map(ToString::to_string)
                .collect();
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(
                said[0].contains(key) && said[0].contains("remove the file"),
                "{said:?}"
            );
        }
        // Negative: the dialect accepts a project with none (the table check is unchanged).
        assert!(
            dialect
                .validate_table(&"dbo.t".parse().unwrap(), &pbps_model::Table::default())
                .iter()
                .all(|e| !e.to_string().contains("text_search"))
        );
    }

    /// A declared standalone sequence is refused for SQL Server by name, with the remedy: the
    /// engine has them, this tool does not manage them yet, and ignoring the file would let a
    /// project believe it was held (#2721).
    #[test]
    fn a_sequence_declaration_is_refused_for_sql_server_by_name() {
        use pbps_dialect::Dialect;
        let dialect = crate::Mssql;
        let sequence = pbps_model::Sequence {
            ty: pbps_model::ColumnType::simple("bigint"),
            start: 1,
            increment: 1,
            options: Default::default(),
        };
        let name: pbps_model::ObjectName = "dbo.order_no".parse().unwrap();
        let said: Vec<String> = dialect
            .validate_sequence(&name, &sequence, &pbps_model::Schema::default())
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains("dbo.order_no") && said[0].contains("remove the file"),
            "{said:?}"
        );
        // Negative: the same dialect still validates a table that has no sequence file.
        assert!(
            dialect
                .validate_table(&"dbo.t".parse().unwrap(), &pbps_model::Table::default())
                .iter()
                .all(|e| !e.to_string().contains("sequence"))
        );
    }

    /// The referenced side of a foreign key is held to the declarations of the table
    /// it names (#3348), through the dialect's own entry point.
    #[test]
    fn a_foreign_key_to_an_undeclared_column_is_refused_through_the_dialect() {
        use pbps_dialect::Dialect;
        use pbps_model::{Column, ForeignKey, Schema, TableName};
        let schema_with = |references: &str| {
            let mut parent = Table::default();
            parent
                .columns
                .insert("id".into(), Column::new("int".parse().unwrap()).not_null());
            let mut child = Table::default();
            child
                .columns
                .insert("pid".into(), Column::new("int".parse().unwrap()));
            child.foreign_keys.insert(
                "fk".into(),
                ForeignKey {
                    columns: vec!["pid".into()],
                    references_table: TableName::new("dbo", "parent"),
                    references_columns: vec![references.into()],
                    on_delete: Default::default(),
                    on_update: Default::default(),
                },
            );
            let mut schema = Schema::default();
            schema
                .tables
                .insert(TableName::new("dbo", "parent"), parent);
            schema.tables.insert(TableName::new("dbo", "child"), child);
            schema
        };
        let found = |references: &str| {
            let schema = schema_with(references);
            let name = TableName::new("dbo", "child");
            crate::Mssql.validate_table_in_schema(
                &name,
                &schema.tables[&name],
                Default::default(),
                &schema,
            )
        };
        let refused = found("gone");
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(
            refused[0].to_string().contains("references `gone` of"),
            "{refused:?}"
        );
        // Negative: a declared column is accepted.
        assert!(found("id").is_empty(), "{:?}", found("id"));
    }
}
