//! Whether a column's declared type can be written into the table's stored
//! `CREATE TABLE` text with no stored value moving, and that text (#3485).
//!
//! One function says both. The differ asks it to choose the edit over a table
//! rebuild, and the emitter asks it again for the text it writes, so a saved
//! plan cannot widen what is admitted.

use pbps_model::ColumnType;

use crate::catalog::text::{self, Kind, Marker, Target};
use crate::types;

/// `stored`, a `CREATE TABLE` of `sqlite_schema`, with `column`'s type written
/// as `to` and every other byte as it was. `None` unless all of these hold:
///
/// - the text is one this product reads, and the table is not `STRICT`, whose
///   types are enforced on the values;
/// - the column is not generated, its values being computed through its type;
/// - `from` and `to` differ and have the same affinity, which is what says how
///   a value is stored;
/// - the column is not the sole key with `integer` on either side, where the
///   type decides whether it is the rowid;
/// - the type is written as bare words with at most an argument list, no
///   comment among them, and reads as `from`;
/// - the edited text reads as the same table but for that type, which reads as
///   `to`.
pub(crate) fn edited(
    stored: &str,
    column: &str,
    from: &ColumnType,
    to: &ColumnType,
) -> Option<String> {
    let from = types::normalize(from).ok()?;
    let to = types::normalize(to).ok()?;
    if from == to
        || types::is_untyped(&from)
        || types::is_untyped(&to)
        || types::affinity_of(&from) != types::affinity_of(&to)
    {
        return None;
    }
    // The name only goes into a refusal's message, which is dropped here.
    let read = text::table(column, stored).ok()?;
    if read.markers.iter().any(|m| m.marker == Marker::Strict) {
        return None;
    }
    let at = read
        .columns
        .iter()
        .position(|name| name.eq_ignore_ascii_case(column))?;
    if read
        .markers
        .iter()
        .any(|m| m.target == Target::Column(at) && matches!(m.marker, Marker::Generated { .. }))
    {
        return None;
    }
    let sole_key = read.constraints.iter().any(|c| {
        matches!(&c.kind, Kind::PrimaryKey { columns }
            if columns.len() == 1 && columns[0].eq_ignore_ascii_case(column))
    });
    if sole_key && (types::rowid_alias(&from) || types::rowid_alias(&to)) {
        return None;
    }
    let span = read.type_spans[at].clone()?;
    // This refuses a comment or a quoted name among the words as well, which
    // the splice would lose.
    if types::read_back(&stored[span.clone()]).ok()? != from {
        return None;
    }
    let mut new = stored[..span.start].to_owned();
    new.push_str(&to.raw().to_string());
    let rest = &stored[span.end..];
    // `varchar(10)NOT NULL` is two words only for the parenthesis: `textNOT
    // NULL` is one type word `textNOT`, and no `NOT NULL`.
    if rest
        .chars()
        .next()
        .is_some_and(crate::ident::identifier_continues)
    {
        new.push(' ');
    }
    new.push_str(rest);
    // Read again, so what the splice made is judged and not assumed.
    let after = text::table(column, &new).ok()?;
    let same = after.name == read.name
        && after.columns == read.columns
        && after.typed == read.typed
        && after.constraints == read.constraints
        && after.markers == read.markers
        && after.generated_exprs == read.generated_exprs;
    let typed = &new[after.type_spans[at].clone()?];
    (same && types::read_back(typed).ok()? == to).then_some(new)
}

#[cfg(test)]
mod tests;
