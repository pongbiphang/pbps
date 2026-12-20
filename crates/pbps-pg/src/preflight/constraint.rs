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
            let moved = names.moved.get(table);
            // What the steps before it leave is asked of the engine. Written
            // rows are not replayed yet and keep the arms below.
            if moved.is_none() {
                match replay.reads(names, table) {
                    replay::Reads::Known(reads) => {
                        return after_steps(
                            change, table, name, constraint, reads, names, unchecked, replay,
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
                    replay::Reads::Unneeded => {}
                }
            }
            // Without a written or deleted row, what reaches here has no read
            // set and nothing earlier changes its answer.
            //
            // A row this plan writes cannot be spelled against an arbitrary
            // predicate: evaluating one needs every column of the row, and the
            // plan carries only the cells it sets. Unlike a foreign key, whose
            // columns *are* the constraint, so [`rows_after`] can build them.
            //
            // And a column this plan **retypes** takes the probe with it. The
            // conversion precedes this check in the projected prefix, so
            // the engine tests the converted value and a probe over the stored
            // one tests a different value. **Measured on 18.6**: a
            // `numeric(10,2)` holding `1.50` and `2.25`, converted to
            // `numeric(10,0)` and then given `CHECK (v = round(v))` — the
            // engine stores `2` and `2` and accepts the constraint, while
            // `WHERE NOT (v = round(v))` over the stored values counts **both
            // rows** and refuses the plan.
            //
            // A skip and not a projection: the predicate is arbitrary SQL that
            // names its columns itself, and supplying converted values would
            // mean rewriting that text by substitution — the thing this module
            // refuses to do. A skip and not a failing probe, which is how the
            // rename and added-column cases are handled two comments down:
            // those make the probe *fail to run*, and the runner says so by
            // name. A retype leaves the probe able to run and quietly wrong,
            // which is the one outcome no report can catch (DECISIONS 410).
            if moved.is_some_and(|m| m.has_writes()) || names.retypes_in(table) {
                return Ok(skip(
                    change,
                    "the check predicate cannot be evaluated over planned row writes or retyped columns",
                    unchecked,
                ));
            }
            if names.passes_a_name(table) {
                return Ok(skip(
                    change,
                    "the check predicate may spell a name this plan gives another column",
                    unchecked,
                ));
            }
            let from = qualified(&stored)?;
            // Minus the rows it deletes: they will not be there to violate
            // anything, and counting them refuses a plan that cleans up after
            // itself before tightening.
            let mut gone = None;
            if let Some(m) = moved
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
            // Only FALSE is counted — measured, a row holding NULL is accepted
            // by `CHECK (v > 0)` and `WHERE NOT (v > 0)` counts none of them.
            //
            // An unqualified name in the predicate binds under the write path
            // the emitted statement carries (DECISIONS 259) and this probe does
            // not, because a probe is one `SELECT` and a `SET` cannot ride in
            // one. A column reference needs no path and is the common case; an
            // unqualified *function* or table makes the probe unchecked, and
            // the runner says so.
            Ok(vec![check_count(
                name,
                &from,
                &constraint.expression,
                gone.as_ref().map(|(key, literals)| Gone { key, literals }),
            )])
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
    /// `None` where they do. Written rows are not replayed yet.
    fn after_steps<'v, 'p: 'v>(
        &self,
        change: &Change,
        names: &impl Deref<Target = AsStored<'v, 'p>>,
        unchecked: &mut Vec<Unchecked>,
        replay: replay::Replay<'_, '_>,
        deferred: &mut Deferred,
    ) -> Result<Option<Vec<Probe>>, DialectError> {
        if names.moved.contains_key(self.table) {
            return Ok(None);
        }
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
            vec![count(&qualified(&stored)?)]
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
