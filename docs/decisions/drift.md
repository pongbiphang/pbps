# Drift

How `verify` and `status` compare the recorded state with the live one. Part of
the [decision record](../DECISIONS.md), which says how to add an entry here.

<a id="decision-9"></a>

9. **Drift compares the managed set only**; expressions are never parsed —
   after apply the DB's stored form is read back into `state_json`, and the
   differ side uses the dialect's lightweight normalization.

<a id="decision-20"></a>

20. **Drift needs `observed_ids`, not the recorded mapping on both sides.**
    `diff` matches by uid, so two sides sharing one ids file see only attribute
    changes; a hand-added or hand-dropped column would be invisible. The live
    side is identified by what is there, with `Uid::derived` (deterministic, so
    a hook payload is stable) for objects that have none. Never use `derived`
    to mint a real identity — two branches would collide.

<a id="decision-25"></a>

25. **`verify` exits 2 on drift**, and drift includes what the differ cannot
    phrase: `DriftReport.unexpressible` carries those, so the findings, the
    envelope and the **`on_drift` hook** all see them. A parallel path for them
    exited 2 correctly and skipped the hook, which is the one thing a scheduled
    drift-watch exists for. `unmanaged: error` is the same shape: the database
    was read successfully and the project's own policy refused it, so it is a
    finding (exit 2), not `environment.unreachable` (exit 1). Distinct from 1 for a tool failure: a
    scheduled drift-watch wakes different people for each. `status` always
    exits 0 — it is a report, and one unreachable environment must not cost
    the operator the other five lines.

<a id="decision-36"></a>

36. **`status` findings are warnings on purpose.** It always exits 0 (decision
    25), so an error-severity finding would make `result` disagree with the exit
    code. The per-environment truth is in `state`.

<a id="decision-44"></a>

44. **A drift report keeps both halves.** `diff` returns `Err(errs)` and throws
    away the changes it *had* expressed; `diff_partial` returns both, and
    `verify` uses it. `plan` keeps the `Result`: a plan that cannot express
    every difference must not be applied at all, and that is the one place the
    two callers differ.

<a id="decision-45"></a>

45. **`status` reads the lock even when the ledger is empty.** `state::lock`
    calls `ensure_tables`, so a lock held over an empty ledger is what a *first*
    `bootstrap` looks like while it runs — and what an interrupted one leaves
    behind. Not in the `NotInitialized` branch, though: `dbo.__pbps_state` being
    absent means nothing ever took a lock **by any path the tool controls** —
    but a hand-dropped state table leaves the lock behind, so both branches read
    it. What makes that safe on a first run is that `lock_holder` and `unlock`
    now attempt the statement and read the server's error number: **208**
    (invalid object name) means absent and answers "no lock", **229**
    (permission denied) and everything else stay errors. `unlock` had the same
    confusion and could not release a lock that outlived its state table.
    **Never ask `OBJECT_ID` instead**: metadata visibility hides an object from a
    principal with no permission on it, so it answers NULL for a lock table that
    exists and is held — turning "not authorized to look" into "no lock".
    `HAS_PERMS_BY_NAME` does not separate them either (measured: 0 for both).
    `DbError::server_error_code` (`server_error_number` until 193) exists so
    `pbps-mssql` can read the code without a second crate naming `tiberius`.

<a id="decision-125"></a>

125. **`status` reports a permission the declarations cannot hold as drift,
    as `verify` does.** 95 and 105 carried such a permission beside the
    schema, not in it, so `verify` could report it and every command that
    records a state could refuse it — and `status`, which computes the
    same checksum from the same schema, could not see it: a `DENY` on a
    managed role read "ok" on the status screen and "drift" from `verify`.
    `status` now applies `verify`'s own filter (a managed role's, not an
    unmanaged one's) to what introspection could not express, and records
    drift with the permission named, before the checksum it cannot enter.

<a id="decision-192"></a>

192. **`status` decides the row verdict before it writes the inventory, and
    lands a failed read last.** The third instance of the shape 159 and 168
    named: a check that ended the function hid every check after it. The row
    read was the last such return, and what followed it — the managed
    limitations, the unreadable modules, the objects `unmanaged: warn/error`
    sees — needs only the catalog, which had already succeeded, so a read that
    failed was reported *instead of* a stray object rather than beside it. The
    obvious fix, moving those checks above the read, changes what the row
    says on the ordinary path: `record_drift` yields to a state already on the
    row, so a row that moved beside an `unmanaged: warn` would have read
    "warning" with drift demoted to a supplemental issue. So the verdict is
    computed first, as a `Result<bool, String>`, and recorded in two places:
    drift immediately, keeping its rank over the warning; the failure at the
    very end, through `record_unreachable`, which keeps whatever is on the row
    and moves the previous primary state into the issues. The assembly is a
    sync function handed the read's result, so a test can hand it a failure;
    the two tests that do fail against the old return with exactly the
    missing finding.

<a id="dec-1804-1"></a>

**DEC-1804.1. Verify classifies an unanswered comparison at the failing step.**
An `anyhow` catch-all labelled missing and empty ledgers, damaged or newer
snapshots, and denied reference-row reads `environment.unreachable`, even
after the server had answered. `VerifyFailure` carries the ID and original
error and deliberately has no `From` conversion: each fallible step must
choose its classification. Only connecting uses `environment.unreachable`.
The ledger result distinguishes `state.uninitialized`, `state.no-entries`,
and `state.unreadable`; managed catalog and row reads use
`environment.unreadable`, and other operational comparison failures use
`verify.failed`. Policy findings and drift retain their existing exit-2
behavior. The typed ledger cause, target label, human error, and single JSON
envelope remain intact, with exit 1 for an unanswered comparison.

The boundary is the step, not an engine-message parser: finer permission and
snapshot-version causes remain the general diagnostic work in #1405. Real
PostgreSQL and SQL Server regressions cover absent/empty ledgers, malformed
and future snapshots, denied ledger and declared-row reads, wrong passwords,
and repaired successful reads; the refused-TCP control retains the connection
ID. Reverting the classification reproduces the mislabel without changing
the failures' underlying causes. Other commands' classifications are outside
this fix.

<a id="dec-2855-1"></a>

**DEC-2855.1. A kind a plan cannot yet change is decided once, in the model: one classification, a compared form, a recorded form, a buildable form and one drift report.**
Text search objects (DEC-2728.1) are held by name only: no identity record, and no
plan creates, alters or drops one. Every consumer of a whole `Schema` assumed
that everything in it has an identity and can be planned, and decided what to do
with such a kind at its own call site, with "treat it like a table" as the
default. On `master` that was already inconsistent before a second such kind
existed: a state recorded every live object (declared or not) while `verify`
compared only the recorded ones, so an undeclared object read as drift once it
was dropped; the checksums leave the kind out, so `status` and the `plan --db`
gate called an environment clean where `verify` named a dropped or changed
recorded object (#2846); the bootstrap emptiness check counted an undeclared
object; the rebuild comparison read an object only the catalog holds as an
"unrelated schema edit"; two copies of the whole-schema type normalization knew
no name-only kind. Patching each site (the first attempt for sequences was
fourteen call sites in one PR, and every review round found another) leaves the
next consumer and the next kind to repeat the mistake, because the compiler
cannot tell a consumer that has decided from one that has not.

The rule lives in `pbps-model` (`name_only.rs`), in the only functions that know
which fields of `Schema` are which:

- **One classification.** `Schema::classify` splits a `Schema` into the plannable
  kinds and the name-only kinds by exhaustive destructuring (no `..`). A new
  field fails to compile there until it is classified; the other functions are
  built on it, and nothing else enumerates kinds. A kind that gains plans moves
  out of `NameOnly` and every consumer follows.
- **Compared form** (`compared_with`; `pbps_dialect::compared::{compared, spelled}`):
  type spellings normalized for every kind, and a name-only object kept only where
  the other side names it, by key. A drift comparison projects the live side onto
  the record's names (`recorded_matches`); a comparison of peers projects each onto
  the other (`equal_as_compared`; the rebuild comparison). The projection needs no
  dialect and lives in `pbps-model`; the normalization needs one, and `pbps-model`
  cannot depend on `pbps-dialect`, so the wrapper is in `pbps-dialect`, the lowest
  crate that sees both. It replaces the two copies (`canonical_schema` in
  `pbps-diff`, `types_as_the_dialect_spells_them` in `pbps-cli`).
- **Recorded form.** A state records a name-only object only where the
  declarations name it (`as_recorded`, applied in `managed_state_once` to every
  recording from a read: `snapshot`, `baseline`, `bootstrap`). An apply and the
  staged checkpoint and closing entries carry the previous record forward
  (`as_recorded_after_apply`), since no plan can have changed one and what the
  read-back holds of it is not the plan's result. An object nothing names has no
  identity, so recording it would make dropping it drift.
- **Buildable form** (`buildable`): without the kinds no plan can build, for a
  build from nothing (`pbps_diff::bootstrap`, `lower_between`: the rehearsal and
  the resolver). The differ from nothing refused a held object by name before.
  The ordinary differ still refuses a declared one, so no plan claims to have
  made it.
- **One drift report** (`Schema::name_only_drift`): a recorded name-only object
  that is gone or changed, called by `verify` (as `unexpressible` drift, replacing
  `only_recorded_search_objects` and the differ's "arrives with a later part"
  wording), `status` and the `plan --db` drift gate. The checksums are unchanged,
  so no format version moves.

`refuse_pinned_movement` deliberately never reads a name-only kind: nothing a plan
promised can move one, and the carried record never takes what the read-back
holds. Serializers, per-kind validators, identity resolution and the role and
collation projections are not comparers, recorders or builders and are left alone.
`apply` itself does not run the drift report: a plan is pinned to a baseline the
`plan --db` gate has already held to it.

Adding a name-only kind is a field of `NameOnly`, a line in each of its functions
(the compiler lists them) and one row of the table-driven test in
`name_only/tests.rs`. Standalone sequences (DEC-2721.1) were the second.

<a id="dec-3028-1"></a>

**DEC-3028.1. `pbps diff` compares the declarations with a live database by name, without the ledger, and reports text apart from structure.**
`verify` answers "has the database moved since pbps recorded it" and needs a
ledger; nothing answered "does this database hold what the declarations say"
for a database pbps never deployed. `diff` reads the catalog through the
reader `verify` uses and compares it with the declarations in `plan`'s
direction. It never reads `__pbps_state`, takes no lock and writes nothing.

- **Pairing is by name.** A ledger is what holds an identity for a live
  object; without one, both sides resolve identities from one scope (the
  declared names and the identity files' names), so a name on both sides is one
  object and a renamed one is a drop and a create. Guessing a rename from
  shape would be a rename decision (SPEC 14.3). The report adds
  `diff.names-only` when its changes could be one rename.
- **Text is compared apart.** The engines store an expression in their own
  spelling, and the differ compares text exactly, so a hand-built database
  would report every check as dropped and added. The changes are computed with
  the declared text overlaid where the object stands on both sides, and each
  overlaid text that differs is listed with both spellings. Not judging
  equivalence is deliberate: proving two spellings equal needs each engine's
  expression grammar, and a wrong "equal" here would hide a real difference.
  Both lists count as findings, since the command cannot tell a respelling
  from a changed rule.
- **No record, so no recorded projection.** The overlay takes a derived
  domain's DEFAULT, when its declaration omits one, for the copy the engine
  made of its base's at creation (DEC-2537.1). Without a record, only a
  default equal to the base domain's own is taken for that copy; any other is
  compared.
- **What the read left out is no difference.** A declared object that the
  read names as left out and that is absent from what it read back (an
  encrypted procedure, a PostgreSQL table with a rewrite rule) is set aside
  before the comparison and reported as `diff.not-compared`, never as a
  create. An object the read holds is compared whatever part of it was left
  out. One rule for every kind of object the read can omit, not one per kind.
  An undeclared relation the read left out still exists, so it is listed as
  unmanaged and `unmanaged: error` refuses it, as every command counts it
  (DEC-3038.1).
- **Declaration problems are exit 1.** Exit 2 means the database differs;
  declarations that do not load leave the question unanswered.
- **Outside the comparison:** roles, grants, row security and declared rows.
  Their comparisons need the recorded state (what pbps granted, which rows it
  owns), which this command does not read.

It is not a plan: no option writes SQL or a plan file, and the changes carry
no risk gate. The command lives in `pbps-cli` (`deploy/live_diff.rs`) over
`pbps_diff::diff_partial` and touches no engine crate.

<a id="dec-3038-1"></a>

**DEC-3038.1. The unmanaged inventory names every kind the database holds outside the managed set, and a sequence is judged only where a caller says which are its own.**
SPEC §8.2's policy is about the other objects in the same database, but three
kinds escaped it in every command that applies it (#3038): a relation the read
leaves out whole, a text search object and a standalone sequence. A table with
a rewrite rule, a dictionary or a sequence nobody declared was neither listed
nor refused under `unmanaged: error`.

- **An omitted relation is counted in the cut.** Its definition is absent from
  the read, its name is not. The cut every reader goes through
  (`scopes::cut`, and the one `status` makes) adds the names outside the
  managed set to `Scoped::unmanaged`, so every command's inventory and the
  read's own policy count it. The two per-command copies (`managed_state_once`
  and `pbps diff`) are gone.
- **A text search object is judged by its identity.** The cut keeps every one
  the database holds (DEC-2728.1); the inventory lists those no identity names,
  as it does a table, and one the read could not express is carried with the
  other unreadable objects, judged the same way. `plan --db` judges by the
  recorded identities plus the declared ones the record does not hold yet,
  which are the project's too. A recorded one being renamed keeps its recorded
  name, the one the database still holds until the plan runs. `apply`'s
  baseline read judges the same way with the plan's identities
  (`CatalogPolicy::applying`), or it would refuse the plan `plan --db`
  accepted; its cut and checksum stay the record's.
- **A sequence is judged by the caller's list.** A standalone sequence has no
  identity (DEC-2721.1), so which ones are the project's is only known to the
  command: the record for `verify` and `status`, the declarations for `diff`,
  both for `plan --db` (a recorded one the declarations dropped is one the plan
  drops). The policy that runs inside the managed read (`snapshot`,
  `baseline`, `bootstrap`, `apply`) was passed no list here and judged no
  sequence: passing none is safe, while an empty or wrong list would call every
  sequence unmanaged and refuse a valid apply, whose closing read holds no
  declarations. Since DEC-3124.1 `snapshot`, `baseline` and `bootstrap` pass
  the declarations, and only `apply` passes no list. Rejected: giving sequences
  an identity, which is a format change far larger than this gap.

<a id="dec-3124-1"></a>

**DEC-3124.1. A recording from the declarations judges standalone sequences by the declarations; an apply judges none.**
Issue #3124. DEC-3038.1 left the policy inside the managed read with no list of
the project's sequences, so `snapshot`, `baseline` and `bootstrap` under
`unmanaged: error` accepted a database holding a sequence nobody declared, and
recorded it as unchanged.

- **The three recording commands pass the declarations**
  (`CatalogPolicy::declaring`). Each holds them, and each records only the
  sequences they name, so the declared ones are the project's and any other is
  unmanaged: named under `warn`, refused under `error`, before anything is
  recorded.
- **`snapshot` uses the declarations and not the previous record too.** Its
  record keeps only declared sequences. A recorded sequence whose declaration
  was removed would otherwise leave the record without a word under every
  policy, and the next `verify` would be the first to name it.
- **The list is its own field, and absent is not empty.** `None` judges no
  sequence; `Some` of an empty map calls every sequence somebody else's. The
  field is not derived from the read's reference schema, since an apply's
  reference names no sequence and would read as the empty list.
- **An apply passes no list.** The issue asked for "the plan's result". No
  plan touches a sequence, so the plan's result is the previous record
  (`NameOnly::after_applying`), and the record does not hold a declared
  sequence the database already has until the next recording. `plan --db`
  accepts that plan, because it judges by declared and recorded together; an
  apply holding the record alone would refuse it, which is the mismatch
  DEC-3038.1 ruled out for text search objects. What stays uncovered is a
  sequence nobody declared that appears between `plan --db` and the apply, or
  before the apply of a plan made offline. `verify` and the next `plan --db`
  name it.
- Rejected: carrying the declared sequence names in the saved plan, so that an
  apply could judge as `plan --db` did. It is a plan format change for a window
  the next read closes, and a plan would carry names of objects it does not
  change.

<a id="dec-3280-1"></a>

**DEC-3280.1. `snapshot` compares the recorded state with the database as `verify` does: a comment is no difference for either.**
Issue #3280. `StateSnapshot::matches` compared the whole schema, comments
included, while `verify` leaves every comment out (DEC-2729.1). A comment written
by hand on a held table, column or index therefore read as "no drift" from
`verify` and was refused by `snapshot` (`differs from the state recorded`),
whose message points at `verify`. The user followed the pointer to nothing.
Measured on 16.15 and 18.6.

- **One rule, one function.** `matches` clears the comments of both sides with
  `Schema::clear_descriptions`, the call `verify`'s `without_comments` makes.
  Which comments a drift comparison reads is decided there only; a comment kind
  added later is covered by both commands at once. Everything else `matches`
  compared (the name-only kinds kept where the record names them, DEC-2855.1)
  is unchanged.
- **Declared comments are not read either.** Measured first: today `verify`
  does not count a comment the project declares, because the record cannot tell
  a declared comment from another one (DEC-2729.1: the plan compares the declared
  text itself). So the rule is the same for every comment, and `snapshot` no
  longer refuses over a declared one edited by hand; `plan --db` plans the
  `SetComment` that puts it back. Rejected: the issue's second option, making
  `verify` name the comment difference, which reverses DEC-2729.1 and makes
  every undeclared comment drift.
- **`snapshot` still records the comment.** Only the comparison leaves comments
  out; what is recorded is what the database holds, as before.
- **Other comparisons of a recorded state with the live one, left as they are.**
  `status`, `verify`, `plan --db`, `apply` and a staged apply's pre-check
  already compare through `drift_checksum`, which is comment-free, so no change
  was needed. A resumed staged apply compares a checkpoint with
  `state_checksum`, comments kept, on purpose: no statement of the plan ran
  between the two reads, so nothing may differ, not even a comment (DEC-3377.1).
  `state diff` compares two ledger entries, never the live database, and
  `diff` compares the declarations by name; a comment the declarations hold is
  theirs to compare (DEC-3028.1).
- **SQL Server is not affected.** It holds no descriptions
  (`Dialect::holds_descriptions` is false) and its read has no extended
  properties, so both sides carry none and the comparison was already the same.
- **Pinned by** `a_snapshot_matches_a_database_that_differs_only_in_comments`
  (unit) and, live on 16 and 18,
  `snapshot_agrees_with_verify_about_a_table_or_column_comment_written_by_hand`
  and `snapshot_agrees_with_verify_about_an_index_comment_written_by_hand`,
  each with the negative that a structural drift is still refused by
  `snapshot` and named by `verify`.

<a id="dec-2884-1"></a>

**DEC-2884.1. The drift report of a name-only object names the attributes that differ, from one walk per kind that the planning refusal shares.**
Issue #2884. `Schema::name_only_drift` (DEC-2855.1) said that a recorded sequence
"differs from the definition recorded for it" and no more: the whole-value
inequality that produced it knew no attribute, so the person compared the record
with the database by hand. The planning refusal for the same sequence already
named each attribute (DEC-2721.1).

- **One walk per kind, in the model.** `Differs::differences(recorded, now)`
  (`name_only.rs`) is what `drift_of` requires of every name-only kind, so a new
  kind cannot compile without saying what differs. `Sequence` and `SearchObject`
  implement it. The sides are named in the signature: `recorded` is what a record
  or a target holds, `now` what it is compared with. The refusal calls it with
  the target's sequence as `recorded` and the declared one as `now`; the drift
  report with the record and the live one. `pbps-diff` keeps only its wording
  (`declared`, `target has`); the report's is `now`, `recorded`.
- **The refusal text did not move.** Measured on the code before and after, for a
  pair that differs in all seven attributes: `sequence `app.s`: it differs from the
  target's (type: declared bigint, target has integer; start: declared 100, target
  has 1; increment: declared 7, target has 1; min: declared 10, target has the
  engine's default; max: declared the engine's default, target has 1000; cycle:
  declared true, target has false; cache: declared the engine's default, target
  has 5); changing one arrives in a later part of #2721, and for now it stands as
  the target holds it (DEC-2721.1)`
  (`a_sequence_differing_in_every_attribute_is_refused_in_one_fixed_sentence`).
- **The report appends to the sentence.** The sentence keeps its start, so each
  test and script that looks for it still finds it. For the same pair:
  `sequence `app.s` differs from the definition recorded for it (type: now bigint,
  recorded integer; start: now 100, recorded 1; increment: now 7, recorded 1; min:
  now 10, recorded the engine's default; max: now the engine's default, recorded
  1000; cycle: now true, recorded false; cache: now the engine's default, recorded
  5)`. A dictionary: `text search dictionary `app.d` differs from the definition
  recorded for it (option `acceptable`: now not set, recorded `1`; option `added`:
  now `x`, recorded not set; option `stopwords`: now `russian`, recorded
  `english`)`. A configuration: `text search configuration `app.c` differs from
  the definition recorded for it (mapping `asciiword`: now [`app.d2`], recorded
  [`app.d1`, `app.d2`]; mapping `hword`: now [`app.d1`], recorded not set)`. A
  mapping's dictionaries are in brackets, as the declaration writes the list, so
  that its commas are not the sentence's; an alias left with none reads
  `mapping `word`: now [], recorded [`app.d1`]`. A gone object is unchanged: `sequence `app.s` was recorded and is no longer in the
  database`.
- **One entry per key of a map.** A dictionary's options and a configuration's
  mappings give one entry per key, in the map's order, `not set` on the side that
  lacks the key; never the whole map.
- **Never none.** `NameOnlyChange::Changed` holds `Differences`, which is
  `Named(first, rest)` or `Unattributed`; an empty list is not a value. A kind that
  returns nothing for two unequal values reads: `opaque `a` differs from the
  definition recorded for it (its kind names no attribute that differs)`
  (`an_inequality_a_kind_cannot_attribute_is_said_so_and_never_printed_empty`, with a
  test-only kind).
- **Escaped once, where the kind builds it.** A `Difference` holds text a person
  reads. A free string (an option's key or value, a mapping alias) goes through
  `Escaped` and is quoted in backticks like the names beside it; the `Display` adds
  no escaping, so nothing is escaped twice. A value holding a backtick, a line
  break, `; ` and a backslash prints `option `path`: now `C:\\x`` and
  `now `a`b\nc; d`` (`a_free_string_is_escaped_once_and_never_a_second_time`).
- **No saved format moves.** The report is computed from two schemas and never
  stored. `verify`, `status` and the `plan --db` gate print the same `Display`, so
  one change reached all three.
- **Pinned by** the unit tests above, and by live assertions on 16 and 18 in
  `a_recorded_sequence_that_was_dropped_renamed_or_altered_is_drift_by_name_and_an_unrecorded_one_is_not`
  (`increment: now 7, recorded 5`) and
  `a_recorded_text_search_object_that_is_dropped_or_changed_is_drift_everywhere`
  (`option `accept`: now `false`, recorded not set`).
