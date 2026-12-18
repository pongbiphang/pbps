//! Where a rebuild writes each part of its table (DEC-3291.2).
//!
//! SQLite acts on the order a table's text declares keys, checks and foreign
//! keys in, and on the order its indexes were made. A rebuild writes both
//! again, so it writes what it does not change in the order the database holds
//! it.

use pbps_model::{ColumnName, ForeignKey, StoredKey, StoredLayout, Table};

use crate::emit::table_rebuild::alias;
use crate::ident;
use crate::rebuild::restated;

/// For each of `stored`, the position in `written` of the one it stays, if any;
/// both in the order made. First each takes the one of its own name and
/// definition, a survivor; then one left over takes a free one of its
/// definition: a rename, or one with no name to go by. The rest are dropped,
/// changed or added. Both passes start from the one made last, which SQLite
/// takes first, so of several of one definition the place that shows is kept.
pub(crate) fn matched<S, W>(
    stored: &[S],
    written: &[W],
    named: impl Fn(&S, &W) -> bool,
    same: impl Fn(&S, &W) -> bool,
) -> Vec<Option<usize>> {
    let mut at = vec![None; stored.len()];
    let mut free = vec![true; written.len()];
    for by_name in [true, false] {
        for (s, item) in stored.iter().enumerate().rev() {
            if at[s].is_some() {
                continue;
            }
            at[s] = (0..written.len()).rev().find(|&w| {
                free[w] && same(item, &written[w]) && (!by_name || named(item, &written[w]))
            });
            if let Some(w) = at[s] {
                free[w] = false;
            }
        }
    }
    at
}

/// The order a rebuild writes the parts of `written` in, where `layout` is the
/// order the database holds the parts of `before` in. The caller has asked that
/// the two fit.
///
/// A part keeps the place of the one it stays: the same name and definition, or
/// the same definition under another name, since SQLite acts on the definition;
/// of a foreign key, the one [`restated`] holds to be the same.
/// A part changed under its name takes the place of the one it replaces. What
/// the plan adds comes after, in the order of the names.
pub(crate) fn arranged(layout: &StoredLayout, before: &Table, written: &Table) -> StoredLayout {
    StoredLayout {
        keys: keys(layout, before, written),
        checks: named(
            layout
                .checks
                .iter()
                .filter_map(|name| Some((name, before.checks.get(name)?))),
            written.checks.iter(),
            true,
            PartialEq::eq,
            |_, _| false,
        ),
        foreign_keys: named(
            layout
                .foreign_keys
                .iter()
                .filter_map(|name| Some((name, before.foreign_keys.get(name)?))),
            written.foreign_keys.iter(),
            false,
            restated,
            same_pairs,
        ),
        indexes: named(
            layout
                .indexes
                .iter()
                .filter_map(|name| Some((name, before.indexes.get(name)?))),
            written.indexes.iter(),
            false,
            PartialEq::eq,
            |_, _| false,
        ),
    }
}

/// For each of `written`, the position in `stored` of the one whose place it
/// takes.
fn places<S, W>(
    stored: &[S],
    written: &[W],
    named: impl Fn(&S, &W) -> bool,
    same: impl Fn(&S, &W) -> bool,
    kin: impl Fn(&S, &W) -> bool,
) -> Vec<Option<usize>> {
    let mut places = vec![None; written.len()];
    let stays = matched(stored, written, &named, &same);
    for (s, w) in stays.iter().enumerate() {
        if let Some(w) = *w {
            places[w] = Some(s);
        }
    }
    // Changed under its name.
    let mut gone = Vec::new();
    for (s, item) in stored.iter().enumerate() {
        if stays[s].is_none() {
            let changed =
                (0..written.len()).find(|&w| places[w].is_none() && named(item, &written[w]));
            match changed {
                Some(w) => places[w] = Some(s),
                None => gone.push(s),
            }
        }
    }
    // Renamed and changed in one plan (#3314): the model holds no identity for a
    // part, so that is a drop and an add. Where one of each is the other's only
    // kin among what is left, they are taken for one part, which keeps the place
    // SQLite acts on it in. What `kin` calls kin is the caller's: nothing, for a
    // part that has no mark but its name and its definition.
    let added: Vec<usize> = (0..written.len())
        .filter(|&w| places[w].is_none())
        .collect();
    for &s in &gone {
        let mut of_s = added.iter().filter(|&&w| kin(&stored[s], &written[w]));
        if let (Some(&w), None) = (of_s.next(), of_s.next())
            && places[w].is_none()
            && gone
                .iter()
                .filter(|&&other| kin(&stored[other], &written[w]))
                .count()
                == 1
        {
            places[w] = Some(s);
        }
    }
    places
}

/// Whether two foreign keys are one key but for its actions: the same parent
/// table and the same pairs of columns, whatever order they are listed in
/// (SQLite folds the case of every name).
fn same_pairs(stored: &ForeignKey, written: &ForeignKey) -> bool {
    let pairs = |key: &ForeignKey| {
        let mut pairs: Vec<(String, String)> = key
            .columns
            .iter()
            .zip(&key.references_columns)
            .map(|(from, to)| {
                (
                    from.raw().to_ascii_lowercase(),
                    to.raw().to_ascii_lowercase(),
                )
            })
            .collect();
        pairs.sort();
        pairs
    };
    ident::same(
        &stored.references_table.name,
        &written.references_table.name,
    ) && pairs(stored) == pairs(written)
}

/// `items` by their place; those with none after the rest, as they came.
fn ordered<T, K: Ord>(items: Vec<T>, place: Vec<Option<K>>) -> Vec<T> {
    let mut items: Vec<(T, Option<K>)> = items.into_iter().zip(place).collect();
    items.sort_by(|(_, a), (_, b)| match (a, b) {
        (Some(a), Some(b)) => a.cmp(b),
        (a, b) => a.is_none().cmp(&b.is_none()),
    });
    items.into_iter().map(|(item, _)| item).collect()
}

fn named<'a, N: PartialEq + Clone + 'a, D: 'a>(
    stored: impl Iterator<Item = (&'a N, &'a D)>,
    written: impl Iterator<Item = (&'a N, &'a D)>,
    first_acts: bool,
    same: impl Fn(&D, &D) -> bool,
    kin: impl Fn(&D, &D) -> bool,
) -> Vec<N> {
    let mut stored: Vec<(&N, &D)> = stored.collect();
    let written: Vec<(&N, &D)> = written.collect();
    // `places` matches from the last of `stored`. Where SQLite acts by the first
    // of several of one definition, hand them over turned round.
    if first_acts {
        stored.reverse();
    }
    let place = places(
        &stored,
        &written,
        |s, w| s.0 == w.0,
        |s, w| same(s.1, w.1),
        |s, w| kin(s.1, w.1),
    );
    // Back to positions in the stored order: from the other end, or as they are.
    let end = usize::from(first_acts) * stored.len().saturating_sub(1);
    let place = place.into_iter().map(|at| at.map(|at| end.abs_diff(at)));
    let names = written.iter().map(|(name, _)| (*name).clone()).collect();
    ordered(names, place.collect())
}

fn columns_of<'a>(table: &'a Table, key: &StoredKey) -> Option<&'a [ColumnName]> {
    match key {
        StoredKey::Primary => table.primary_key.as_ref().map(|key| &key.columns[..]),
        StoredKey::Unique(name) => table.unique.get(name).map(|unique| &unique.columns[..]),
    }
}

fn over(a: &[ColumnName], b: &[ColumnName]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| ident::same(a.raw(), b.raw()))
}

/// The primary key and the unique constraints.
///
/// Constraints over the same columns share one index, made where the first of
/// them stands, so one of them goes to the earliest place those columns had:
/// otherwise dropping the first would move the rule behind others. The rowid
/// has no index, so it takes no part in this, as stored or as written, and
/// where it stands shows nothing.
fn keys(layout: &StoredLayout, before: &Table, written: &Table) -> Vec<StoredKey> {
    let rowid =
        |table: &Table, key: &StoredKey| *key == StoredKey::Primary && alias(table).is_some();
    // The rules that stand, each with its place in the whole list.
    let stored: Vec<(usize, &StoredKey, &[ColumnName])> = layout
        .keys
        .iter()
        .enumerate()
        .filter(|(_, key)| !rowid(before, key))
        .filter_map(|(at, key)| Some((at, key, columns_of(before, key)?)))
        .collect();
    let mut all = StoredLayout::by_name(written).keys;
    let primary = all.iter().position(|key| rowid(written, key));
    let primary = primary.map(|at| all.remove(at));
    let rules: Vec<(&StoredKey, &[ColumnName])> = all
        .iter()
        .filter_map(|key| Some((key, columns_of(written, key)?)))
        .collect();

    let mut place: Vec<Option<usize>> = places(
        &stored,
        &rules,
        |s, w| s.1 == w.0,
        |s, w| over(s.2, w.1),
        |_, _| false,
    )
    .into_iter()
    .map(|found| found.map(|s| stored[s].0))
    .collect();
    for (at, (_, columns)) in rules.iter().enumerate() {
        // Once for each list of columns, at the first rule over it.
        if rules[..at].iter().any(|(_, other)| over(other, columns)) {
            continue;
        }
        let Some(stood) = stored.iter().find(|(.., other)| over(other, columns)) else {
            continue;
        };
        let group: Vec<usize> = (at..rules.len())
            .filter(|&w| over(rules[w].1, columns))
            .collect();
        for &w in &group {
            place[w] = place[w].map(|p| p.max(stood.0));
        }
        if group.iter().any(|&w| place[w] == Some(stood.0)) {
            continue;
        }
        if let Some(&first) = group
            .iter()
            .min_by_key(|&&w| (place[w].unwrap_or(usize::MAX), w))
        {
            place[first] = Some(stood.0);
        }
    }
    // Where two take one place, the one whose columns stood there is first.
    let place = place
        .into_iter()
        .zip(&rules)
        .map(|(place, (_, columns))| {
            place.map(|p| {
                let new = !stored
                    .iter()
                    .any(|(at, _, other)| *at == p && over(other, columns));
                (p, new)
            })
        })
        .collect::<Vec<_>>();
    let mut keys: Vec<StoredKey> = all;
    let mut place = place;
    if let Some(primary) = primary {
        let at = layout
            .keys
            .iter()
            .position(|key| *key == StoredKey::Primary);
        keys.insert(0, primary);
        place.insert(0, Some((at.unwrap_or(0), false)));
    }
    ordered(keys, place)
}

#[cfg(test)]
mod tests;
