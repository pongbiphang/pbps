//! Standalone sequences.

use super::*;
use pbps_model::Differs;

/// Standalone sequences, by name (DEC-2721.1). **Every difference is refused here, by
/// name**: this part reads and holds them and plans nothing for them. Creating one arrives
/// in the next part, and altering, renaming or dropping one after it, so a plan that would
/// leave a declaration unmet is refused rather than made without the change that says so.
/// A sequence the target has and the declarations do not is not this project's, and is left
/// alone. The counter is not compared: it is in no field of either side.
pub(super) fn diff_sequences(
    base: &pbps_model::Schema,
    declared: &pbps_model::Schema,
    dialect: &(impl Dialect + ?Sized),
    errs: &mut Vec<DiffError>,
) {
    // Spellings of one type (`int`, `integer`) are one type to the engine.
    let normal = |sequence: &pbps_model::Sequence| {
        let mut sequence = sequence.clone();
        if let Ok(ty) = dialect.normalize_type(&sequence.ty) {
            sequence.ty = ty;
        }
        sequence
    };
    for (name, now) in &declared.sequences {
        let reason = match base.sequences.get(name) {
            None => {
                "the target has none; creating one arrives with the next part of #2721".to_owned()
            }
            Some(was) => {
                let (was, now) = (normal(was), normal(now));
                // `was` is the target's (the recorded side), `now` the declared one.
                let differing = declared_against_target(&was, &now);
                if differing.is_empty() {
                    continue;
                }
                format!(
                    "it differs from the target's ({}); changing one arrives in a later part of \
                     #2721, and for now it stands as the target holds it",
                    differing.join("; ")
                )
            }
        };
        errs.push(DiffError::SequenceRefused {
            name: name.clone(),
            reason,
        });
    }
}

/// What differs between the target's sequence and the declared one, attribute by
/// attribute, as `name: declared <new>, target has <held>`. The walk is the model's, which
/// the drift report words as `now`/`recorded` from the same pair (#2884).
fn declared_against_target(
    target: &pbps_model::Sequence,
    declared: &pbps_model::Sequence,
) -> Vec<String> {
    pbps_model::Sequence::differences(target, declared)
        .into_iter()
        .map(|d| {
            format!(
                "{}: declared {}, target has {}",
                d.attribute, d.now, d.recorded
            )
        })
        .collect()
}
