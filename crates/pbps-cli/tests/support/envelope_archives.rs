//! DEC-997.1's wire-version rule, checked on real output (DEC-1038.1): every
//! envelope a test emits must validate against each released envelope schema
//! stamped with the wire version the current document pins. Shared by every
//! place the tests validate an envelope, so none checks the current schema
//! alone once a release exists.
//!
//! Before the first release no set is released and the corpus is empty: the
//! wire version stays 1 (DEC-1734.1), and the numbered per-change archives
//! that once stood in for released sets were deleted (DEC-3406.2).

use std::path::{Path, PathBuf};

fn wire(document: &serde_json::Value) -> serde_json::Value {
    document["$defs"]["envelope.status"]["properties"]["schema_version"]["const"].clone()
}

/// A number-named directory entry; anything else is not a set.
fn numbered(name: &std::ffi::OsStr) -> Option<u32> {
    name.to_str()?.parse().ok()
}

/// One envelope schema of the corpus, read and parsed. A missing file and an
/// unparseable one are different failures from a document that is not in the
/// corpus, so neither is ever skipped.
fn read_envelope(path: &Path) -> Result<serde_json::Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{} is not JSON: {e}", path.display()))
}

/// The envelope schemas the current envelopes must validate against, each with
/// its label (`released/1`), in order: every released set whose document pins
/// the current wire version (DEC-997.1).
///
/// The archive root must exist: one that cannot be listed is a failure, never
/// an empty corpus. A missing `released/` under it is no released set, and a
/// name there that is not a number is never opened. A released set is always
/// under the rule, so one whose envelope cannot be read or parsed, or that pins
/// no wire version, is an error naming its path, never a skip.
pub fn corpus(
    archives: &Path,
    current: &serde_json::Value,
) -> Result<Vec<(String, serde_json::Value)>, String> {
    std::fs::read_dir(archives).map_err(|e| format!("cannot list {}: {e}", archives.display()))?;
    let released = archives.join("released");
    let entries = match std::fs::read_dir(&released) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot list {}: {e}", released.display())),
    };
    let mut sets = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot list {}: {e}", released.display()))?;
        if let Some(n) = numbered(&entry.file_name()) {
            sets.push((n, entry.path().join("envelope.schema.json")));
        }
    }
    sets.sort();
    let mut found = Vec::new();
    for (set, path) in sets {
        let document = read_envelope(&path)?;
        let pinned = wire(&document);
        if !pinned.is_u64() {
            return Err(format!(
                "{} pins no wire version; a released set's envelope must",
                path.display()
            ));
        }
        if pinned == *current {
            found.push((format!("released/{set}"), document));
        }
    }
    Ok(found)
}

fn validators() -> &'static [(String, jsonschema::Validator)] {
    static VALIDATORS: std::sync::OnceLock<Vec<(String, jsonschema::Validator)>> =
        std::sync::OnceLock::new();
    VALIDATORS.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let current: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("../../schemas/envelope.schema.json")).unwrap(),
        )
        .unwrap();
        let current = wire(&current);
        assert!(
            current.is_u64(),
            "the current envelope pins its wire version"
        );
        // An empty corpus is not checked against the release record here:
        // `integration::release_formats`'s check refuses a recorded release
        // whose archive is missing, and a release whose wire version has since
        // moved has no set under the current one.
        let archives = root.join("tests/fixtures/published-schemas");
        corpus(&archives, &current)
            .unwrap_or_else(|why| panic!("the envelope corpus: {why}"))
            .into_iter()
            .map(|(label, document)| {
                let validator = jsonschema::validator_for(&document)
                    .unwrap_or_else(|e| panic!("schema set {label}: not a schema: {e}"));
                (label, validator)
            })
            .collect()
    })
}

/// Panics when a released schema under the same wire version refuses
/// `envelope`: the change that produced it was breaking, and
/// `output::SCHEMA_VERSION` should have moved.
#[track_caller]
pub fn assert_accepted_by_archives(envelope: &serde_json::Value, label: &str) {
    for (set, archived) in validators() {
        if let Err(e) = archived.validate(envelope) {
            panic!(
                "{label}: schema set {set}, published under the same envelope wire version, \
                 refuses this envelope ({e}); a breaking change moves output::SCHEMA_VERSION \
                 (DEC-997.1)\n{envelope}"
            );
        }
    }
}
