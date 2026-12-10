# Published schema contracts

This directory holds the archive of each released schema set, and nothing
before the first release. The numbered per-change copies that earlier
development builds wrote were deleted with the rest of the pre-release
compatibility machinery (DEC-3406.2, #3406): no consumer ever read them.

A change to the published schema contract adds nothing here. Before the first
release it moves the set's fingerprint and nothing else: regenerate the
top-level copies (`pbps schema`), and write no number and no archive. After a
release the first change of a cycle writes `integration::SCHEMA_VERSION` as the
released number plus one, once. A release archives the complete set under
`released/<n>/` (`<n>` is the released number), with the one procedure in
[docs/RELEASE-FORMATS.md](../../../../../docs/RELEASE-FORMATS.md). An archive
is never rewritten.

The envelope corpus (`tests/support/envelope_archives.rs`, DEC-997.1,
DEC-1038.1) reads every `released/<n>/envelope.schema.json`: every emitted
envelope must keep validating against each one that shares the current wire
version. Before the first release there is none, and the corpus is empty.

Comparison uses parsed JSON and excludes only the top-level
`x-pbps-tool-version` and `x-pbps-schema-version` annotations. Whitespace and
object-key order do not count; all other content, including editor descriptions
and array order, does. The fingerprint is a hash of exactly that content.

The schema-set version is independent of the emitted envelope's
`schema_version` and the saved-plan/state format versions (SPEC 9.8, 14.2;
DECISIONS 465).
