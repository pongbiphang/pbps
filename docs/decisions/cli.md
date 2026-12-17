# Commands, exit codes and the envelope

Exit codes, the findings envelope, published schemas, flags, and how messages
address the operator. Part of the [decision record](../DECISIONS.md), which says
how to add an entry here.

<a id="decision-18"></a>

18. **`docs` output must stay deterministic and self-contained** — identical
    declarations produce byte-identical files, and the HTML references nothing
    external (the air-gap rule applies to artifacts). That is why the ERD
    travels as Mermaid source rather than a script-rendered diagram.

<a id="decision-34"></a>

34. **There are three exit codes, and the split is the feature.** 0 clean, 2 the
    command answered and found something to act on, 1 the command could not
    answer. `Found` (was `DriftFound`) carries the 2; an empty message means the
    detail is already printed. A pipeline that cannot tell 1 from 2 wakes the
    wrong person half the time.

<a id="decision-35"></a>

35. **One findings envelope, not one shape per command** (`cli::output`). A
    command's own payload rides in `data` — `verify`'s drift report, `status`'s
    rows, `explain`'s explanation — and never replaces the envelope. `id` is
    stable and is what a future `policies:` block will re-weight, so it must
    survive a reworded message. **The hook payload is deliberately not wrapped**:
    a script's input must not change shape because someone added a flag for
    their own eyes.

<a id="decision-37"></a>

37. **The vendor annotation formats stay outside the binary**
    (`scripts/findings-to-github.py`). Each one compiled in has to be kept
    working forever, including for users who run neither.

<a id="decision-39"></a>

39. **`explain` always exits 0 and needs no connection.** It is the reviewer's
    command, and the reviewer may have no checkout and no credentials; the gate
    is `apply --allow`. A target is optional and answers only the question no
    file can — whether that environment is mid-deployment.

<a id="decision-40"></a>

40. **The prompt is a wrapper, never a shortcut.** Answers become ordinary
    `Intent`s through the same `resolve`, so the artifact is identical.
    Similarity orders the candidates and never decides; nothing is charitably
    interpreted; a partial answer records nothing. `--no-input` declines a
    prompt and can never answer one — that is why it is safe in an alias, and
    why SPEC 14.3 still refuses `--assume-renames`.

<a id="decision-41"></a>

41. **The editor schemas are generated from the loader's own types**, so
    `deny_unknown_fields` reaches an editor as `additionalProperties: false`.
    A schema that accepted more than the loader would be worse than none. The
    copies in `schemas/` are pinned to the binary by a test; regenerate with
    `pbps schema --kind <k> --out schemas/<file>`. Where a *semantic* rule
    outlives the derive's shape, it is stated as a `oneOf`: a module declares
    exactly one kind (and `on:` only on a trigger), and `dev:` names exactly one
    backend. Both were blessing documents the tool then refuses. **Every branch
    must exclude every key the others require**, and with `{"type": "null"}`
    rather than `false`: `oneOf` means *exactly one* branch matches, so a branch
    that constrains only its own key lets a two-kind document through the moment
    another branch is disqualified for an unrelated reason — and `false` would
    refuse `procedure:` written empty, which serde reads as absent.

<a id="decision-43"></a>

43. **`--check` is read-only in every direction.** It refuses `--dev`, `--out`
    and `--sql` rather than ignoring them: a CI check that skipped the write
    would leave the previous run's plan.sql on disk for the job to review. The
    refusals sit with the other flag validations, before the command runs, so
    they reach the JSON envelope — the `--dev` half used to be a `bail!` after
    the writes, and the `--out` half was reached whenever the ids file happened
    to be current.

<a id="decision-47"></a>

47. **A flag is honoured or refused, never accepted and dropped.**
    `plan --db --format json` took the flag and ignored it — prose on success,
    empty stdout on failure, while the flag validations in the same invocation
    answered JSON properly. It is refused now, not implemented: `plan --db`
    produces an *artifact*, and its typed form already exists and is better than
    an envelope — `--out plan.json`, read back with `explain --plan --format
    json`. A second typed rendering would give a reviewer two documents to
    disagree about.

<a id="decision-48"></a>

48. **A path is spelled with `to_str`, never `display()`, before it is put in a
    command.** On Unix a filename is bytes; `display()` substitutes U+FFFD,
    which `shell_arg` neither refuses nor leaves bare — so a lossy path came
    back neatly quoted, naming a file that does not exist. A path that cannot be
    spelled is in the same position as one that cannot be quoted: the
    placeholder, with the literal printed where nothing can execute it. The same
    path must also stay out of `output::Location`, whose `file` is a **`String`**
    for this reason: serde's `Path` impl *fails* on non-UTF-8, so a `PathBuf`
    there made that failure the whole envelope's — `explain --format json`
    printed nothing at all. `Finding::at` drops the location rather than store a
    lossy one that points at a different file.

<a id="decision-50"></a>

50. **`shell_arg` has now been wrong about shells five times.** Single quotes in
    `cmd`; backslashes; `!` under delayed expansion; a leading `-`, which no
    quoting can carry because the shell strips the quotes and clap then reads a
    flag (the `--opt=value` form would work, and was declined — it changes every
    advertised command to buy a hyphen-leading name); and a leading `@`, which
    PowerShell splats in argument position. Every one was found by someone
    testing rather than by reasoning, which is the argument for the placeholder
    being the default answer rather than the last resort.

<a id="decision-196"></a>

196. **A message names a command only to a caller who can run it, and the
    target carries which one that is.** The staged checkpoint refusal was given
    a pointer to `pbps status` (192's sibling, #15): the checkpoint records the
    movement, so `verify` reads clean, and `status` shows the refusal again as
    the failed entry's reason. True for half the callers. `status` takes no
    target at all — it reports on the environments `pbps.yml` configures
    (SPEC 9.2) — so a run that named its database with `--db` was sent to a
    command that answers about other databases, or says none are configured.
    The refusal exists to say where the record is; a pointer that cannot be
    followed is worse there than no pointer.

    The condition is not guessable from what the message had. `Target::label`
    is the environment name for `--env` and a redacted `server/database` for
    `--db`, and the two are the same *kind* of string: reading the origin off
    the label is a heuristic. So `Target` carries `environment: Option<String>`,
    set where `--db` and `--env` are already told apart, and the message asks
    it. The sentence stands without the pointer — "the list above is the record
    of what moved" is the answer — so the `--db` form loses nothing but a dead
    end. Measured against the live server, the same shape sits in `doctor`,
    whose remedies spell `--env <redacted label>` for a `--db` target; that is a
    separate command and a separate issue, not scope here.

<a id="decision-197"></a>

197. **A remedy spells the target the way its caller named it.** 196 stopped a
    message naming a command the caller could not run; this is the same shape
    one level down, in the commands a remedy *is*. `doctor`'s per-environment
    remedies — `baseline`, `apply --staged --resume`, `unlock` — each require
    one of `--db` and `--env`, and all three spelled `--env` with
    `EnvDiagnosis::environment`. That field is the display name: the
    environment for an `--env` target, and `db::redact`'s `server/database` for
    a `--db` one. Measured against the live server, `doctor --db` offered
    `pbps unlock --env "localhost,14330"` — an environment `pbps.yml` does not
    have, in a line advertised as copy-pastable.

    So the diagnosis carries `env_name: Option<String>` beside the display
    name, `Some` only where the caller gave one (the `--env` argument, or a key
    of `pbps.yml` in the all-environments loop), and one `target_arg` builds
    the flag: the quoted name, or `--db <connection string>`. The connection
    string is a placeholder rather than the string itself — it carries the
    password, and remedies are printed into CI logs (`explain` already made
    this choice for its approval command, which is why it was not wrong).
    The field is not serialized: it repeats `environment` where it is `Some`
    and says nothing where it is `None`.

    Watching the reverted fix fail is what showed the live half was not being
    measured at all: `doctor_does_not_report_ready_while_the_lock_is_held`
    takes its lock through `docker exec`, and on a host where `docker` cannot
    reach the container it returns early and reports a pass. Under a shim it
    fails against the old spelling with the bad remedy in its output.

<a id="decision-213"></a>

213. **The declaration schema says what the loader accepts, and completes from
    what `fmt` writes.** `Permission::from_str` folds case and reads `_` or a
    space where the canonical word has `-`, so that a user who types what the
    engine prints (`VIEW DEFINITION`, `view_definition`) is not corrected
    (ADR-0010 §6). The editor schema listed the canonical words alone, so a
    schema-aware editor flagged `dbo.t: [SELECT]` while `pbps validate`
    accepted it — the editor stricter than the loader, and the editor is what
    a user reads first.

    The `items` schema is now two branches. A `pattern` says which spellings
    validate; an `enum` of the canonical words is what an editor completes
    from. One list could not do both: a closed list wide enough to accept
    every spelling would offer all of them as completions, and the word `fmt`
    writes would be one suggestion among four.

    The pattern is written out per character — `[Ss][Ee][Ll]...` — rather than
    with a case-insensitive flag, because JSON Schema's patterns are ECMA-262,
    which has no inline `(?i)`; a schema carrying one would be a pattern every
    validator reads differently. Both branches are generated from
    `Permission::ALL`, so neither can drift from the loader, and the tests
    assert each spelling against `Permission::from_str` as well as against the
    pattern — a pattern nothing runs is a claim, not a check.

    The padding is not `\s` either, for the same reason at a smaller scale.
    ECMA-262's `\s` is neither a subset nor a superset of Rust's
    `char::is_whitespace`, which is what `trim` asks: it omits U+0085, which
    `trim` removes, and includes U+FEFF, which `trim` leaves in place. Written
    with `\s` the schema would have broken *both* halves of 172 at once —
    refusing a padded declaration `validate` accepts, and blessing one it
    refuses — two characters wide in each direction. The class is scanned out
    of `char::is_whitespace` and written with literal characters, because the
    two readers of this pattern share no escape syntax: ECMA-262 spells U+1680
    `\u1680` and has no `\x{...}`, and the `regex` family the tests run it with
    is the mirror image. A literal character is what both read.

    `SCHEMA_VERSION` goes to 8, for the reason it exists: version 7 published a
    closed list that refused `SELECT`, and this one accepts it. A consumer
    keying on that number to cache or select an artifact could not otherwise
    tell the two apart, which is the drift detection the field is for.

<a id="decision-214"></a>

214. **The envelope's schema is published as one document with a branch per
    command, selected by `command`.** SPEC §9.8's shape has been a Rust type
    and an example since Phase 3.1; ADR-0015 decision 1 makes it the whole
    contract between the UI and the tool, and a contract nothing publishes is
    one nobody can check against.

    One document rather than one per command, because what a consumer holds is
    *an envelope*: it reads `command` and only then knows what `data` is.
    Publishing them separately would make it choose a schema before reading
    the field that decides which one applies. Each branch pins `command` to a
    constant, so `oneOf` picks exactly one and a payload that happens to fit
    another command's shape is rejected rather than silently read as that
    command's.

    Every branch is generated from the type the command serializes, the way
    the declaration and config schemas are generated from the loader's and the
    config's types (SPEC §14.1). The list of command-to-payload pairs is
    written once, in `envelope_branches!`, and a flow test reads the command
    names back out of the published schema and compares them with the
    commands `--help` says take `--format json` — so a command given the flag
    without a line in that list, or a line without the flag, is a failing test
    rather than an envelope nothing describes.

<a id="decision-215"></a>

215. **`plan --db` stays outside the envelope set.** #64 asked whether the
    connected plan should join it now that a UI will trigger one (step 5).

    It does not, and the reason is the one SPEC §9.8 already gives: `plan --db`
    is not a read-only command. It connects, reads the ledger, and *writes the
    deployment artifact* — the file the checksum gate pins. What a reviewer
    reads from that artifact is `explain`, which does speak the envelope, and
    which reads the file rather than the run that produced it. A UI that
    rendered the producing run's own JSON would be showing a description of the
    artifact that was not computed from the artifact, which is precisely the
    gap the checksum exists to close.

    So the UI's trigger path stays: run `plan --db`, then read the plan back
    with `explain --plan --format json`. ADR-0015 decision 1's list of what
    speaks the envelope is exact and unchanged.

<a id="decision-216"></a>

216. **`state list` carries the ledger's columns, never the recorded schema.**
    The timeline the UI draws needs an id, a time, a kind, an operator and the
    provenance fields; the snapshot's `schema` and `ids` are the whole database
    twice over. A payload that carried them would send megabytes to a page
    drawing a list of dates, and they are what `state show` and `state export`
    are for — the second half of SPEC §14.1's row, deliberately not built here.

    `initialized` sits beside `entries` because an empty list is the one
    rendering that must never stand for "this database has no ledger" or "the
    server could not be reached". The three are a note plus `initialized:
    false`, a note plus `initialized: true`, and `unanswerable` with no `data`
    at all — three answers, as the repository's rule for absent, empty and
    unreadable requires.

<a id="decision-217"></a>

217. **A `--limit` too large saturates; it does not wrap and does not refuse.**
    `TOP (n)` takes a signed 32-bit count and the flag takes a `u32`, so
    `--limit 4294967295` cast with `as` became `TOP (-1)` and the server
    refused the whole query. A number meaning "more than there could ever be"
    turning into an error is the wrong answer twice over: the caller asked for
    everything and got nothing, and the message named a syntax error rather
    than a limit.

    Two guards, because they fail differently. The flag's parser refuses `0`
    and anything above `i32::MAX`, so a person who types a number the ledger
    cannot mean is told so by name. The reader saturates, because it is a
    library function whose caller need not be the CLI, and "as many as the
    server can return" is the only reading of a count larger than any table.

<a id="decision-220"></a>

220. **An `unanswerable` envelope exits 1, and never 2.** `state list`'s
    ledger-read failure built its own findings and returned `Found::reported()`,
    which `main` maps to `EXIT_FINDING`. The JSON said the question could not be
    answered while the exit code said there was something to act on — decision
    34's two audiences, given contradictory instructions by the same run.

    The branch goes through `output::or_unanswerable` like every other step in
    the command, so the envelope and the exit code are produced by one thing.
    That is the general rule: a command that reaches for `Found` on a path where
    it also emits `unanswerable` has routed a tool failure to the wrong person.

<a id="decision-221"></a>

221. **A table cell is escaped for the terminal; the JSON keeps the original.**
    `state list --format human` lays its columns out by counting characters, and
    `operator` and `reason` are free text: `--reason $'ticket-9\nwhy'` reaches
    the ledger as written, and a `failed` entry can carry a driver's multi-line
    message. A cell holding a line break ended its row early, so the rest of the
    row began again at column 1 and read as an entry of its own — a table that
    did not say "this reason had a newline in it" but said something false about
    how many times the database had been deployed to, in a command whose whole
    output is that list.

    Control characters are shown escaped (`\n`, `\r`, `\t`, `\u{7}`) rather than
    stripped: what was recorded is the point of the column, and a silently
    shortened reason is the same class of lie one column over. `--format json`
    is untouched — a consumer parsing the envelope wants the bytes the operator
    typed, and JSON has its own escaping for them.

    Applied to every cell rather than to the two that are free text today. The
    rule the repository keeps arriving at: prefer making the bad value
    unrepresentable over checking for it at the sites that happen to hold it now.

<a id="decision-223"></a>

223. **A field `serde` may omit is a field `schemars` must call optional.**
    `EnvDiagnosis` skips `permissions_unknown` when it is false and
    `absent_schemas` when it is empty — the good news, which is what an
    operator sees most. `schemars` has no way to know that: it reads
    `skip_serializing_if` as nothing at all and lists the field under
    `required`. So the published envelope schema rejected the healthy `doctor`
    output, and the contract ADR-0015 decision 1 rests on was broken by the
    first command to exercise it.

    `#[serde(default, skip_serializing_if = ...)]` is the pairing that keeps
    them honest, and it is what every other such field in the workspace already
    carried — these two were the only pair without it, which is why the sweep
    for this shape found nothing else. `default` on a type that is only
    serialized reads oddly for a moment and then reads correctly: the value the
    field takes when it is absent is exactly what `skip_serializing_if` says it
    was.

    The test that missed it was validating `doctor`'s envelope already — with
    no environments configured, so the type in question was never serialized.
    Covering a command is not covering its payload's nested types, and the
    envelope validation now runs `doctor` against a real environment, where the
    two fields are absent because the news is good.

<a id="decision-224"></a>

224. **The published envelope pins its own version, as it pins the command.**
    Each branch already fixed `command` with a `const`, because that is the
    field `oneOf` selects on. `schema_version` was left as a plain integer, so
    this document — the one a consumer written against envelope version 1
    validates with — accepted an envelope from a later version whose extra
    fields it does not describe.

    SPEC §9.8 says what that field is for: it is the version of the envelope
    alone, and it "moves when a consumer would have to change". A schema that
    accepts any value there says "fine" about the one case the field exists to
    refuse, which is this repository's oldest mistake in a new place — a reader
    told "not readable" and answering "nothing wrong".

    Pinned, a version bump is a validation error the consumer already has a
    branch for, at the moment the envelope arrives, rather than a payload
    silently read as something it is not. It also makes the bump a deliberate
    act on this side: `output::SCHEMA_VERSION` moves, the checked-in schema
    moves with it, and the drift test refuses to let one move without the other.

<a id="decision-435"></a>

435. **`state list`'s timeline reads five new ledger columns, never
    `state_json`, in the steady state (issue #103).** Measured before
    choosing: a 300-table snapshot recorded 50 times and read back through
    `SELECT_TIMELINE` transferred and deserialized ~28.4 MB of `state_json` on
    SQL Server (8.39s) and ~9.9 MB on PostgreSQL (609ms), against ~1.1 KB and
    ~700 B respectively for the columns the command actually prints — the
    issue's claim was reasoned, not measured, and the engines confirmed it on
    both dialects, not only the one the issue named.

    Two shapes were on the table, and the choice was architectural, not about
    which measured faster — nothing here measures a `JSON_VALUE`/`OPENJSON` or
    `jsonb` projection, so no performance claim is made against it:

    - **Columns** (chosen): `state_version`, `tables_count`, `modules_count`,
      `staged_completed`, `staged_total` beside `state_json`, written from the
      snapshot at `record` time. This is the third time `__pbps_state` makes
      this move — `kind`/`git_sha`/`plan_checksum`/`operator`/`reason` already
      exist so a reader can filter and count without parsing JSON (SPEC §8.1)
      — and it keeps that principle rather than making an exception to it.
    - **SQL projection** (not chosen): `JSON_VALUE`/`OPENJSON` on SQL Server,
      `jsonb` operators on PostgreSQL. Smaller PR, no migration — and it
      contradicts the reason the five existing columns exist, once per
      dialect, forever: every future field `StateSnapshot` gains at a new path
      would need two hand-written query fragments kept in step with Rust
      structs the compiler does not check, the exact coupling the projected
      columns were introduced to avoid.

    **The JSON snapshot format is untouched.** `CURRENT_VERSION` and
    `OLDEST_READABLE_VERSION` (`pbps-model::state`) do not move: the five new
    columns are a `__pbps_state` **table** change, not a `StateSnapshot`
    format change, exactly as the five existing projected columns never bumped
    it either. `record` writes them from the snapshot; nothing in `state_json`
    itself changed shape.

    **Nullable, because a row recorded before this shipped must still be
    listed** (DECISIONS 218: an entry this build cannot read is carried, not
    thrown — extended here to a row it has not yet been given the columns
    for). `timeline` reads the projected columns first; a row whose
    `state_version` is NULL is legacy, and its id is asked for in a second
    query, `SELECT id, state_json FROM __pbps_state WHERE id IN (...)`, sent
    only for those ids. A ledger with no legacy rows never sends it. Migration
    is idempotent and runs from `ensure_tables`: **measured**, SQL Server's
    `IF COL_LENGTH(...) IS NULL BEGIN ALTER TABLE ... END` evaluates the guard
    before it would need `ALTER` to act on the `THEN`, so a login holding only
    `SELECT`/`INSERT`/`DELETE` never needs it once migrated; PostgreSQL's
    `ALTER TABLE ... ADD COLUMN IF NOT EXISTS` is refused by ownership
    *before* the `IF NOT EXISTS` is looked at, even when every column already
    exists, so `pbps_pg::state::migrate_timeline_columns` asks a world-readable
    catalog probe first and sends the `ALTER` only when it says the columns
    are actually missing.

    **`timeline` asks the ledger's shape before it asks for a row.** A
    round-1 review finding caught what the first version of this entry's own
    promise did not yet keep: the columns above are nullable so a row
    recorded before they existed is still listed, but `state list` is a read
    and must not require `ALTER` or ownership to run — it cannot call
    `ensure_tables` to make an *unmigrated table's* columns appear, only a
    *row's* NULL columns were ever handled. `SELECT_TIMELINE` naming five
    columns that do not exist at all failed the whole call outright, not
    per-row, on exactly the ledger a real upgrade meets first — the
    development tests only ever exercised a table `ensure_tables` had
    already touched, which is why the gap shipped. The fix treats "the
    columns are not there yet" as a fourth known ledger shape rather than an
    error: `timeline` probes for the columns first (`COL_LENGTH` on SQL
    Server, the same world-readable catalog probe `migrate_timeline_columns`
    already uses on PostgreSQL — neither needs anything wider than an
    ordinary read), and an unmigrated table sends the pre-#103 six-column
    query instead, with every row routed through the same legacy fallback a
    partly-migrated ledger's NULL rows already use. One code path serves
    both shapes; nothing about the fallback itself changed.

    **The version gate is unavoidable, not merely present.** A second
    round-1 finding: the projected path parsed `state_version` into a
    `TimelineState` directly, so a row a newer pbps wrote — its columns
    populated like any other row's — was presented as ordinary data with
    counts, where the JSON fallback's `StateSnapshot::read_json` would have
    refused the same version as `Unreadable::UnsupportedVersion`. The two
    paths had come to disagree about what "readable" means. Fixed by giving
    `pbps_db::ledger::TimelineState` one constructor for the projected path,
    `from_projected`, that calls the new `pbps_model::check_readable_version`
    before it will build the value at all — checking and constructing are
    the same call, so a third path built later cannot skip the check either
    (the shape AGENTS.md asks for: prefer a failure unrepresentable over a
    branch that tests for it).

    **The version is checked before the other columns are decoded, not only
    before `TimelineState` is built from them.** A round-3 finding on the
    previous paragraph's own fix: `from_projected`'s check runs when it is
    called, but `projected_row` on both dialects computed `tables`/`modules`
    — decoding `tables_count`/`modules_count` out of the row — *before*
    calling it, as ordinary function-call arguments. A row a newer pbps
    wrote populating those two columns in a shape this build cannot parse
    (bound by construction from a version this build wrote, per
    `as_count`'s own doc comment — never true of *this* build's own rows,
    but nothing here controls what a newer one writes) failed the whole
    `timeline()` call on that decode, before `from_projected` was ever
    reached to refuse the row by version instead. The JSON fallback never
    had this gap: `read_json` checks the version before it touches the rest
    of the document at all, and it is exactly that ordering the projected
    path did not yet keep. Fixed by checking
    `pbps_model::check_readable_version` first, immediately after
    `state_version` is read and before `tables_count`/`modules_count` are
    touched at all; `from_projected` remains the only constructor and is
    still called to build the value once the check has already passed, so
    the two checks cannot disagree — the second one is guaranteed to
    succeed, which is what its `.expect` documents rather than skips.

    **`(None, None)` is the only pair that means "not staged."** A round-4
    finding: `staged_completed`/`staged_total` are two independently
    nullable columns, but `record` only ever writes both together or
    neither — the JSON side's `Option<StagedProgress>` makes the pair one
    field, not two, so it cannot come apart on any path this crate writes.
    `projected_row`'s catch-all arm read `(Some, None)` and `(None, Some)`
    the same as a genuine `(None, None)`, silently reinterpreting a row
    that had gone out of step as one that was simply never mid-deployment —
    exactly the "unreadable read as nothing there" AGENTS.md names, and on
    columns this PR itself introduces. `as_count`'s own doc comment states
    the rule this row breaks: a value `record` would never produce means
    "the row and this reader have gone out of step," reported rather than
    silently reinterpreted. A half-populated pair is that same rule, one
    column over — fixed by refusing it as `Unreadable::Malformed`, naming
    which column is present and which is NULL, rather than folding it into
    the `_ => None` arm.

    **The legacy fallback asks in pieces, not one statement, on both
    dialects.** A third: `select_legacy_state_json` bound one parameter per
    legacy id with no ceiling, and until a deployer runs a deployment after
    upgrading, every row on a ledger is legacy — the normal case immediately
    after this ships, not an exotic one. SQL Server refuses more than 2,098
    user parameters in one bound statement (`pbps_mssql::doctor::MAX_PARAMETERS`,
    measured and already shared with the object-permission queries there);
    `timeline`'s fallback there now asks in chunks of that size. A round-2
    review finding caught that the fix stopped one dialect short:
    PostgreSQL's extended protocol writes a Bind message's parameter count as
    an `int16`, so it has the same shape of ceiling, just a different number
    — **measured** against the pinned image (`pbps_pg::state::MAX_PARAMETERS`,
    the live test `a_query_may_bind_the_most_parameters_the_extended_protocol_represents`):
    65,535 bound parameters succeed, 65,536 are refused with "error parsing
    response from server". `pbps_pg::state::timeline`'s fallback now chunks
    by that measured number too, the same shape as SQL Server's fix, one
    dialect apart, with its own constant rather than the other engine's
    2,098 — a different protocol, not a reused number.

    **A fourth `Unreadable` case, not a third `Malformed`.** A row a fallback
    query cannot read because a principal was denied `state_json` is neither a
    build too old to read the format (`UnsupportedVersion`) nor a damaged row
    (`Malformed`) — reporting a permission gap as either sends an operator to
    upgrade a build that is fine or hunt for damage that is not there. A third
    `pbps_model::Unreadable::Denied(String)` variant, threaded through
    `pbps_db::TimelineEntry` (now typed `Result<TimelineState, Unreadable>`,
    not `Result<StateSnapshot, Unreadable>` — a timeline row reading only the
    projected columns never has the schema or the identity mapping in hand,
    and a type claiming to be a `StateSnapshot` while routinely holding neither
    would be lying about what it carries) and into `state list`'s own
    `Unreadable` schema as `denied`.

    **`doctor` does not yet ask for the right this migration needs** — SQL
    Server's `ALTER` on an existing ledger, PostgreSQL's ownership of it —
    because today's `Needed::Ledger` demands only `SELECT`/`INSERT`/`DELETE`
    once the ledger exists, and `Needed::LedgerCreation` covers `ALTER` only
    while it does not. A login or role holding exactly what `doctor` reports
    ready meets a driver error on its first `ensure_tables` after upgrading;
    both dialects now rewrite that failure to name the ledger, the five
    columns and the right needed rather than pass through the driver's own
    words (SQL Server's Msg 1088, PostgreSQL's "must be owner"). Closing the
    `doctor` gap itself is out of this PR's scope and tracked separately.

    Pinned by live tests on both engines: a `__pbps_state` created with the
    pre-#103 DDL is migrated in place by `ensure_tables`, a legacy row keeps
    listing its counts through the JSON fallback, and a row recorded
    afterwards reads them from the columns; the sharp test the issue names —
    a fully-migrated ledger whose `state_json` the reader's principal may not
    see still answers `state list` — on both dialects; `timeline` answers a
    ledger nobody has ever migrated, through the same path `engine::timeline`
    calls, never through `ensure_tables`; and a row a newer pbps wrote is
    `Unreadable::UnsupportedVersion` on the projected path exactly as an
    older pbps's JSON fallback already refuses it, beside the positive case
    that a supported version is not refused. Both dialects also pin the
    legacy fallback succeeding past their own measured parameter ceiling —
    2,098 on SQL Server, 65,535 on PostgreSQL — each with a revert-and-watch-
    fail cycle confirming the failure the fix removes names the protocol
    limit, not something incidental. Both dialects also pin a row carrying
    both an unsupported version and a count this build cannot parse being
    refused by its version — the whole `timeline()` call still succeeding —
    with its own revert-and-watch-fail cycle confirming the unfixed ordering
    fails the whole call on the count instead. Both dialects also pin a
    hand-written row with `staged_completed` set and `staged_total` NULL
    being refused as `Malformed`, the whole call still succeeding, with its
    own revert-and-watch-fail cycle confirming the unfixed catch-all reads
    it as "not staged" instead. A unit test pins a denied row rendering as
    denied, never as malformed and never with tables/modules silently
    reading zero, and another pins the projected path's version gate
    directly against `pbps_model::CURRENT_VERSION`/`OLDEST_READABLE_VERSION`.

    Superseded by DEC-3406.1 (#3406): `OLDEST_READABLE_VERSION` is gone; the projected path's version gate admits `CURRENT_VERSION` only.

    Superseded by DEC-3406.3 (#3406): no ledger is migrated, a table without
    the five columns is refused by the statements that need them, a row with
    no `state_version` is carried as unreadable without asking for its
    `state_json`, and the chunked fallback, the hook that chose between two
    timeline queries and `Unreadable::Denied` are gone. The
    steady-state rule still holds on SQL Server and PostgreSQL, now for every
    row: `state list`'s timeline never reads `state_json`. SQLite reads it for
    a row with no `state_version` alone (DEC-2950.12).

<a id="decision-465"></a>

465. **A published schema version identifies a fixed set of documents (issue #191).**
     `integration::SCHEMA_VERSION` moves once per merged change to the JSON
     content of any published schema kind, not per tool release or individual
     commit. All three kinds move together. Whitespace, object-key order and
     the top-level tool-version stamp are excluded; everything else, including
     editor descriptions, is part of this conservative content contract. Exact
     parsed-document equality is stronger than equal validation behavior and
     avoids pretending to decide arbitrary JSON Schema equivalence.

     Version 10 covers the accumulated changes after 9, including envelope
     version pinning, doctor optional fields, timeline unreadability variants,
     the positive state-list limit and later payload additions. The envelope's
     own wire version, saved plans, state snapshots and declaration formats do
     not move with this schema-set stamp. Existing version-9 publications have
     different contents; assigning a new number now cannot repair a cached
     legacy copy. Regenerate it from the updated binary or retain the exact
     document rather than relying on the old number alone.

     Tests archive the complete published set under its version, separately
     from the mutable top-level copies. The current generator must match the
     archive selected by its version, ignoring only the tool stamp. A future
     schema change therefore needs a new number and a new complete archive;
     old archives stay unchanged. Regenerating today's checked-in documents
     alone cannot make the version guard pass. An actual version-9 publication
     from `9a01bfa` pins the old acceptance of `state list` with `limit: 0`;
     the current document refuses it under a distinct schema-set version,
     while both accept a positive limit and reject a future envelope version.

     *Amended by [DEC-2412.3](process.md#dec-2412-3): the number names a
     release and not each change, a change moves the set's fingerprint, and no
     change adds an archive. A release archives the set under
     `published-schemas/released/<n>/`. The numbered archives that exist stay
     unchanged and are history.*

     Superseded by DEC-3406.2 (#3406): the numbered archives are deleted, the
     version-9 publication from `9a01bfa` with them, and no test selects an
     archive by number.

<a id="decision-481"></a>

481. **Explain's optional environment must use the saved plan's dialect.**
     SPEC 9.6 makes the file authoritative even beside another project's
     configuration. A pre-resolved `--env` target therefore has its driver
     compared with the saved plan's before any connection (#309). A mismatch
     becomes diagnostic context with no connection left to query, retaining the
     complete file explanation and exit 0. It uses the existing `unconfigured`
     target state and `target.not-ready` finding; no output envelope changes.

     A known mismatch also removes that environment's name from the approval
     command, leaving the existing environment placeholder. An environment
     whose configuration could not be read is still distinct: its engine is
     unknown, so its previous guidance remains. Matching environments and bare
     `--db` targets keep their behavior; the latter gets its driver from the
     plan regardless of any local project.

     The saved dialect string is deserialized as the shared `DialectName` and
     passed to `dialect_for` and `db::driver_for` (#310, 417). There is no second
     string-to-engine factory in `explain`. Unknown names retain their existing
     explanation error and `plan.unsupported-dialect` envelope. A future
     configured name requires a deliberate answer in both exhaustive selectors.

<a id="decision-485"></a>

485. **Connected JSON refusals retain the finding that answered the question.**
    A policy error and unresolved rename/drop intent already have typed findings;
    neither is an operational failure to be flattened into `plan.failed`.
    Connected planning emits those fields through the ordinary findings envelope
    before either artifact can be written. Its caller passes the reported
    `Found` result through unchanged, so the operational-error wrapper cannot
    emit a second envelope or misclassify the refusal. Genuine connection/read
    errors still use `unanswerable` and exit 1; finding refusals use exit 2.

    JSON policy and edition warnings live only in the envelope. Human output
    keeps its existing prose and refusal behavior. The connected count/check
    summary and help/SPEC contract follow decision 429; they do not replace the
    checksum-pinned saved plan, change policy or identity decisions, or grant
    any new execution authority. CLI regressions compare human and JSON paths,
    warning/error and unresolved/resolved cases, refused artifact preservation,
    operational errors, and real SQL Server edition warnings (#338–#341).

<a id="dec-997-1"></a>

**DEC-997.1. The envelope's wire version moves when an envelope could fail the
previously published schema, and not otherwise.** SPEC §9.8 says
`schema_version` "moves when a consumer would have to change". It did not say
whether an added field is such a change, and #996's review read it as one. The
test chosen is the published document itself: a consumer validating against it
is the consumer the envelope schema serves. The kind of change does not decide;
the validation outcome does.

- **Keeps the version.** A field added to an open object passes, because the
  document leaves it open. So does an optional field removed from one, and a
  field renamed there when the old name was optional. So does a type narrowed
  so that every value it now allows was allowed before, such as `number` to
  `integer` or a string to an enum. The schema-set version still moves for
  every content change (DECISIONS 465), so these are never unrecorded.
- **Moves the version.** A required field removed or renamed fails the old
  document. So does a type widened or changed so that a value the old schema
  refused can be emitted, and so does a new enum value. A field added to an
  object that constrains the properties it does not name fails it as well.
  Such an object restricts `additionalProperties` or `unevaluatedProperties`
  (to `false` or a schema), sets `patternProperties`, restricts
  `propertyNames`, or sets `maxProperties`. These move the version together with the
  schema's `const` (DECISIONS 224).

Moving the version on every addition was the alternative. It would make every
`data` addition a breaking change for consumers that only validate, and it
contradicts the practice DECISIONS 465 records: many fields have been added
under version 1. Some past changes would move the version under this rule, for
example the timeline's `denied` variant (DECISIONS 435). They are not
renumbered.

Two checks hold the part a reviewer cannot see.

- `integration`'s `only_the_named_envelope_objects_constrain_unnamed_properties`
  names the constrained objects, and fails when another appears. Today there
  are four:
  - `ResolverProfile`'s two variants. This is the configuration's own type,
    echoed by a connected plan, and it stays closed so `pbps.yml` refuses a
    misspelt key.
  - `Discovery`'s `observations` and `qualification` maps. They accept new
    keys whose values are `Observation`s, and nothing else.
- Every envelope the flow tests emit is validated against each archived
  schema set, from 16 on, that shares the current wire version (DEC-1038.1).

`pbps-ui`'s contract types use `deny_unknown_fields` on purpose. They ship in
the same binary as the CLI they read (ADR-0015 decision 6), and each addition
updates them in the same change.

*Amended by [DEC-1734.1](#dec-1734-1): until the first tagged release the
wire version stays 1. A change this rule would count as moving it is recorded
by the schema-set version instead, and it raises DEC-1038.1's
`FIRST_SET_UNDER_THE_WIRE_RULE` to its own set.*

*Amended by [DEC-2412.3](process.md#dec-2412-3): that change is recorded by the
set's fingerprint, and raises `FIRST_SET_UNDER_THE_WIRE_RULE` to the highest
archive that still validates the new envelope, or adds an envelope archive of
its own.*

Superseded by DEC-3406.2 (#3406): the emitted envelopes are validated against
the released sets only, of which there is none before the first release, and
no change raises a floor or adds an envelope archive.

<a id="dec-1038-1"></a>

**DEC-1038.1. DEC-997.1's wire-version rule is checked by validating the
envelopes the CLI emits against the archived schemas, not by comparing
schema definitions.** DEC-997.1 moves the wire version exactly when an
emitted envelope could fail a schema published before under the same
version. #1032 approximated that by comparing each constrained object's
definition with the archive by equality. That comparison missed breaking
changes elsewhere: a new enum value such as an `Outcome` variant, a changed
referenced definition, or a required field renamed or removed from an open
object. It also demanded a bump for compatible narrowings.

Every emitted envelope is now also validated against every archived
envelope schema, from set 16 on, stamped with the same wire version. The
check lives in `tests/support/envelope_archives.rs` and is called wherever
the tests validate an envelope: `support/demo.rs`'s `envelope_matches_schema`, the
resolver selection and discovery supports, which carry the closed
`ResolverProfile` and `Discovery` shapes, and `flow_pg.rs`'s connected
plan. That is exactly the rule, on real output, and
it needs no general JSON Schema containment (DECISIONS 465).
- **Starts at set 16.** Earlier sets under version 1 predate the rule, for
  example DECISIONS 435's `denied` variant.
- **Replaces the definition comparison.** A narrowing, such as
  `FmtData.mode` limited to `check|write`, now passes. Renaming
  `FmtData.mode` to `run_mode` with the published schema regenerated fails
  against set 16.
- **The cost.** A breaking change in a part no flow test emits goes unseen.
  It is covered only as far as the offline and connected envelope tests
  reach, the connected ones on the live CI jobs.

Superseded by DEC-3406.2 (#3406): the corpus is the released sets, from the
first release on; the numbered sets from 16 on are deleted, and with them the
floor.

<a id="dec-562-1"></a>

**DEC-562.1. An environment's engine is known from the project before its
secret is read, and a known mismatch is reported even when the secret is
unset.** DECISIONS 481 compared the plan's driver with a pre-resolved `--env`
target only, so an environment whose `url_env` was unset lost the engine with
the connection string. `explain` then reported it as merely `unconfigured`
and offered `--env <that environment>` in the approval command, which `apply`
rejects once the secret is supplied. A readable `pbps.yml` that configures the
named environment now carries its engine beside the resolution error, and a
mismatch is reported as in 481, without connecting and with the environment
replaced by the placeholder. An unknown environment, or no readable project,
still knows no engine and keeps the file-only behavior.

<a id="dec-1702-1"></a>

**DEC-1702.1. Warnings gathered before a failure ride on its error to the
envelope (#1702).** A step that learnt something it could not check, then
refused for something else, printed the warning on stderr and failed, so the
`--format json` envelope written for the failure held the refusal alone and
lost the warning SPEC §9.8 keeps in the one report. The error now carries the
warnings (`output::Warned`), with its text unchanged.
`output::or_unanswerable` takes them off it into the same envelope in JSON
mode, and in human mode `main` prints what is still on it as `warning:`
lines before the error.

- **Not a second return channel.** Returning warnings beside a `Result` would
  ask every caller between the step and the envelope to thread them through.
  An error that holds them reaches the envelope through every `?` on the way.
- **Its text is the wrapped error's.** `Display` shows the wrapped error's top
  message and `source` continues its chain. So `{:#}` and every message a
  test matches are as before. A `downcast` to the wrapped type is not: it
  sees `Warned` and fails (#1726).
- **Where it applies.** The partition-default probe's unasked pairs beside a
  spelling refusal (`refuse_misspelt`). A refusal with no warnings is the
  plain error, so nothing else changes.

  Superseded by DEC-3441.1 (#3441): the probe is gone, so no spelling refusal
  has unasked pairs to carry, and the finding `plan.partition-default-unasked`
  no longer exists. The tests named below were removed with it.

Pinned on 16 and 18 by the CLI's
`an_unasked_partition_default_stays_in_the_envelope_beside_a_spelling_refusal`:
one `plan.failed` and one `plan.partition-default-unasked` in the JSON
envelope with no `warning:` on stderr, and the warning line beside the
refusal in human output. The carrier's text and its empty case are pinned by
`output`'s unit tests.

*Amended by [DEC-1726.1](#dec-1726-1): the warnings travel beside the error,
not on it. `Warned` is gone, and the refusal is the plain error again.*

<a id="dec-1734-1"></a>

**DEC-1734.1. Until the first tagged release, the envelope's wire version
stays 1; DEC-997.1's rule applies from that release on (#1734).** DEC-997.1
moves `output::SCHEMA_VERSION` whenever an emitted envelope could fail the
envelope schema published before it, and it has no pre-release clause. Its
practice already departs from it: DECISIONS 435's `denied` variant moved
nothing, which DEC-997.1 records, and #1725 adds `standard:` to the closed
`ResolverProfile` server variant under version 1. With no clause to cite,
each addition to a closed envelope object is flagged again in review, and
the answer has nothing to point to.

Before the first release, a move buys nothing and costs something:
- No consumer reads wire version 1 yet. The tool has no release tag, and
  the workspace is `0.0.0`.
- A move now would be undone at the first release, which starts the
  published numbering at 1. DECISIONS 145 does the same for the artifact
  format versions, for the same reason: a pre-release bump records a history
  nobody has.
- A move touches `pbps-ui`'s contract and its `app.js`,
  `scripts/findings-to-github.py`, and the snapshots.
- DEC-1038.1 validates the emitted envelopes only against the archived
  schema sets that share the current wire version. Right after a move, the
  new set is the only one, so the check holds nothing until more are
  archived.

So until the first tagged release:
- The wire version stays 1.
- A change that DEC-997.1 would count as moving it is recorded instead by
  the schema-set version, which moves for every content change
  (DECISIONS 465), and by its set's archive, as every set is archived.
- DEC-1038.1's check runs on, and would refuse that change: an archived set
  under wire version 1 refuses the envelope it emits. So the same change
  raises `FIRST_SET_UNDER_THE_WIRE_RULE`
  (`crates/pbps-cli/tests/support/envelope_archives.rs`) to its own set.
  DEC-1038.1 starts at set 16 for the same reason: the sets before it
  predate the rule, DECISIONS 435's `denied` among them. The archives stay
  as published, and the check holds from that set on. This loses the same
  history a move would. What it saves is the move's churn, a move the
  release would undo anyway.
- From the first tagged release on, DEC-997.1 applies as written. It moves
  the version exactly when an envelope the new build emits could fail the
  envelope schema published before it. The compatibility and upgrade
  contract that release publishes is #1159's to define.

The check is not changed by this entry. A change that needs the floor
raised raises it, and so says in its own diff that it breaks an archived
set (#1740 review).

Moving the version now, as DEC-997.1 reads, was the alternative. It pays
the costs above for a consumer that does not exist, and the release then
resets it anyway.

*Amended by [DEC-2412.3](process.md#dec-2412-3): a set has no number of its
own to raise the floor to. Such a change records itself by the set's
fingerprint, and raises `FIRST_SET_UNDER_THE_WIRE_RULE` to the highest existing
archive that still validates the new envelope, or adds one
`envelope.schema.json` under `published-schemas/wire/<n>/`.*

Superseded by DEC-3406.2 (#3406): before the first release such a change raises
no floor and adds no archive; no released set exists to refuse it. The wire
version still stays 1 until that release.

<a id="dec-1703-1"></a>

**DEC-1703.1. A connected plan carries its unasked warnings to any failure
after the probe (#1703).** DEC-1702.1 carried them on the spelling refusal
alone. Any later step of `plan --db` (the drift check, a policy refusal, the
plan write) still failed through `?` or `bail!`, and its findings were
dropped with the error. The `plan.failed` envelope then held the refusal
without the warning.

`cmd_plan_db` now runs the plan in `plan_db`, which hands back the warnings
gathered so far through a `carried` vector. Every error but a `Found` leaves
`cmd_plan_db` wrapped by `output::warned`, carrying them.

- **One wrapper, not one per step.** About thirty fallible steps follow the
  probe. Wrapping each would leave the next one added to drop the warning
  again. The wrapper around the whole command catches them all, the ones not
  yet written included.
- **JSON only.** Human mode printed the warning when it was found, so
  carrying it there would print it twice.
- **A `Found` is left alone.** A typed refusal already wrote its own envelope,
  with the plan's findings in it, and `main` tells it apart by its type
  (DECISIONS 485). Wrapped, it would read as an operational failure and get a
  second envelope.

Pinned on 16 and 18 by the CLI's
`an_unasked_partition_default_stays_in_the_envelope_when_a_later_step_fails`:
a drifted target with a pair left unasked fails with one `plan.failed` and
one `plan.partition-default-unasked` in the JSON envelope, and neither its
text on stderr. In human output the warning line appears once beside the
refusal.

*Amended by [DEC-1726.1](#dec-1726-1): `plan_db` is `cmd_plan_db` again,
taking `carried` from `main`, which writes the warnings beside the failure
through `output::or_unanswerable_beside`. Nothing wraps its error.*

<a id="dec-1726-1"></a>

**DEC-1726.1. Warnings gathered before a failure travel beside its error,
never on it (#1726).** DEC-1702.1's `output::Warned` held the warnings on the
error. Its `Display` and `source` read as the wrapped error, but a `downcast`
to the wrapped type saw `Warned` and failed. `main`'s test for a typed refusal
(DECISIONS 485), or any caller asking for a typed cause, could then miss it
whenever warnings were present.

`refuse_misspelt` now pushes its unasked pairs into a vector the caller passes
in and returns the plain refusal. A connected plan hands them up through
`cmd_plan_db`'s `carried`, and `main` writes them after the `plan.failed`
finding with `output::or_unanswerable_beside`. The other callers print them on
stderr before they return the refusal.

- **Not anyhow's `context`.** `e.context(warned)` keeps both downcasts, to the
  context and to the error below it. But `{:#}` then prints the top message
  twice: `refused: refused: typed cause`, measured on anyhow 1.0.104. Any
  wrapper either hides the type or repeats the text.
- **Threaded, as DEC-1702.1 declined.** That entry wanted to spare the
  callers between the step and the envelope. There are only two such layers
  here, `cmd_plan_db` and `main`. Two parameters cost less than an error
  whose type depends on whether a warning happened to be found.
- **Human mode is the caller's.** Each caller prints the warnings when it
  gathers them, before the error, so `main` prints nothing extra.

Pinned by `output`'s unit tests, which require the typed cause to downcast
and `{:#}` to be undoubled through `or_unanswerable_beside` in both modes.
The envelope behaviour stays pinned on 16 and 18 by DEC-1702.1's and
DEC-1703.1's tests.


<a id="dec-1402-2"></a>

**DEC-1402.2. Conflicting YAML sources remain diagnosable without entering checked loading.**
Before the exclusive model, the loader accepted multiple source keys and the
dialects diagnosed them. Moving that refusal wholesale to YAML loading would
hide independent dialect findings and change their codes, order and messages.
The baseline CLI reports no source location for these conflicts; inventing a
span on `type:` would not preserve a source-key span.

Checked loader APIs now reject conflicting sources. A separate diagnostic
inspection path retains their supplied values beside a recovery schema and
passes them to the dialect's diagnostic validation method. The recovery column
has no source; the complete supplied list supplies its source diagnostics.
That path is for validation only, never plan or apply input. Existing loader
errors still take precedence over dialect validation, while independent identity
errors are collected as before. The CLI fixture matrix pins all source pairs
and the triple, alone and beside unrelated type or loader errors, for both
engines. Engine-specific validity stays in the dialect; YAML and its spans stay
in the loader.

<a id="dec-1885-1"></a>

**DEC-1885.1. Every source-dependent diagnostic reads supplied sources through the same recovery view.**
The exclusive column is still the checked model. Diagnostic recovery retains
conflicting sources beside it (DEC-1402.2), but passing that information only
to per-column validation loses it in later checks. A NOT NULL column with both
a default and identity then falsely reports that an omitted row value has no
default. The same loss hides generated/identity row writes, temporal period
identity, partition-parent restrictions and implicit sequence-name collisions.

`ColumnSources` borrows the retained sources, falling back to the checked
column's single source when no conflict was recorded. It does not select a
winner, construct an invalid column, evaluate expressions or answer semantic
questions through optional/boolean source accessors. Consumers still match
`ValueSource` exhaustively. Common row validation, dialect table and partition
validation, and relation-name claims and retries use that view. The context
stays beside `Schema`; equality, serialized bytes and checked loading do not
change. Ordinary callers use the same checks with an empty recovery context.

`validate --since` also includes tables with retained source conflicts in its
changed subjects after successfully reading the checked baseline: that baseline
cannot contain a conflict, even if recovery's source-less column compares equal
to its formerly ordinary column. An unreadable baseline remains an error.
Unchanged ordinary declarations still receive gradual-adoption policy filtering.

Actual CLI tests pin both data modes, omission versus explicit NULL, source
pairs and triples, ordinary and single-source controls, key/body restrictions,
independent errors, period checks, partition diagnostic precedence, generated
names and reachable retries, and the policy filter. The existing 24 conflict
fixtures retain their messages and order. Removing only context forwarding
while retaining the exclusive model makes the regressions fail at runtime.

<a id="dec-1789-1"></a>

**DEC-1789.1. `pbps partitions extend` declares a series from where the last range ends to an
end the user states, as a function of the declarations alone; it reads no clock, writes no
identity and never connects (#1789).** A RANGE-partitioned table needs each partition to
exist before a row arrives for it, and keeping the series ahead is a chore done by hand until
the day it is not. The maintainer chose the shape on the issue (2026-10-12), after weighing a
command that reads the date against one that does not.

- **A generator, not a clock.** The end is an argument: `--until` is an exclusive bound
  spelled as a full key value (`2028-01-01`, `2028-01-01 00:00:00`,
  `2028-01-01 00:00:00+00`, `5000`), like `to:` and with no off-by-one a month spelled
  `2027-12` would carry. The same tree and the same words give the same file on every machine
  and in every CI run, and the diff in git is the decision. Whether the series is long enough
  is a question about a live database (the runway of rows), and so is `doctor`'s, not this
  command's.
- **Where it starts.** At the highest finite `to:` among the parent's declared ranges.
  `--from` names the start only for a parent that declares no range yet, and is refused
  beside one: two starts would be one guess. A range already reaching `MAXVALUE` leaves
  nothing to extend and is refused by name.
- **A step that does not tile is refused, with the nearest values that do.** A gap in a key
  space is rows with no partition. The start and `--until` must both lie on the grid the
  step makes: a month steps from the first of a month at midnight, a day or a week from
  midnight, a year from the first of a month (so a fiscal year from July is `1year` from
  `2026-07-01`). Dates are counted on the calendar from the start, not stepped one after
  another. A run that finds the frontier at or past `--until` writes nothing and says so,
  which makes a rerun a no-op, byte for byte, but only for a frontier on the grid: one off it
  is refused first, whatever `--until` is, and a fraction of a second is off every grid and
  orders by its magnitude, so a frontier a fraction short of `--until` is not "already
  there" (#1912). For an integer key, a nearest value the key type cannot hold (a 20-digit
  step past a `bigint`'s maximum) is left out of the refusal, which says no larger value fits
  the type, since a proposal the column could not store is no proposal (#1905). A temporal
  key is the same at the calendar's end: a nearest value in a year past 9999, which the
  bound parser and so `--until` itself refuse, is left out, and the refusal says no later
  value fits the calendar. That covers the off-grid frontier and the `--until` that does not
  tile alike, for `date`, `timestamp` and `timestamptz`; the value below always stays in
  years 1 to 9999, being the floor of a value that was read (#1996).
- **The spelling is what the engine prints, nothing else.** Measured on 16.15 and 18.6 under
  the pins (`TimeZone` UTC, ISO dates, DEC-1170.1): `date` is `2027-01-01`, `timestamp`
  `2027-01-01 00:00:00`, `timestamptz` `2027-01-01 00:00:00+00`, an integer its decimal text
  (quoted by the catalog for `bigint`, as `parse_bound` reads either). Each reads the same
  under the contrasting `DateStyle`, `TimeZone` and abbreviation sets DEC-1756.1 asks the
  engine about, so they pass its check with no rule of their own about them; `plan --db` of a generated series is the live proof,
  and a project pulled back from the target declares the same partitions byte for byte. A
  declared end or `--from` in any other spelling is refused, naming the spelling: guessing
  which of two readings was meant is what DEC-1756.1 refuses a plan for.
- **Names.** `<parent>_<YYYY>`, `<parent>_<YYYY>_<MM>` or `<parent>_<YYYY>_<MM>_<DD>` by the
  step's unit, and `<parent>_<lower bound>` for an integer key, in the parent's schema. A
  name over 63 bytes (the engine truncates it, and two such names can collide) or one a
  declared table already holds is refused. A negative integer lower bound has no name, since
  `ev_-5` is not an identifier, and is refused rather than given a convention of its own.
- **Limits, each a refusal.** One key column of `date`, `timestamp`, `timestamptz`,
  `smallint`, `integer` or `bigint` (a `text` key has no step; several columns have no
  single frontier). Years 1 to 9999, so the calendar helper need not know the five-digit and
  ` BC` forms the engine prints outside them. A `timestamptz` bound in a zone other than UTC
  (#1757 gives a project a zone). A parent declared `partitions: external`, whose partitions
  are another tool's (DEC-1533.1). At most 2000 partitions in one run, because `--every 1`
  on a `bigint` is otherwise a request for nine quintillion tables.
- **The calendar is a small proleptic Gregorian helper** in `pbps-pg`
  (`partition_series.rs`), pinned over a whole 400-year cycle, not a crate: no `deny.toml`
  or audit change, and the engine's calendar is the proleptic Gregorian one. The tiling,
  the arithmetic and the spelling are the engine's, so they sit behind
  `Dialect::range_series`, which refuses by default (SQL Server, which has no RANGE
  partitions, by name); the CLI holds none of it.
- **The write.** The parent's file is found as `fmt` finds it and must already be what
  `fmt` writes, with the ids file's absorbed annotations dropped as `fmt` drops them:
  anything else would put a reformatting of the whole file into the diff beside the new
  entries, so the remedy is `pbps fmt` first. The new entries are added and the file
  re-rendered by the same function `fmt` uses, read back and compared with what was
  generated, and the whole project is then run through the declaration checks `plan` and
  `validate` share before a byte is written. The `policies:` rules are not among them, so
  `validate` could still refuse a generated name a naming rule rejects; #1904 closed that,
  and what it refuses and what it lets through is DEC-1941.1. A tree that already fails those
  checks is refused first, so that what they say afterwards is about this change alone.
- **What it leaves alone.** The ids file: `plan` gives the partitions identities as it does
  for any table added by hand (SPEC 6.2), and a flag that supplied them would be identity
  intent no human gave (SPEC 14.3). Every file but the parent's. The database: nothing is
  created until `plan` and `apply`. Beside a standing DEFAULT partition a new range is
  planned as a plain table filled and attached (DEC-1547.1), and takes rows only as far as
  `pbps move-rows` allows (DEC-1788.1); the command says so and does not record the move.

Pinned by the unit tests in `partition_series.rs` (a year end, a leap February, daily,
weekly, monthly, yearly, `timestamp`, `timestamptz` and `bigint` series, and each refusal
above), by `tests/partitions_extend.rs` without a database (canonical output, a no-op rerun,
other files untouched, a file not canonical, a taken name, a tree already invalid, SQL
Server), and on 16 and 18 by `a_generated_series_is_planned_applied_and_verified_through_the_cli`.

<a id="dec-1799-1"></a>

**DEC-1799.1. Mermaid entity identity encodes both name segments without loss;
the alias carries their readable spelling.** Replacing punctuation and Unicode
with underscores merges distinct tables and their attributes even when their
aliases differ: measured with Mermaid 11.12.0, the four names in #1799 become
two entities. Headers and both FK endpoints therefore share a name-derived
token with a fixed `t_` prefix. ASCII letters and digits stay literal, `_`
becomes `__`, other Unicode scalar values become `_<lowercase hex>_`, and
`_s_` separates schema from table. After `_`, the next character is `_`, a hex
digit, or `s`, so each token has one decoding. Case is preserved: the real
parser keeps case-differing IDs distinct. Ordinals would renumber unrelated
tables on insertion; hashes would make identity only probabilistically distinct.

The qualified display alias uses decimal Mermaid entity codes for quotes,
percent signs, backslashes, controls, HTML and Markdown metacharacters, and
`#` itself (otherwise a literal `#34;` changes meaning). Encode `:` too:
Mermaid's global `style`/`classDef` preprocessing can remove an entity-code
terminator from an ordinary alias containing that word and a colon. Chromium
rendering with Mermaid 11.12.0 confirms the codes return to the original display
characters, including newlines and literal entity-code-shaped names. In that
same browser, raw `_name_` and `*name*` lost their delimiters to emphasis;
encoding `_` and `*` keeps those characters visible. No lossy replacement is
needed. Reserved-word-shaped prefixes already parsed in that version; they
were a hypothesis, not a reproduced defect. The fixed prefix remains part of
the stable token format.

Pinned by the `erd.rs` tests for separate headers/attributes/FK endpoints,
8,281 short segment pairs, fixed prefixes and case distinctions, and safe
aliases; the issue's disposable real-parser and Chromium fixtures verify the
emitted CLI output. No Mermaid dependency or script is added to the generated
documentation (decision 18).

<a id="dec-1800-1"></a>

**DEC-1800.1. Plan artifacts must not alias each other or project inputs.**
Both offline and connected planning compare output paths before any identity
write or connection. The protected set is the config, the configured identity
file (even before it exists), all declaration files, an explicit `--base`
snapshot, every environment's configured fingerprint key file, and every
configured resolver SQL baseline. Keys and baselines remain inputs even when
this invocation does not select their environment or resolver. Existing ordinary
artifact destinations retain their overwrite behavior; other output commands
are outside #1800.

The shared `paths::absolute` canonicalizes the deepest existing ancestor and
appends the missing suffix, preserving the filesystem meaning of a symlink
followed by `..`. Equal paths compare equal even before creation; existing
Unix hardlinks also compare by device and inode. Inspection errors are explicit
`plan.unwritable` failures, while alias refusals use `flags.conflicting` and
locate the protected path. A missing output parent still fails when writing;
this guard neither creates directories nor promises transactional publication.
Declaration enumeration errors remain the loader's responsibility before any
write or connection. Dispatch owns this guard so the connected operational-error
wrapper cannot emit a second JSON envelope for its refusal.

Known limits are case-only aliases between two nonexistent names on a
case-insensitive filesystem, Windows hardlinks, dangling symlinks to an absent
identity file, and check-then-write races. This bounded preflight is protection
against accidental output selection, not a filesystem locking protocol.

Pinned by `paths.rs` tests for missing and existing equivalent paths, distinct
files with identical bytes, physical symlink-parent resolution, Unix hardlinks
and inspection errors, and `tests/support/plan_outputs.rs` for both dialects:
all protected inputs retain their bytes, an absent identity file stays absent,
connected refusals precede target access, a JSON refusal is a single envelope,
and distinct overwritten artifacts still pass `explain`. The live PostgreSQL
`plan_outputs_preserve_the_fingerprint_key_its_apply_needs` test also seals and
applies a plan with the retained key. On the unguarded path, writing SQL over
that key made an otherwise valid plan fail; restoring only the key made the
same plan apply successfully (review on #1944).

<a id="dec-1802-1"></a>

**DEC-1802.1. Formatting stages all inputs and reports every completed rewrite.**
Reading and writing one declaration at a time let a malformed later file hide
an earlier rewrite. Reading once to gather names and again to render also let
the two passes judge different contents. `fmt` now stages each path, original
text and parsed declaration before the writer can run. All input errors are
reported together with already-gathered identity warnings; any such error
prevents every source write (SPEC §9.8). The project-wide rename-source names
come from that same staged input. Other callers of `fmt_declared`, including
`partitions extend`, keep their separate validation flow.

This is not a filesystem transaction or a concurrent-writer protocol. A write
can still fail after earlier writes succeeded. Only successful writes enter
the completed-change list, whose rewrite and annotation-removal notes survive
that failure in both JSON and human output, together with the failing path
and existing warnings. The failing write is not reported as a completed rewrite.

The offline CLI tests cover malformed and invalid-UTF-8 later inputs, multiple
bad inputs, identity-warning retention, both output formats, read-only check
mode, and successful formatting after repair for both dialects. The multi-file
JSON control preserves the complete changed-file set. A non-root filesystem
probe with a readable but read-only first or later file verifies actual write
failures and retained progress; it does not substitute a read failure for a
write failure or claim that Unix permission bits deny a root process.

<a id="dec-1942-1"></a>

**DEC-1942.1. `partitions extend` refuses while the `policies:` block is invalid; it
does not read the invalid block as "no findings".** The command refuses a series that
adds an error-severity policy finding the tree did not already carry (DEC-1941.1). The
evaluator skips a rule it cannot run, so a block with `naming.table: {severity: error}`
and no pattern leaves both finding sets empty, their delta empty, and the command wrote
while `validate` named the project `policy.invalid`: an empty answer taken from a
question never asked. Absent, empty and unreadable are three answers. The check is
`Policies::check`, the one `validate` uses, and it runs beside the declaration-problem
refusal, after the engine has said what it cannot extend and before the "nothing to add"
answer, which would otherwise be told to a project `validate` refuses. It names each
problem as `policy.invalid` and points at `pbps validate`. `pull` and `init` skipped an
invalid block (`refuse_policy_errors`) until #1983, which closed it (DEC-1983.1); this
command's promise is that the next `validate` has nothing new to say, which it cannot
make about rules it could not run. Pinned by the cases in
`tests/partitions_extend.rs` (an invalid block refused with every problem named and the
files unchanged; the same command written once the block is valid; a refusal even when
there is nothing to add; an engine refusal still said first).

<a id="dec-1943-1"></a>

**DEC-1943.1. A command that compares two policy evaluations asks both at one instant,
which is an argument of the shared function, not a clock it reads.** `partitions extend`
refuses an error-severity finding the extended tree has and the tree before did not
(DEC-1941.1). Each call of `declaration_policy_findings` read the clock for the policy
context, and a suppression's `until` is compared with that date, so two reads could
straddle the instant one expires: the finding was suppressed in the first set, live in the
second, and counted as added by a series that did not touch it. The window was a few
milliseconds, and in it the finding genuinely was unsuppressed, so nothing was recorded
wrongly and a rerun answered on the then-current rule; it is closed because a delta is
only meaningful between two sets that differ in nothing but the tree. The clock is now an
argument (`now`, Unix seconds) of `declaration_policy_findings` and of
`policy_context_at`, which `policy_context` calls with `unix_seconds()` for a command that
evaluates once (`validate`, `plan`, `pull`). `partitions extend` reads it once, in
`errors_the_series_adds`, and passes it to both trees. The generated file still depends on
no clock; only the decision to refuse can, as it could since #1904. Pinned by the unit
tests in `partitions.rs`: a suppression expiring between two instants leaves the delta
empty at every instant asked of both trees, the shared function's answer changes across the
expiry (the hazard is real and `now` is honoured), and a partition that does break the rule
is named at any instant.

<a id="dec-1941-1"></a>

**DEC-1941.1. `partitions extend` refuses only an error-severity policy finding the series
adds; a finding the tree already carried and a rule below `error` do not stop it (#1904).**
`validate` runs the project's `policies:` over the declarations, and `partitions extend`
originally ran only the declaration checks `plan` and `validate` share (DEC-1789.1). A
`naming.table` rule at `error` that the generated names break was therefore written, and
the next `validate` failed on a file the command had just produced. #1904 closed that
gap; review on #1939 asked that the rule be written down here, as an entry of its own,
rather than as an edit of DEC-1789.1, which keeps the wording of the issue it records.
#1941 wrote it, so it is numbered after #1941, not after the issue whose rule it records.

- **One question, asked of two trees.** After the extended project has passed the
  declaration checks and before a byte is written, the rules are asked of the schema as it
  was and of the schema with the generated partitions in it. Both answers come from
  `declaration_policy_findings`, the function `validate` calls for the same half of its
  work, with the types in the dialect's own spelling. A second copy would drift in what it
  spells, which is how a rule is bypassed by an alias (DECISIONS 187). The comparison is
  over the whole schema, not the new partitions alone, because the evaluator is asked of a
  schema, and a finding is identified by its rule and its message.
- **Only an error the tree did not already carry refuses.** The finding is named with its
  rule id, nothing is written, and the message points at the `policies:` block (a
  suppression with a reason, a different severity or pattern) or at declaring the
  partitions by hand. A finding the tree had before is not this change's: a rule whose
  pattern the existing partitions break must not make the series impossible to extend, nor
  be named as if the series had caused it. This is the reasoning the declaration checks
  already follow, where a tree that fails them is refused first so that what they say
  afterwards is about this change alone.
- **A rule below `error` is advice.** `validate` prints a `warning` or a `note` beside a
  valid project and exits clean, and the command that writes the file must not be stricter
  than the command that judges it. The delta is therefore taken over the error-severity
  findings alone.
- **What the two decisions that followed add.** The rules must be runnable before they are
  asked anything: an invalid `policies:` block is refused first, since a skipped rule would
  read as an empty delta (DEC-1942.1). The two trees are asked at one instant, since a
  suppression that expires between two clock reads would count as added (DEC-1943.1).
  Neither changes the rule above.

Pinned by `tests/partitions_extend.rs`: a generated name an error rule rejects is refused
with the finding named and every file byte-identical; the same project and rule with a
series whose names the rule accepts is written, and the `validate` after it is clean; a
finding the tree already had does not block the command, a finding the series does add
still does and `ev_rest` (the old finding) is not named beside it, and `validate` after
a written series names only the finding it had; and the same rule at `warning` writes, with
`validate` printing the finding as advice. The one-instant property is pinned by the unit
tests in `partitions.rs` (DEC-1943.1).

<a id="dec-1983-1"></a>

**DEC-1983.1. `pull` refuses an invalid `policies:` block before it connects, and the
adoption's rule check refuses it too instead of returning no findings.** The same
mechanism as DEC-1942.1, in the other command that writes declarations: with a
`naming.table: {severity: error}` that has no pattern, `refuse_policy_errors` returned an
empty list without evaluating anything, so an unforced or forced `pull` wrote tables no
rule had been asked about while `validate` named the project `policy.invalid`. The
refusal is one function, `refuse_invalid_policies`, that `partitions extend` and `pull`
both call, so the two commands name the problems in the same words and a second copy of
the message cannot drift. In `pull` it runs in `run`, before the target is resolved
(#2027), and so before anything else: before the environment's `url_env` variable is read,
before the identity file is read, before the overwrite guard, and so before a connection.
Before the target because the block is a fact about the project and the target one about
this machine, and a pull whose variable is unset and whose block is invalid has two
refusals and nothing written either way; naming the variable first meant the block was
named only once it was exported, so the block is said first and every way the target can
fail to resolve (an unset variable, an unknown environment, `--db` with `--env`, no
target) follows it. The call is not repeated in `cmd_pull`, whose only caller is `run`.
Before the guard because that guard answers an unforced pull over existing declarations
with "re-run with `--force`", and a `--force` pull is refused for the block just the same,
so the advice would send the user to a second refusal; before the connection because the
block is a fact about the project, and a pull that introspected a database first would
tell the user about a local file only after that round trip.
`--force` replaces declarations and does not excuse a configuration `validate` calls
invalid, so forced and unforced pulls are refused alike. `refuse_policy_errors` calls the
same function first, which is no second user-facing check (`pull` has already refused) but
what makes the adoption's check unable to answer "nothing wrong" to a question it did not
ask, for any caller added later. That function also stopped repeating the body of
`declaration_policy_findings` (the spelling of the types, the context, the evaluation) and
calls it: the two evaluations were identical, the clock is read once either way, and a
rule that sees one spelling in `validate` and another in an adoption is how a rule is
bypassed by an alias. What refuses a `pull` for a valid block is unchanged: only a finding
at `error`, with the rest printed. `init` is not affected: it writes the `pbps.yml` itself,
which has no `policies:` block, and a re-run over an existing `pbps.yml`, valid or not, is
refused as "already inside the pbps project" before any of this runs. `validate` itself
still reports the block's problems beside the findings of the rules that can run, since it
reports and refuses nothing it would write. Pinned by `flow_pg.rs`: offline, a refusal that
names `policy.invalid` with an unreachable database, over existing declarations forced and
unforced, which are left byte for byte; offline, the same refusal ahead of each way the
target fails to resolve, and its twin with a valid block, which reports each target failure
as before; live, the same refusal against a real database, the
repaired block asking its rule (the refusal then names the table and not the block), and a
rule `off` and a rule at `warning` writing and passing `validate`; and the unit test in
`adopt.rs` for the function's own refusal.

*Amended (#2042) by [DEC-2042.1](#dec-2042-1): the call is in `cmd_pull`, after the
table names are parsed and before the target is resolved, and no longer in `run`;
the identity file and the overwrite guard are read before the target too. The
reasons given above for the order of the block, the guard and the connection
stand.*

<a id="dec-2032-1"></a>

**DEC-2032.1. A refusal shows the file's text escaped; it does not refuse the
file for holding it.** `explain` and `apply` print, in a sentence of their own, a
value they read out of a saved plan: the qualification rule of the resolver
evidence (`EvidenceError::Rule`), the engine the evidence names
(`validate_plan_analysis`), the dialect (`explain`'s "cannot explain", `apply`'s
"was computed for"), and the text serde repeats when the plan does not decode
(an unknown variant, an unknown field, a name a type refused). A hand-made plan
could put a line break in any of them, which starts a line the tool never wrote,
or an escape sequence, which erases or rewrites the lines before it (#2032,
from the review of #2028). Each of these goes through
`pbps_model::escape::Escaped`: the control characters, the line
and paragraph separators, and the zero-width and bidirectional marks are shown
as `\n`, `\r`, `\t` or `\u{..}`, the backslash is doubled so that an escape
cannot be mistaken for text the file held, and every other character, every
non-ASCII letter included, is left as the file spells it.

The same list takes the other default-ignorable characters that draw nothing by
themselves: the soft hyphen (U+00AD, #2063), the grapheme joiner (U+034F), the
Hangul and Khmer fillers, the Mongolian vowel separator (U+180E), the reserved
U+FFF0..=U+FFF8, the shorthand and musical format controls, and the tag
characters (#2040). The interlinear annotation marks (U+FFF9..=U+FFFB) are not
default-ignorable and stay as written.
The variation selectors (U+FE00..=U+FE0F, the Mongolian U+180B..=U+180D and
U+180F, and U+E0100..=U+E01EF) are the exception and stay as the file spells
them: each follows a visible base character in valid text, as U+FE0F does in an
emoji presentation sequence and an ideographic selector does in a CJK name, so
escaping them would rewrite names that are valid. A selector with no base
character is therefore not shown; telling it apart would need context, and the
rule here looks at one character.

The soft hyphen is shown although a word processor puts it into pasted free text.
In an identifier it is almost never intended, and showing it is what lets a
reviewer tell `or\u{ad}ders` from `orders`; the escape that appears in a
description pasted with one is the cost, and it is accepted (#2063).

serde's sentence goes through the same `Escaped`, backslashes doubled like the
rest, although serde quotes some of the text it stops at behind Rust's `Debug`
escapes (`invalid type: string "a\nb"`) and some raw (an unknown variant or
field). The first version of this rule left the backslash alone in that one
sentence, so that serde's own escapes would not be doubled, and a variant that
held the two characters `\n` then read exactly like one that held a line break
(#2038). Doubling everywhere costs only readability, and only for a quoted
string that held a control character, a quote or a backslash, which shows as
`string "a\\nb"` for a line break; an ordinary refusal (`string "twelve"`, a
missing field, a plain unknown variant) is unchanged. Building the sentence from
`serde_json::Error`'s classification instead was not taken: it exposes the
category and the position and not the text, so the reviewer would lose the
value the refusal is about. `EscapedSentence` is removed.

The alternative was to refuse a control character when the plan is decoded, so
that no printer downstream could ever print one, and for the three
tool-vocabulary strings it would have been defensible. It was not taken because
it cannot be the rule for the rest. SPEC §4.3 keeps scalar text verbatim,
control characters included, and nothing in the loader or in `TableName` refuses
one in an identifier, so a plan that names such a table is a valid plan, and a
decode-time refusal would reject it for a name nothing is wrong with. Even for
the three strings it would still have needed the escape: the refusal has to say
what the file held, or the reviewer is told "invalid" about text they cannot see.
Escaping changes how a value is shown and nothing else; the file is read the same
way and the checksum does not move. `EvidenceError::Rule` formats its field
through `Escaped` in its own `Display`, so no caller of that error can print the
identifier raw.

The rule covers the rest of what `explain` and `apply` print out of a plan, in
two further places, and not by refusing the plan for the values it holds: the
names and free text of a plan are valid with control characters in them (SPEC
§4.3). This interim cover was introduced when a name's `Display` was also its
serialization (#2035). #2084 step 1a removes `Display` from `TableName` (also
`ObjectName`) and `ColumnRef`: each use chooses `.shown()` or `.raw()`, and
serialization and identity keys keep the original raw spelling. Shared JSON
sentences, dialect refusals and probe labels keep their name operands raw until
#2084 step 5 removes whole-message escaping; showing them at both places would
double an escape. The guard counts those interim exceptions. The name
compatibility fixtures captured on master 1c3db445 pin hostile-name artifact
bytes, checksums and SQL, and exact-string regressions pin one escaping pass.

- **The text report.** `explain`'s `render`, `report::changes` and
  `explain/resolver.rs` put every string out of the plan through `Escaped` at
  the point where the report is put into words: the time, the revision, the
  baseline, the reference-data tables, each change's table, the description of
  each change, the findings, the approval and check lines, and the resolver's
  entry, image, rule, key, limitations and surfaces. The data behind the report
  (`Explanation`, `ResolverDetail`) stays raw, because it is also the JSON, which
  escapes control characters itself and which a machine reads: `--format json` is
  byte for byte what it was, and escaping there would have changed it.
  `report::describe` stays raw for the same reason (the JSON lists its text under
  each risk), so `report::changes` and the approval list escape its result; its
  other callers print after `apply` has connected (#2069). The report's own line
  breaks are literals; none comes from a value.
- **Refusals that name an object.** The error types that carry a name format it
  through `Escaped` in their own `Display`, the way `EvidenceError::Rule` does,
  so that no caller of one can print the name raw and a `format!` that builds a
  message out of names needs no edit: `NameError`, `UidError`, `IdsError`,
  `PlanNamesError` and `DialectError`, whose `Invalid` message covers the
  emitter's and validator's refusals (about 250 of them) at once. The one
  message that has line breaks of its own, the statement to run by hand, is a
  variant of its own (`DialectError::ByHand`) so that escaping the message does
  not escape the tool's layout. Tool-authored text is not escaped, only the
  plan-carried values in it: a message that writes a backslash of its own, such
  as PostgreSQL's `\x` spelling of a `bytea`, escapes its values as it builds
  and is carried by `DialectError::InvalidVerbatim` (#2081), which `Invalid`
  would otherwise show as `\\x`. A sentence built outside an error type escapes
  the name where it prints it (the `PUBLIC` execution decisions, the staged-run
  refusal, the statements that cannot run in a transaction). The text a
  decoder repeats from the identity file, which is committed text of the same
  kind, and from a `--base` snapshot goes through the same `Escaped` as the
  plan's: the three artifacts decode through the one `artifact::decode`, which
  takes the decoder's error as a sentence, whatever type carried it (#2070,
  #2084).

What this still does not cover: the refusals `apply` makes after it has
connected, which set a plan's names beside what the database holds (the lock
holder and the ledger are the database's text, not the file's; #2069). That is
tracked in its own issue rather than widened here. The state `apply` and `status`
read back from the database is the database's text and not a file a person handed
the tool, so it does not go through `artifact::decode`. A neutralising pass over
`main`'s one `eprintln!` was not added: legitimate messages are multi-line, so it
cannot stop a forged line break, and the sites above do.

Pinned by
`explain_resolver.rs::a_refusal_shows_the_files_values_escaped_and_never_raw`
(a rule, the dialect of a resolved and of an ordinary plan, and an unknown
variant, each carrying a line break, a terminal sequence, a carriage return and
a right-to-left override, through `explain` in both formats and through `apply`:
stderr is one line with no raw control character but its final newline, and
the escaped value is in it), by `a_refusal_names_a_unicode_value_as_the_file_spells_it`
(a non-ASCII rule is shown unchanged), by
`a_decode_refusal_tells_a_line_break_from_the_two_characters_backslash_n` (an
unknown variant and a string where a number belongs, each holding a line break
in one file and the two characters `\n` in another, refused differently by
`explain` in both formats and by `apply`), by
`the_text_report_shows_the_plans_strings_escaped_and_json_is_unchanged` (a plan
whose table, columns, time, revision, baseline, finding, data table and, for a
resolved plan, resolver entry, image and limitation each carry the same text is
explained with no raw control character but the report's own line breaks, in as
many lines as the same plan with a plain value, every escaped value present, and
the JSON holding each value raw), by
`a_refusal_naming_an_object_shows_the_name_escaped_on_explain_and_apply` (the
identity mapping's duplicate name and orphan column, `PlanNames::of` and the
emitter, each through `explain` in both formats and through `apply`), by
`flow_neutral/identity.rs::an_identity_file_that_does_not_decode_is_refused_with_its_text_escaped`
(the identity file in the working tree and at the baseline revision), by
`flow_neutral/project.rs::a_base_snapshot_that_does_not_decode_is_refused_with_its_text_escaped`
(a `--base` snapshot with a control-laden unknown field, in the human refusal and
in the JSON finding; a plain field is shown as spelled, and a snapshot only
unknown to this version is refused by its version as before), by the unit
tests of each error type and by the unit tests in `escape.rs`. Negative cases: a
Unicode name with quotes and braces is shown as the file spells it, in the report
and in a refusal.

<a id="dec-2042-1"></a>

**DEC-2042.1. The refusals `pull` makes before it writes are made in one order, the
command line, then the project, then the target, then the database, and the order is
fixed at the head of `cmd_pull`.** Two independent refusals, with nothing written by
either, are always said in that order, so that the second is reported once the first is
fixed and no function decides it again by running first. It was decided three times, for
one pair each: the `policies:` block before the connection (#1983, DEC-1983.1), the block
before the target (#2027), and the table names before the block (#2042). From what a user
can see in their own command and files to what only the machine or a round trip can tell:

1. Before `cmd_pull`, shared with every command: clap's own parse of the flags and
   values, and discovery of the project (`pbps.yml` absent or unreadable). The project is
   found before any argument is looked at, as for `drop-table` or `move-rows`.
2. The command line: the table names of `--data` and `--partitions-external`, each parsed
   as `schema.table`, and a bad one in a list is found as well as a bad first. These are the
   only values `pull` parses; `--force` is a flag, and `--db` and `--env` are not parsed as
   values but resolved in step 4. A malformed name is a fact about the command line alone,
   which the user can read without opening a file, so it comes before the project's own
   facts. #2027 had moved the block ahead of the names by moving it ahead of the target,
   which the names then followed (#2042). They are parsed in `cmd_pull` and not by a clap
   value parser, which would say them before the project is even discovered and exit 2
   where `drop-table` and `move-rows` parse their table names after discovery and exit 1.
3. The project, in this order: the `policies:` block (DEC-1983.1), the identity file
   (DEC-1790.1), and the overwrite guard that answers an unforced pull over existing
   declarations with "re-run with `--force`". All three are read from the project and say
   the same on every machine. The block is first because a `--force` pull is refused for
   it just the same, so the guard's advice would send the user to a second refusal. The
   identity file and the guard were read after the target until #2042: they are the same
   kind of fact as the block, and left behind the target they would have been the next
   pair reported in the wrong order.
4. The target, a fact about this machine: `--db` with `--env`, neither of them, an
   environment the project does not declare, and an unset `url_env` variable. `--db` with
   `--env` and no target are shapes of the command line, but they are refusals of the
   target as a whole, #2027 placed them behind the block and pinned them there, and a pull
   that gave a target twice or none has not named a database for step 5 to be about, so
   they stay with the resolution they belong to. `cmd_pull` takes the unresolved
   `TargetArgs` and resolves them here, so no caller can resolve the target earlier.
5. The database: the connection, what is read from it, a `--data` table it does not have,
   the identities that cannot be minted, the staged declarations, and the findings of the
   project's rules at `error`.

The alternative was to leave the identity file and the guard behind the target, which is
what the issue's text alone asks for: the table names would then be the only change. It was not
taken because the same review would have found the next pair (an unset variable named
before "already has declarations"), and the order is only a rule if it covers every
refusal `pull` makes before it connects. Pinned by `flow_pg.rs`, offline: a malformed
`--data` or `--partitions-external` value said ahead of an invalid block and of each way
the target fails to resolve, forced and not, with the block still named for names that
parse, and its twin with a valid block (a reachable `--db` and the unresolvable targets);
and the overwrite guard and a damaged identity file said ahead of an unresolved target,
with `--force` passing the guard to reach it.

<a id="dec-2084-1"></a>

**DEC-2084.1. Until #2084 step 5, data stays raw and prose carries individually
shown names in every format.** Data fields that identify an object or carry a
value a program acts on keep `.raw()` spellings; their human writer escapes
them once. Prose fields, including finding messages, remedies, refusals and
detail sentences, use `.shown()` names beside already escaped error displays,
and are printed as written, never escaped whole. Their JSON bytes therefore
change only for names holding escaped characters; plan and explain data remain
byte-identical. Commands embedded in prose still take raw names through
`shell_arg`, with a placeholder when no safe argument can be offered. Escaping
a whole mixed sentence would double escape its errors, and a second human
override would give one diagnostic two competing representations.

<a id="dec-2123-1"></a>

**DEC-2123.1. SQL-builder exemptions stop at recognized error sinks, with
step-5 exceptions beside each raw reference.** The eight emit, preflight, rows
and catalog files build SQL with `format!`, but also build diagnostics. Their
message macros, error attributes, `invalid`/`Err` payloads and the prose fields
of `DbError`, `DialectError` and `RowsError` constructors are checked. A raw
operand that must remain raw behind whole-message escaping carries a comment
containing `#2084 step 5` on its line or the line above. Per-file counts would
make concurrent name-type migrations edit the same script entries for new raw
operands; local comments let each migration carry its own justification.
Comments are read as comments, so a string containing a marker cannot authorize
a diagnostic.
Other builder formatting remains accepted without bookkeeping. This bounded
check does not trace locals or unlisted helpers, and does not inspect
SQL-generated RAISE/THROW messages or shared probe/offline descriptions; those
remain outside #2123. Typed error data and `ByHand.statement` remain data.

<a id="dec-1874-1"></a>

**DEC-1874.1. `pbps docs` writes a column name as one Mermaid token, and
keeps the readable name in the attribute's comment (#1874).**
Identifier validation accepts column names that Mermaid's `erDiagram` lexer
cannot read as an attribute name. That lexer takes a name only as a run of
ASCII letters, digits and `_`, or of characters from U+00C0 to U+FFFF, and
not one that starts with a digit. Before that, it reads `PK`, `FK` and `UK`
as key markers, in any case, wherever a word boundary follows them.
Measured with Mermaid 11.12.0, each of these stops the whole diagram
parsing: a space, a leading digit, `pk`, `pk-x` and `x~y`. So does a `"` in a
relationship label. The diagram embedded in the Markdown output goes with
it.

The rules:
- **A name that is already such a token is kept as written,** so ordinary
  names read in the source as they always did. Escaping every name the way
  entity identifiers are (DEC-1799.1) would double each `_` in every
  attribute.
- **Any other name has each character outside that set written as
  `_<hex>_`.** A `_` goes in front where the result would start with a digit
  or a key marker. The readable name then goes first in the attribute's
  quoted comment, before the description, in the entity codes that table
  aliases use.
- **Two names may share a token.** Mermaid keys nothing on an attribute
  name, and the comment tells them apart.
- **A foreign key's label is quoted text, not a token.** It keeps its
  characters, apart from `"`, `#` and control characters, which become
  entity codes.

In the Markdown tables, column and computed-column labels go through
`code_cell` (#1873). That keeps a `|` or a backtick inside its cell.

Pinned by:
- `a_column_name_is_one_mermaid_token_and_keeps_its_readable_name`;
- `a_foreign_key_name_cannot_end_its_quoted_label` in
  `crates/pbps-docs/src/erd.rs`;
- `a_column_name_stays_inside_its_cell` in
  `crates/pbps-docs/src/markdown.rs`.

<a id="dec-2330-1"></a>

**DEC-2330.1. Explicit operator attribution must be nonblank before I/O;
absence keeps the local identity fallback.** CI supplies `PBPS_OPERATOR` from
the person running the approved deployment, overriding git's runner or bot
identity. A set but empty or whitespace-only value is a configuration mistake,
not an instruction to silently name that runner instead. The CLI refuses it
by variable name with usage exit 2 before discovery, file writes or connections,
including bootstrap's early catalog reads. A non-Unicode value is likewise
unreadable configuration, not absence. Meaningful explicit text passes through
`Reason`'s nonblank invariant and is preserved verbatim; every operator caller
propagates the same fallible resolution. Environment reads stay in the CLI.

When the variable is absent, git `user.name`, then `$USER`, then `unknown`
retain their previous behavior, so ordinary local commands need no new setup.
Persisted operator fields remain text to preserve historical audit records and
the existing per-engine storage bounds. Attribution changes no plan checksum,
identity intent or deployment approval. Subprocess tests isolate environment
changes and pin explicit intent attribution, fallback ordering and pre-I/O
refusals; the registered engine tests pin ledger attribution and preservation.


<a id="dec-2332-1"></a>

**DEC-2332.1. Intent remedies leave reasons empty; single commands accept stdin**

Every missing reason in a remedy is `""`, including batch, type-drop and
move-rows remedies. An unedited command fails the existing nonblank validation
before discovery and writes nothing. Double quotes work across the supported
shells; `cmd` treats single quotes as reason text. Shell-unsafe supplied reasons
also fall back to an empty argument, never an invented audit explanation.

Only `drop`, `drop-table`, `drop-role`, `move-rows` and `rebuild-table` read
`--reason -` from stdin. Read UTF-8 to EOF, remove exactly one final LF or CRLF,
then use the same nonblank validator while preserving everything else. Decode,
read and blank-input errors are usage errors before project discovery. In a
`pbps intent` batch, one drop reason may be `-` and is read the same way; stdin
is one stream, so a second `-` is a usage error raised before stdin is read.
Every other hyphen-leading batch value is refused. These conveniences change how a human supplies intent, never
allow a plan/apply flag to choose it or change the identity recording path.
Compose passes its explicitly supplied literal `-` reason through stdin so its
existing reason input remains unchanged.

On Windows only, a stdin reason containing `?` warns about PowerShell 5.1's
US-ASCII pipe encoding and suggests a reason argument or PowerShell 7. This is
a hint, not a refusal: a legitimate question mark and the original bytes of
valid UTF-8 input are preserved. SPEC §6.1 also documents explicit UTF-8 piping.

The external findings adapter's `--pr-comment` writes Markdown without network
access. Messages precede remedies, the complete batch comes last, and fences
outgrow backtick runs in the remedy. Both output modes use the envelope's same
0/1/2 result mapping and refuse unsupported schemas. This stays outside the
binary under SPEC §14.1.

Pinned by `stdin_reasons_and_unedited_remedies_preserve_human_intent`,
`stdin_refusal_precedes_discovery_and_plan_apply_cannot_record_intent`,
`stdin_preserves_the_reason_except_one_final_line_ending`, the batch/report
regressions, and `scripts/findings_to_github_test.py`.

<a id="dec-2351-1"></a>

**DEC-2351.1. Pull and state export rename old declarations aside and restore
on publication failure.** Repeated preflights cannot exclude a later I/O
failure. One CLI publisher keeps a private, same-filesystem
`.pbps-publication-backup` directory, with short unique `.bak` names so
backups cannot collide with declaration paths or expand a maximal filename.
It tracks original paths, completed moves and created entries in memory;
a failed publication removes its outputs and restores the old entries. Only a
complete restoration reports "the project is unchanged". An incomplete one
names every failed restoration and retains the remaining backups. A crashed
run's backup requires manual inspection before another publication. Successful
publication followed by failed backup deletion is success with a warning
naming the leftover. Replacements keep file permissions and, on Unix, the
existing destination's group before receiving content, or refuse with
restoration and a remedy.
A measured write cleared modes `02750` to `0750` and `04640` to `0640`, so
mode is reapplied after copying. Identity writes and the exit 2 result for
unresolved identity intent remain outside this helper (DEC-1790.1). The
per-output removal-membership scan is unnecessary and removed (#2352);
protected-input and containment checks remain.


<a id="dec-2571-1"></a>

**DEC-2571.1. Run the whole CLI on an explicitly sized worker stack.**
Windows' 1 MiB main stack can overflow during debug command-tree walks before
project discovery. A Linux debug `man` probe succeeds at 1 MiB but overflows
at 992 KiB and every smaller tested size; that narrow margin cannot qualify
the Windows codegen. Start `run()` on one named `pbps-cli` thread with an
8 MiB stack, matching the measured Linux main-stack budget and retaining
headroom across debug layouts and deeper commands. This covers parsing,
schemas, completions and man pages without a target-specific linker setting.

Join the worker before applying the existing 0 / finding / 1 exit mapping.
Return its errors unchanged, report a spawn failure as an ordinary error,
and resume its panic so it cannot become success. Keep the boxed drop
requirements: they still bound command-tree values and removing them would
be a separate, unqualified startup-cost change. An isolated 1 MiB caller and
negative small-stack child pin the worker's headroom without making a clap
overflow threshold part of the cross-platform test contract.

<a id="dec-2676-1"></a>

**DEC-2676.1. Markdown prose cells escape potential HTML openers and preserve
other less-than signs.** Replacing every `<` with `&lt;` changes visible code:
Markdown treats entities literally inside a code span. The existing `cell()`
helper therefore escapes `<` only before an ASCII letter, `/`, `!` or `?`,
which can start raw HTML. Comparisons such as `amount < 10`, `a < b`, `<10`
and `<=`, and a trailing `<`, keep their literal spelling everywhere.

This rule does not interpret backticks or add a Markdown parser. A backtick
inside a link destination is not a code delimiter: the paired-run approach
left actual closing HTML unescaped in ``[link](url`) </td></tr><tr><td>tail ` ``.
Escaping potential HTML openers in every context prevents that breakout.
Accepted residual: an authored prose code span containing tag-like `<x` is
still emitted as `&lt;x` and displays that entity spelling literally. This is
the price of keeping raw HTML unable to close a cell without parsing Markdown.

GFM splits table rows and cells before parsing inline code, so pipe escaping
and CR/LF folding still apply everywhere. Authored literal entities keep the
existing behavior: `&` is not escaped. No persisted format or dependency changes.
Renderer and offline CLI regressions cover comparisons and raw HTML openers
in descriptions, deprecation reasons and graveyard metadata, LF/CRLF, pipes
inside spans, backticks, backslashes and the link-destination breakout. The
ordinary output golden stays byte-identical.


<a id="dec-1739-1"></a>

**DEC-1739.1. Catalog warnings belong to the calling command's diagnostics,
including when a later read fails.** `pull` returns the catalog's warnings
and `cut` returns managed unexpressible permissions beside its scoped schema;
neither prints them. The CLI read helpers deliver these facts to a collector
chosen by the command before a policy refusal or row read can fail. Human
commands keep their `warning:` lines, while JSON commands retain warning
findings with the stable IDs `catalog.warning` and
`catalog.unexpressible-permission`. The owned test services use their existing
phase findings for the same diagnostics.

Waiting for a successful `Managed` result would lose warnings when a later
row read fails. Wrapping the error would hide typed causes (DEC-1726.1). The
collector therefore lives with the command: connected planning includes it
in `carried` for `output::or_unanswerable_beside`, and verification includes it
in its success or failure envelope. Catalog warnings never enter saved plans,
checksums or recorded state, and finding IDs are unrestricted strings in the
published schema, so no format version changes. Unmanaged policy, probe, hook
and cleanup warnings retain their separate behavior.


<a id="dec-3097-1"></a>

**DEC-3097.1. `plan --db` counts the connected checks that do not apply on one
line per engine; every other row keeps its own line.** A row whose status is
`not_applicable` says the check has nothing to do for this plan on this engine:
on SQLite eleven rows on a plan with no changes, each saying the engine has no
such step; on PostgreSQL two plan-dependent ones (no partition beside a
DEFAULT, no numbered column added to an existing table). Printing each one,
every run, buried the plan under facts nobody can act on. The human output now
says "N connected checks do not apply to this plan on SQLite (`--format json`
lists each)", one such line per engine, standing where that engine's first
such row stood in the contract order the rows are printed in
(`CONNECTED_CHECK_ORDER`), so a row changing status moves no other line. A row of any other status (`passed`, `listed`, `checked`,
`deferred`, `unavailable`, `not_attempted`) prints as before, so a check that
could not run is never folded with one that does not apply, and none reads as
passed.

The rule is the status, not the engine's name or the wording of a message:
the same code folds SQLite's rows and PostgreSQL's, and a feature that gains a
step on an engine leaves the count by changing its row's status. The pointer
is `--format json`, not `explain --plan`: the rows are a connected answer
beside the saved plan, not part of it, so a saved plan cannot list them. JSON
output, the saved plan and its checksum are unchanged.

<a id="dec-3342-1"></a>

**DEC-3342.1. A path given to `fmt` selects what is written, never what is
read.** `fmt <path>...` and `fmt --check <path>...` write or judge only the named
declaration files, and still read and parse the whole project and the identity
files. Loading only the named files is the obvious shortcut and gives a second
canonical form: whether a table, role, type or text search `renamed_from:` is
already absorbed can depend on another file declaring the old name again, and
how a `depends_on:` reference is spelled depends on the modules the project
declares. So a read or parse error anywhere still fails the command
(DEC-1802.1).

A path names a declaration when it is the same file on disk as one the listing
holds (device and inode on Unix, the resolved path elsewhere), not when it is
spelled like one: `..` cannot be dropped lexically across a link. A relative
path starts at the current directory, as other path arguments do; `--project`
only says where discovery starts. A path that names none is refused with one of
five ids (SPEC 9.8), all refusals together, with nothing written, because a
mistyped path must not read as "nothing to do". A directory is refused rather
than read as the files under it: that would need rules of its own for links and
for an empty directory, and accepting it later breaks nobody while withdrawing
it would.

With paths, the `fmt.not-canonical` remedy names the file. The unrestricted
`pbps fmt` would rewrite the whole project, which is what naming a file was for
avoiding; a path no shell carries safely leaves a placeholder instead.

What `fmt` counts as a load error is unchanged: it parses each file on its own
and does not run the cross-file merge checks, so a duplicate declaration or an
ambiguous `depends_on:` spelling does not fail it, with or without paths.

<a id="dec-3406-2"></a>

**DEC-3406.2. The numbered schema archives are deleted, and the envelope corpus
is the released sets alone (#3406).** `crates/pbps-cli/tests/fixtures/published-schemas/`
held 85 numbered sets, copies of the published documents as earlier development
builds wrote them until DEC-2412.3 ended the per-change archive. DEC-2412.3 kept
them as history. #3406 removes, before the first release, everything kept for an
artifact only an earlier development build could have written, and a published
schema set nobody consumed is one.

- **What went.** The numbered directories. The tests that read one by number
  (the version-9 `limit: 0` publication of DECISIONS 465, and four envelope
  tests that also read set 82, 86 or 89) keep their check of the current
  `schemas/envelope.schema.json` and lose the archive leg; the version-9 test
  is renamed for what it still checks, that the current schema refuses a zero
  limit and another wire version.
  `FIRST_SET_UNDER_THE_WIRE_RULE` and DEC-2412.3's `wire/<n>/` way went with
  the sets they selected.
- **The corpus.** `tests/support/envelope_archives.rs` reads every
  `released/<n>/envelope.schema.json` that pins the current wire version
  (DEC-997.1, DEC-1038.1), as before, and nothing else. Before the first
  release it is empty, and the check holds nothing: the wire version stays 1
  (DEC-1734.1), and a breaking envelope change before then changes the
  fingerprint and the checked-in copies and nothing more. An empty corpus is not
  a failure, because no release is the ordinary state; a recorded release whose
  archive is missing is refused by the release check
  (`the_released_record_matches_its_archive_and_this_build`), and a missing
  archive root or an unreadable released envelope still fails the corpus.
- **What stays.** The freeze procedure (docs/RELEASE-FORMATS.md), its
  `released/<n>/` path, `released_formats.json` and the rule tests that apply
  once a release exists. The directory keeps its README so that the root the
  corpus lists exists.

<a id="dec-3465-1"></a>

**DEC-3465.1. SQL Server refuses the commands for extensions, declared types and
text search objects from the profile, in SQLite's form (#3465).** On a SQL Server
project `drop-extension`, `--rename-type` and their kin went on to identity
resolution and ended as an intent that matches nothing, which tells the user to
look for a misspelling when the engine has no such object.

- **Where.** `mssql_unsupported_command` in `engine/profile.rs` answers the three
  `CommandFeature`s. The commands already ask the profile before identity is read,
  through the one mapping from an intent or flag to its feature
  (`refuse_unsupported_intents`, `refuse_pull_flags`); no call was added at a
  site. Its `match` lists every variant, so a new one does not compile for SQL
  Server until it is answered.
- **The sentences** are SQLite's with the engine named ("SQL Server has no
  extensions, so extension commands and flags do not apply"). The text search one
  says "configurations or dictionaries", not "text search": SQL Server has
  full-text search, a different feature no declaration of pbps names, and a
  sentence that denied it would be false.
- **What stays.** `Partitions` is refused later, by the engine, in its own words,
  and `TableRebuild` is another change's. A refusal exits 1, and the typo's 2 is
  left for the misspelling it describes.

<a id="dec-3362-1"></a>

**DEC-3362.1. `fmt` skips and lists a file edited after it read it, and writes
the rest (#3362).** `fmt` reads every declaration and writes later, so a save in
between was overwritten with text rendered from the older content and the file
reported as formatted.

- **Skip, not refuse.** The maintainer decided that one changed file does not
  void the run: `fmt`'s files do not depend on each other once rendered, unlike
  `rename`'s, which refuses as a whole (DEC-3325.3). The skipped file is an
  error finding, `fmt.changed-after-read`, with the file as its location and
  `pbps fmt` (or `pbps fmt <path>` when paths were named) as its remedy. The
  message says what happened and what to run, and not that the file is
  malformed: its new content was never judged.
- **The status** is the one `fmt --check` gives for a file left not canonical,
  exit `2` (`Found`), reached through the report's own errors; no new number.
  A write that fails stays what it was (exit `1`, the run stops there), and
  now also lists the files skipped before it.
- **The function** is the one read `rename` uses. `still_holds` (its text and
  behaviour unchanged, so `rename`'s) is now `reread` plus a comparison, and
  `reread` returns what the file holds when it is not what was read, so `fmt`
  makes one read and not two. A file that cannot be read again is skipped too:
  what it holds is not known.
- **A file that already holds the rendered text is not skipped.** It counts as
  rewritten and is not written again. `schema_files` lists a `.yml` symlink or
  hard link beside its target and `fmt` writes in place, so the run's own write
  to one path is what the other now holds; the same is true of a file an editor
  or another `fmt` formatted meanwhile. Deduplicating by file identity would
  have fixed the link and left that case, and would have changed which paths a
  run reports. Only a file holding neither the bytes read nor the rendered text
  is skipped.
- **Where.** Everything is rendered first, then each file is checked right
  before its own write, not all of them once before the first write as `rename`
  does: the window is one file's write, and `fmt`'s independence allows it. The
  window is narrowed, not closed (DEC-3325.3). `fmt --check` reads nothing
  again, and a file that needs no rewrite is not checked.
- **Output of a run with no change underneath** is unchanged, JSON included:
  `FmtData` gains no field, and a skipped file is in `findings` only (the
  `changed` count is the files written).
