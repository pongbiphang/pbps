//! Probes the constraint family of changes before apply (DEC-2790.4).

// The moved arms use the parent preflight's private helpers, which stay there.
use super::*;

pub(super) fn preflight<'v, 'p: 'v>(
    change: &Change,
    constraint: &ConstraintChange,
    names: &impl Deref<Target = AsStored<'v, 'p>>,
    unchecked: &mut Vec<Unchecked>,
    replay: replay::Replay<'_, '_>,
    deferred: &mut Deferred,
) -> Result<Vec<Probe>, DialectError> {
    match constraint {
        ConstraintChange::AddCheck {
            table,
            name,
            constraint,
        } => {
            let Some(stored) = names.view().table(table) else {
                return Ok(skip(
                    change,
                    "the table does not exist before apply",
                    unchecked,
                ));
            };
            // The rows the plan deletes will not be there to violate
            // anything, and counting them refuses a plan that cleans up after
            // itself before tightening.
            let mut gone = None;
            if let Some(m) = names.moved.get(table)
                && !m.deleted.is_empty()
            {
                let Some(key_column) = names.column(&table.column(&m.key_column)) else {
                    return Ok(skip(
                        change,
                        "the deleted row key does not exist before apply",
                        unchecked,
                    ));
                };
                let literals: BTreeSet<String> = m
                    .deleted
                    .iter()
                    .map(|k| value_literal(k.as_str()))
                    .collect();
                gone = Some((quote(key_column.name.raw())?, literals));
            }
            let gone = gone.as_ref().map(|(key, literals)| Gone { key, literals });
            // What the steps before it leave, written rows included, is asked
            // of the engine.
            match replay.reads(names, table) {
                replay::Reads::Known(reads) => {
                    return after_steps(
                        change, table, name, constraint, reads, gone, names, unchecked, replay,
                        deferred,
                    );
                }
                replay::Reads::Unchecked(why) => return Ok(skip(change, why, unchecked)),
                replay::Reads::AtApply => {
                    deferred
                        .at_apply
                        .push(check_count(name, "", &constraint.expression, None).description);
                    return Ok(Vec::new());
                }
                // Nothing earlier writes a row, retypes a column or gives one
                // of its names to another, so the stored rows answer.
                replay::Reads::Unneeded => {}
            }
            let from = qualified(&stored)?;
            // Only FALSE is counted — measured, a row holding NULL is accepted
            // by `CHECK (v > 0)` and `WHERE NOT (v > 0)` counts none of them.
            //
            // An unqualified name in the predicate binds under the write path
            // the emitted statement carries (DECISIONS 259) and this probe does
            // not, because a probe is one `SELECT` and a `SET` cannot ride in
            // one. A column reference needs no path and is the common case; an
            // unqualified *function* or table makes the probe unchecked, and
            // the runner says so.
            Ok(vec![check_count(name, &from, &constraint.expression, gone)])
        }
        // The engine's own build checks every pair of rows under the table's
        // lock, and the rehearsal runs that build. A pairwise probe here would
        // be expensive and stale by apply, and the operator may be any the
        // engine accepts, so it is reported as unchecked (DEC-2448.3).
        ConstraintChange::SetExclusion { to: Some(_), .. } => Ok(skip(
            change,
            "an exclusion constraint's conflicts are found by the engine while it builds the \
             constraint, which the rehearsal runs",
            unchecked,
        )),
        ConstraintChange::SetExclusion { to: None, .. } => Ok(Vec::new()),
        ConstraintChange::AddUnique {
            table,
            name,
            constraint,
            ..
        } => {
            let key = Key {
                table,
                columns: &constraint.columns,
                primary: false,
                predicate: None,
                label: format!("the new unique constraint {}", name.shown()),
            };
            if let Some(probes) = key.after_steps(change, names, unchecked, replay, deferred)? {
                return Ok(probes);
            }
            let Some(rows) = rows_after(
                names,
                table,
                &constraint.columns,
                "c",
                &Applies::AllRows,
                StoredConversions::Unchecked,
            )?
            else {
                return Ok(skip(
                    change,
                    "the planned unique-key values cannot be evaluated before apply",
                    unchecked,
                ));
            };
            Ok(vec![count_probes::duplicates(
                &COUNTS,
                &count_probes::relation(&rows),
                &count_probes::keys(constraint.columns.len()),
                &format!(
                    "rows that would collide under the new unique constraint {name}",
                    name = name.shown(),
                ),
            )])
        }
        ConstraintChange::SetPrimaryKey {
            table,
            to: Some(pk),
            ..
        } => {
            let key = Key {
                table,
                columns: &pk.columns,
                primary: true,
                predicate: None,
                label: "the new primary key".to_owned(),
            };
            if let Some(probes) = key.after_steps(change, names, unchecked, replay, deferred)? {
                return Ok(probes);
            }
            let Some(rows) = rows_after(
                names,
                table,
                &pk.columns,
                "c",
                &Applies::AllRows,
                StoredConversions::Unchecked,
            )?
            else {
                return Ok(skip(
                    change,
                    "the planned primary-key values cannot be evaluated before apply",
                    unchecked,
                ));
            };
            let from = count_probes::relation(&rows);
            // Both questions, because a primary key asks both: this engine
            // sets `NOT NULL` on every column of one itself — measured, which
            // is why a nullable primary key column is refused offline
            // (DECISIONS 266) — and then the key has to be unique.
            let mut out: Vec<Probe> = pk
                .columns
                .iter()
                .enumerate()
                .map(|(i, declared)| {
                    count_probes::nulls(&COUNTS, &table.column(declared), &from, &format!("r.k{i}"))
                })
                .collect();
            out.push(count_probes::duplicates(
                &COUNTS,
                &from,
                &count_probes::keys(pk.columns.len()),
                "rows that would collide under the new primary key",
            ));
            Ok(out)
        }
        ConstraintChange::AddForeignKey {
            table,
            name,
            constraint,
        } => {
            let probes = orphan_probe(names, table, name, constraint)?;
            if probes.is_empty() {
                return Ok(skip(
                    change,
                    "the planned foreign-key values cannot be evaluated before apply",
                    unchecked,
                ));
            }
            Ok(probes)
        }
        ConstraintChange::SetPrimaryKey { to: None, .. }
        | ConstraintChange::DropUnique { .. }
        | ConstraintChange::DropForeignKey { .. }
        | ConstraintChange::DropCheck { .. } => Ok(Vec::new()),
    }
}

/// A unique key, a primary key or a unique index over columns, counted where
/// the steps before it leave what it compares (ADR-0021).
pub(super) struct Key<'a> {
    pub(super) table: &'a TableName,
    pub(super) columns: &'a [ColumnName],
    /// A primary key refuses a NULL too.
    pub(super) primary: bool,
    /// The rows a filtered index keeps.
    pub(super) predicate: Option<&'a str>,
    /// The key as its counts name it.
    pub(super) label: String,
}

impl Key<'_> {
    pub(super) fn collisions(&self) -> String {
        format!("rows that would collide under {}", self.label)
    }

    /// Its counts over `from`, whose columns are under the plan's names.
    pub(super) fn counts(&self, from: &str) -> Result<Vec<Probe>, DialectError> {
        let quoted = self
            .columns
            .iter()
            .map(|c| quote(c.raw()))
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::new();
        if self.primary {
            out.extend(self.columns.iter().zip(&quoted).map(|(declared, column)| {
                count_probes::nulls(&COUNTS, &self.table.column(declared), from, column)
            }));
        }
        out.push(count_probes::duplicates(
            &COUNTS,
            from,
            &quoted,
            &self.collisions(),
        ));
        Ok(out)
    }

    /// `from`, narrowed to the rows the index keeps.
    pub(super) fn kept(&self, from: String) -> String {
        match self.predicate {
            None => from,
            Some(predicate) => {
                format!("(SELECT * FROM {from} WHERE ({predicate}\n)) AS pbps_kept")
            }
        }
    }

    /// Its probes where the stored rows as they are do not answer it, and
    /// `None` where they do.
    fn after_steps<'v, 'p: 'v>(
        &self,
        change: &Change,
        names: &impl Deref<Target = AsStored<'v, 'p>>,
        unchecked: &mut Vec<Unchecked>,
        replay: replay::Replay<'_, '_>,
        deferred: &mut Deferred,
    ) -> Result<Option<Vec<Probe>>, DialectError> {
        let asked = replay.key(names, self.table, self.columns)?;
        self.replayed(change, asked, unchecked, replay, deferred)
    }

    /// Its probes over what `asked` says to read, and `None` for the stored
    /// rows as they are.
    pub(super) fn replayed(
        &self,
        change: &Change,
        asked: replay::Asked,
        unchecked: &mut Vec<Unchecked>,
        replay: replay::Replay<'_, '_>,
        deferred: &mut Deferred,
    ) -> Result<Option<Vec<Probe>>, DialectError> {
        Ok(Some(match asked {
            replay::Asked::Stored => return Ok(None),
            replay::Asked::Read(source) => {
                let probes = self.counts(&self.kept(source.sql(None)?))?;
                // The relations it reads, which row security is asked of.
                deferred.read = Some(source.tables);
                probes
            }
            replay::Asked::Copy(shape) => {
                // The copy under the table's name, which a predicate may spell.
                let from = self.kept(format!("{} AS {}", pour::COPY, quote(&self.table.name)?));
                // Its rows are compared with each other, so it is poured whole.
                let pour = pour::pour(
                    *shape,
                    self.counts(&from)?,
                    &[],
                    Some(replay.copy_bound_mb()),
                )?;
                vec![Probe::poured(
                    format!("the rows {} compares", self.label),
                    pour,
                )]
            }
            replay::Asked::Unknown(why) => skip(change, &why, unchecked),
        }))
    }
}

/// The rows of `from` a new check named `name` would reject.
fn check_count(
    name: &pbps_model::ObjectLocalName,
    from: &str,
    expression: &str,
    gone: Option<Gone<'_>>,
) -> Probe {
    count_probes::check_violations(&COUNTS, name, from, expression, gone)
}

/// A check counted over the columns the engine says it reads, as the earlier
/// steps leave them (ADR-0021).
#[allow(clippy::too_many_arguments)]
fn after_steps<'v, 'p: 'v>(
    change: &Change,
    table: &TableName,
    name: &pbps_model::ObjectLocalName,
    constraint: &pbps_model::CheckConstraint,
    reads: &pbps_dialect::ReadSet,
    gone: Option<Gone<'_>>,
    names: &impl Deref<Target = AsStored<'v, 'p>>,
    unchecked: &mut Vec<Unchecked>,
    replay: replay::Replay<'_, '_>,
    deferred: &mut Deferred,
) -> Result<Vec<Probe>, DialectError> {
    let count = |from: &str| check_count(name, from, &constraint.expression, None);
    Ok(match replay.check(names, table, reads)? {
        replay::Asked::Stored => {
            let Some(stored) = names.view().table(table) else {
                return Ok(skip(
                    change,
                    "the table does not exist before apply",
                    unchecked,
                ));
            };
            // A check of a system column is counted on the table itself, the
            // deleted keys left out here.
            vec![check_count(
                name,
                &qualified(&stored)?,
                &constraint.expression,
                gone,
            )]
        }
        replay::Asked::Read(source) => {
            let probe = count(&source.sql(None)?);
            // The relations it reads, which row security is asked of.
            deferred.read = Some(source.tables);
            vec![probe]
        }
        replay::Asked::Copy(shape) => {
            // The copy under the table's name, which the predicate may spell.
            let from = format!("{} AS {}", pour::COPY, quote(&table.name)?);
            vec![replay::copied(*shape, count(&from))?]
        }
        replay::Asked::Unknown(why) => skip(change, &why, unchecked),
    })
}
