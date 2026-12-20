//! Probes the index family of changes before apply (DEC-2790.4).

// The moved arms use the parent preflight's private helpers, which stay there.
use super::constraint::Key;
use super::*;

pub(super) fn preflight<'v, 'p: 'v>(
    change: &Change,
    index: &IndexChange,
    names: &impl Deref<Target = AsStored<'v, 'p>>,
    unchecked: &mut Vec<Unchecked>,
    replay: replay::Replay<'_, '_>,
    deferred: &mut Deferred,
) -> Result<Vec<Probe>, DialectError> {
    match index {
        IndexChange::BuildPartitionedIndex(_) => Ok(skip(
            change,
            "the complete rebuild is recertified under its source-tree lock",
            unchecked,
        )),
        // A unique index asks the same question, over the rows its predicate
        // keeps. A plain index constrains nothing and falls to the arm below.
        IndexChange::AddIndex {
            table, name, index, ..
        } if index.unique => {
            // The key columns only. `INCLUDE` is payload the engine carries in
            // the leaf and never compares, so counting it would group rows the
            // index will still collide.
            // An expression over the planned rows is the engine's to evaluate
            // and no probe here can: unchecked, not counted as something it is
            // not (DEC-1169.2).
            let Some(columns) = index.column_keys() else {
                return Ok(skip(
                    change,
                    "a unique index over an expression cannot be counted before apply",
                    unchecked,
                ));
            };
            let key = Key {
                table,
                columns: &columns,
                primary: false,
                predicate: index.filter.as_deref(),
                label: format!("the new unique index {}", name.shown()),
            };
            // Whether the engine says the stored rows answer the predicate,
            // although a step changes what it does not read.
            let mut stored_answers = false;
            // Rows the plan writes are not replayed yet and keep the arm below.
            if !names.moved.contains_key(table) {
                let asked = if index.filter.is_none() {
                    Some(replay.key(names, table, &columns)?)
                } else {
                    match replay.reads(names, table) {
                        replay::Reads::Known(reads) => {
                            let asked = replay.filtered(names, table, reads, &columns)?;
                            stored_answers =
                                !reads.impure && matches!(asked, replay::Asked::Stored);
                            Some(asked)
                        }
                        replay::Reads::Unchecked(why) => {
                            return Ok(skip(change, why, unchecked));
                        }
                        replay::Reads::AtApply => {
                            deferred.at_apply.push(key.collisions());
                            return Ok(Vec::new());
                        }
                        replay::Reads::Unneeded => None,
                    }
                };
                if let Some(asked) = asked
                    && let Some(probes) =
                        key.replayed(change, asked, unchecked, replay, deferred)?
                {
                    return Ok(probes);
                }
            }
            let applies = match &index.filter {
                Some(predicate) => Applies::Where(predicate),
                None => Applies::AllRows,
            };
            let Some(rows) = rows_after(
                names,
                table,
                &columns,
                "c",
                &applies,
                StoredConversions::Unchecked,
            )?
            else {
                if stored_answers && let Some(stored) = names.view().table(table) {
                    return key.counts(&key.kept(qualified(&stored)?));
                }
                return Ok(skip(
                    change,
                    "the planned index values or predicate cannot be evaluated before apply",
                    unchecked,
                ));
            };
            Ok(vec![count_probes::duplicates(
                &COUNTS,
                &count_probes::relation(&rows),
                &count_probes::keys(columns.len()),
                &format!(
                    "rows that would collide under the new unique index {name}",
                    name = name.shown(),
                ),
            )])
        }
        // The unique ones are counted above; a plain index refuses nothing.
        IndexChange::AddIndex { .. }
        | IndexChange::DropIndex { .. }
        | IndexChange::SetIndexStorageParameters { .. } => Ok(Vec::new()),
    }
}
