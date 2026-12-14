//! Whether a column's declared type can be written into the table's stored
//! `CREATE TABLE` text with no stored value moving, and that text (#3485).
//!
//! One function says both. The differ asks it to choose the edit over a table
//! rebuild, and the emitter asks it again for the text it writes, so a saved
//! plan cannot widen what is admitted.

use std::collections::{BTreeMap, BTreeSet};

use pbps_model::StoredRetype;

use crate::catalog::text::{self, Kind, Marker, Target};
use crate::types;

/// `stored`, a `CREATE TABLE` of `sqlite_schema`, with the type of each column
/// of `retypes` written as asked and every other byte as it was. `None` unless
/// all of these hold, of every one of them:
///
/// - the text is one this product reads, and the table is not `STRICT`, whose
///   types are enforced on the values;
/// - the column is named once and is not generated, its values being computed
///   through its type;
/// - `from` and `to` differ and have the same affinity, which is what says how
///   a value is stored;
/// - the column is not the sole key with `integer` on either side, where the
///   type decides whether it is the rowid;
/// - the type is written as bare words with at most an argument list, no
///   comment among them, and reads as `from`;
/// - the edited text reads as the same table but for those types, which read as
///   asked.
///
/// One table's retypes are asked together: the text is read once before and
/// once after, whatever their number.
pub(crate) fn edited(stored: &str, retypes: &[StoredRetype]) -> Option<String> {
    if retypes.is_empty() {
        return None;
    }
    // The name only goes into a refusal's message, which is dropped here.
    let read = text::table("", stored).ok()?;
    if read.markers.iter().any(|m| m.marker == Marker::Strict) {
        return None;
    }
    // What every column is asked against, looked up once.
    let columns: BTreeMap<String, usize> = read
        .columns
        .iter()
        .enumerate()
        .map(|(at, name)| (name.to_ascii_lowercase(), at))
        .collect();
    let generated: BTreeSet<usize> = read
        .markers
        .iter()
        .filter(|m| matches!(m.marker, Marker::Generated { .. }))
        .filter_map(|m| match m.target {
            Target::Column(at) => Some(at),
            Target::Table | Target::Constraint(_) => None,
        })
        .collect();
    let sole_key = read.constraints.iter().find_map(|c| {
        if let Kind::PrimaryKey { columns: key } = &c.kind
            && let [only] = key.as_slice()
        {
            return columns.get(&only.to_ascii_lowercase()).copied();
        }
        None
    });
    // By column, which is the order the types stand in the text.
    let mut writes = BTreeMap::new();
    for retype in retypes {
        let from = types::normalize(&retype.from).ok()?;
        let to = types::normalize(&retype.to).ok()?;
        if from == to
            || types::is_untyped(&from)
            || types::is_untyped(&to)
            || types::affinity_of(&from) != types::affinity_of(&to)
        {
            return None;
        }
        let at = *columns.get(&retype.column.raw().to_ascii_lowercase())?;
        if generated.contains(&at)
            || (sole_key == Some(at) && (types::rowid_alias(&from) || types::rowid_alias(&to)))
        {
            return None;
        }
        let span = read.type_spans[at].clone()?;
        // This refuses a comment or a quoted name among the words as well, which
        // the splice would lose.
        if types::read_back(&stored[span.clone()]).ok()? != from {
            return None;
        }
        if writes.insert(at, (span, to)).is_some() {
            return None;
        }
    }
    let mut new = String::with_capacity(stored.len());
    let mut copied = 0;
    for (span, to) in writes.values() {
        new.push_str(&stored[copied..span.start]);
        new.push_str(&to.raw().to_string());
        // `varchar(10)NOT NULL` is two words only for the parenthesis: `textNOT
        // NULL` is one type word `textNOT`, and no `NOT NULL`.
        if stored[span.end..]
            .chars()
            .next()
            .is_some_and(crate::ident::identifier_continues)
        {
            new.push(' ');
        }
        copied = span.end;
    }
    new.push_str(&stored[copied..]);
    // Read again, so what the splices made is judged and not assumed.
    let after = text::table("", &new).ok()?;
    let same = after.name == read.name
        && after.columns == read.columns
        && after.typed == read.typed
        && after.constraints == read.constraints
        && after.markers == read.markers
        && after.generated_exprs == read.generated_exprs;
    if !same {
        return None;
    }
    for (at, (_, to)) in &writes {
        let typed = &new[after.type_spans[*at].clone()?];
        if types::read_back(typed).ok()? != *to {
            return None;
        }
    }
    Some(new)
}

#[cfg(test)]
mod tests;
