# Plans and their pinning

The saved plan: what it carries, how it is pinned to the apply, staged plans,
checkpoints and `bootstrap`. Part of the [decision record](../DECISIONS.md),
which says how to add an entry here.

<a id="decision-6"></a>

6. **Review has two layers**: the MR reviews the desired-state change (offline
   plan is a preview only); the deployment gate reviews the per-environment
   `plan --db`, and the checksum pins that plan to the apply. plan.sql is never
   hand-edited.

<a id="decision-7"></a>

7. **`plan` writes only the ids file, never the user's YAML**; `fmt` strips
   redundant `renamed_from`; `plan --check` is strictly read-only.

<a id="decision-10"></a>

10. **`apply` is one transaction per plan, all or nothing**: non-transactional
    statements fail at plan time unless the plan is staged (see 26);
    pre-flight (rename impact, SCHEMABINDING) runs before the first statement.

<a id="decision-22"></a>

22. **Probes are built per plan, not per change.** They run before the first
    statement, so every name in them must be the one the catalog still has —
    `preflight::AsStored` translates through the plan's renames, and tables the
    plan creates are skipped. Check expressions are deliberately *not*
    rewritten; that probe fails to run and is reported as unchecked.

<a id="decision-23"></a>

23. **A saved plan carries `origin`, `mode` and the post-plan `ids`.**
    `Preview` is a value in the file, so `apply` refuses it structurally; the
    ids make apply self-contained on a host with no checkout, and recording the
    baseline's mapping instead would say a rename never happened.

<a id="decision-24"></a>

24. **`apply` takes the lock before the pre-flight, and releases it on every
    path.** A check that passed while another pipeline was mid-apply was
    answered about a moving database; a lock left behind blocks the pipeline
    that would fix it.

<a id="decision-27"></a>

27. **The dev database is always optional** (`plan --dev`). Without one the
    preview degrades to lightweight normalization and says so; with one, the
    rehearsal reports structural differences as a failure and spelling
    differences *with the engine's stored form*, which is the only place that
    form can come from. `--dev` and `--db` are refused together: a rehearsal is
    a preview's question.

<a id="decision-32"></a>

32. **A staged plan is one logical change, and its mode lives in the file.**
    `apply --staged` runs it outside a transaction with a `staged` ledger entry
    per completed statement; `--resume` re-checks the live state against the
    checkpoint before continuing. An unfinished checkpoint makes the
    environment mid-deployment: `plan --db` and a fresh `apply` refuse, and
    `status` reports `staged`.

<a id="decision-33"></a>

33. **A checkpoint's `ids` are the names at that checkpoint**, not the plan's.
    One `RenameTable` can take two statements, and between them the table is at
    `[new schema].[old name]` — a name in neither the baseline nor the plan.
    Each `Statement` therefore declares its own renames, the staged loop
    replays them, and the checkpoint records what the catalog actually has.
    Deriving that name anywhere else would be a second copy of the emitter's
    statement order.

<a id="decision-42"></a>

42. **`db::git_sha` takes the project root.** It used to run git in the
    process's working directory, so `--project` elsewhere stamped plans and
    ledger entries with a commit from an unrelated repository.

<a id="decision-52"></a>

52. **The saved plan carries the declarations' data scope (`data`), and the
    plan version is 3.** `apply` records the database read back and needs a
    scope to read rows; deriving it from the plan's row changes would miss an
    `ensure` table whose declared rows were all already present, and
    deriving it from `SetDataMode` would need the differ to emit one for a
    table it is comparing against observed rows under the same mode. So the
    scope travels with the plan, exactly as `ids` does. The version is bumped
    because an older `apply` would run the DML and record a state with no rows
    in it, leaving every later `verify` blind to the rows just written — the
    same shape the state version was bumped for when modules arrived.

<a id="decision-75"></a>

75. **A connected plan is pinned under the recorded scopes plus the tables it
    covers for the first time.** The baseline checksum was the drift check's
    view — rows under the *recorded* scopes — so a table gaining its first
    `data:` block had its rows measured by the differ and pinned by nothing:
    a row inserted there between plan and apply passed `apply`'s check and,
    under `exact`, outlived the approved deletes. The drift check keeps its
    view (it compares against the recorded snapshot and must); the baseline
    and `apply` read the union (`pinned_scopes`: the recorded scope where
    there is one, the plan's where there is none) under the same reference,
    so the two checksums are computed over the same rows.

<a id="decision-77"></a>

77. **A connected plan reads the declarations under the names the database
    has now.** The recorded state, the scoped live schema and the rows are
    all keyed by the *old* name of a table this plan renames; the declared
    scopes were keyed by the new one, so `read_scopes` never joined the two
    and the declared scope found no table to read — an `ensure` -> `exact`
    switch in the same revision as a rename planned none of its deletes and
    applied cleanly. The declarations are re-keyed through the ids
    (`tables_under`: final name -> uid -> live name) before the read, the
    plan base and the pinning, and `apply` re-keys the plan's scopes the
    same way (`scopes_under`), so the two checksums see the same tables.

<a id="decision-86"></a>

86. **`bootstrap`'s empty-target guard counts roles, and `pull --data` runs
    the model's data rules.** Two guards that stopped one object short: a
    declared role already standing in the target passed the "is it empty"
    question and failed at `CREATE ROLE`; a pulled block that set a non-key
    IDENTITY column passed the dialect's check and was refused by the
    model's on the next `validate`. Both ask the whole question now.

<a id="decision-98"></a>

98. **The pinned baseline is the union of the recorded scope and the plan's,
    table by table.** 77 pinned the plan's scope for a table the recorded
    state did not cover, and kept the recorded scope wholesale where it did
    — so a key added to an `ensure` block, or an `ensure` -> `exact`
    switch, was read at plan time and never checked again before apply: a
    change to the new key in between was overwritten by an approved update
    nobody measured, and a row inserted in between made the approved insert
    fail. `DataScope::union` (exact if either is, every key either spells)
    is what both the checksum and `apply`'s check now read.

<a id="decision-100"></a>

100. **An object a statement creates enters the live identities the moment
    the statement commits.** A staged checkpoint scopes the environment by
    the identities the catalog had before the plan, and a table, a column
    or a role the plan had just created was outside every checkpoint until
    the closing entry — a grant the new role gained, or a row the new table
    gained, while the deployment was paused went unseen by `--resume` and
    was recorded as clean. The emitter says what each statement creates
    (`Statement::creates`), as it says what each renames (93), and the
    executor adopts it under the plan's uid before the checkpoint is taken.

<a id="decision-109"></a>

109. **`bootstrap` refuses a declared object the identity file does not
    know.** The guard asked whether the ids file named *any* table; a
    role-only project that had never run `pbps plan`, or a role added after
    the last plan, was skipped by the differ, built nothing, and recorded
    the empty state as the whole one. Every declared table and role needs
    its uid, and the ones without are named.

<a id="decision-145"></a>

145. **The artifact format versions reset to 1 at the first release.** The
    plan file reached 4 and the state snapshot 4 — with 3 accepted as an
    upgrade path — before this tool was ever released: the workspace is
    `0.0.0` and there is no tag. Every one of those bumps was correct by the
    rule that owns them (a reader that silently ignores a field it does not
    know is a reader that acts on half a plan), and the numbers still record a
    history nobody has: the "older pbps" whose ledger entries the state reader
    tolerates never existed. Before the release the cost of a bump is zero — a
    plan file lives for one deployment window, and no environment holds a
    ledger this project did not write in a test — so they stay cheap and
    honest until then, and at the first tagged release both constants go back
    to 1 and the pre-release upgrade path goes with them. Recorded in
    `docs/STATUS.md` under open items, because a decision that has to be acted
    on months later is worthless anywhere a reader does not look.

    Superseded by DEC-3406.1 (#3406): the state reader's pre-release upgrade path goes now, not at the first tagged release; only the reset of the numbers to 1 still waits for it.

<a id="decision-155"></a>

155. **A baseline is read at the paths its own revision used.** `schema_dir`
    and `ids_file` are configuration, so a revision that moves the
    declarations records the move in its own `pbps.yml` — and both readers of
    a historical tree asked git for *today's* paths. The listing then comes
    back empty and the identity file missing, which is the shape this project
    keeps paying for: absent read as "nothing there". `plan` calls it an empty
    baseline and proposes creating the whole schema; `validate --since` calls
    every table and role changed, so a gradual-adoption policy fails
    declarations nobody has touched.
    `paths_at` reads `pbps.yml` at the revision and returns that revision's
    two paths. A revision with no `pbps.yml` falls back to today's, which is
    an answer and not a guess — the project did not exist then, so nothing it
    holds is at any path. One that *is* there and does not parse is an error;
    reading past it would silently be this bug again.
    Both readers, not one. `schema_at` held a second copy of the same path
    resolution, and fixing `load_from_git` alone left `--since` reading the
    wrong tree while `plan` read the right one.

<a id="decision-159"></a>

159. **A staged apply cannot roll back, so it stops instead — and `status`
    records rather than returns.** Two findings, one sentence apart in kind:
    a guard that was scoped away, and a check that ended the function.
    **`apply --staged`.** 147 and 150 both said staged runs were not covered
    "for the reason 147 gives" — no transaction, so nothing to roll back and a
    refusal at the end would only strand the environment. That reasoning was
    about *refusing*, and it answered a question nobody asked. Nothing in a
    staged run compared one read with the last, so an edit that landed between
    two statements went into that checkpoint, into every later read, and
    finally into the closing ordinary snapshot — which is the state `verify`
    measures against ever after. Measured through the CLI: a trigger writing
    into an undeclared-by-this-plan table during the one statement of a staged
    plan, and the run reports `Applied 1 change(s) ... recorded as entry #3`.
    Each checkpoint is now compared with the read before it, over everything
    the plan does not touch, and the run **records the checkpoint and then
    stops**. Recording first is the point: the statement has committed, and a
    refusal that skipped the checkpoint would lose the record of it, which is
    the one thing a resume needs to be true. The closing read is compared the
    same way before the ordinary entry is written, so the last window is
    covered too and the environment is left on its checkpoint —
    `refuse_mid_deployment` then makes every other command say so.
    The exempt set is what the *whole* plan touches, not the statement just
    run. It is the conservative direction, and this guard has been wrong four
    times in the other one (152 to 158): what it costs is a change to an
    object a later statement will touch, what it buys is that no correct
    staged apply is ever stopped by it.
    **`status`.** An unexpressible permission ended the function, so the row
    checksum, the limitations inventory and the unmanaged inventory below it
    never ran: one screen reported the permission and hid every other problem
    the environment had. Recorded and carried now, like the rest. The trunk
    had already made this correction twice on its own paths; this one came
    through the merge with the early return intact, which is its own lesson
    about resolving a conflict by keeping "our" side.

<a id="decision-180"></a>

180. **A historical tree is listed with `-z`, and the bug it hid was silence
    rather than an error.** `git ls-tree --name-only` applies `core.quotePath`,
    which is on by default: measured, `schema/dbo.té.yml` comes back as
    `"schema/dbo.t\303\251.yml"`, quotes included, and `git show` on that
    answers `fatal: path ... does not exist`.
    That error is not what happened. The quoted form does not end in `.yml`,
    so the extension filter skipped the file before anything tried to read it,
    and the revision read as **empty**: `plan` printed "Baseline: git HEAD (0
    objects)", warned that everything would be listed as newly created, and
    exited 0. A repository that is perfectly well formed produced a plan
    against nothing. This is the shape CLAUDE.md names — absent, empty and
    unreadable are three different things, only one is good news — and it is
    worth recording that the first test I wrote for it *passed*, because it
    asserted an exit code. The bug had no exit code.
    Both readers of a historical tree go through one `tree_paths` now, for the
    reason the two role-name filters did: written twice, they had the same bug
    twice. It splits on NUL and never trims, which is the same rule 177 and
    178 established for names — a path is what the tree spells it.

<a id="decision-238"></a>

238. **The state fingerprint sorts a table's columns; the plan's does not.**
    Two rules answered "has this environment moved" and gave different
    answers. `Schema`'s `==` ignores column order — `Table::columns` is an
    `IndexMap`, compared as a map — while `state_checksum` serialized that map
    in declaration order, so the order was in the hash. A DBA who drops a
    column and adds it back identically (fixing a collation, say) moves it to
    the end of `sys.columns`, and the two rules then disagreed about the same
    database: the differ reported no changes and put nothing in
    `unexpressible`, and the checksum said the state had moved. `verify`
    announced drift and listed nothing that drifted, `plan --db` refused, and
    the only way forward was a re-baseline — the escape the drift gate exists
    to make unnecessary.

    The fingerprint is the side that gives way, because it is the side whose
    sensitivity buys nothing. Live column order decides no statement pbps
    emits: `CREATE TABLE` lays out the columns of the *declarations*, and no
    change this tool plans reorders an existing table. So the order is
    recorded — it stays in `state_json`, which is a snapshot and a backup, and
    `state export` still hands back the layout the database had — and it is
    sorted away in the one place that asks whether anything changed. Making
    the differ agree with the checksum instead (an `unexpressible` entry
    naming the table) was the other shape on offer. It reports the same thing
    more honestly and still leaves the operator with no forward path: the
    checksum mismatch, not the change list, is what `plan --db` refuses on.

    The sort is in `state_checksum` alone. `plan_checksum` hashes the plan
    file whole, and a `CreateTable` carries the table it will emit, column
    order included: two plans that would run two different `CREATE TABLE`
    statements must remain two different artifacts, and that is pinned by a
    test of its own. Determinism is unaffected — the sorted order is a
    function of the key set, and two schemas that compare equal have the same
    key set, so equal schemas now hash equally by construction rather than by
    coincidence of insertion order.

    The saved plan's format version moves with the algorithm, to 6. A plan is
    the one artifact carrying a fingerprint written by one build and
    recomputed by another — `apply` compares `baseline.checksum` against what
    it computes from the live database — so without the bump a plan from the
    previous build would be refused as *drift*, against a database nobody had
    touched, and a plan from this one refused the same way by an older build.
    Both refusals name the wrong problem and send an operator to reconcile
    nothing. Refused as a format instead, before anything is connected to,
    with the remedy a stale artifact always had: run `plan --db` again and
    take the new plan through the gate. Nothing else stores a state
    fingerprint — the ledger keeps whole snapshots, and every comparison
    recomputes both sides with the same binary — so the plan file is the whole
    of the compatibility question. A test pins the fingerprint of a fixture
    beside the version number, so changing one without the other fails there.

<a id="decision-432"></a>

432. **Connected role and rebuild checks report their actual checked scope.**
    The engine facade returns a named capability result with completed cluster
    role rename evidence and module rebuild checks. Connected planning includes
    these results in the same human/JSON check list as permission support and
    table/column drop impact. PostgreSQL refusals name the check; SQL Server
    names its different mechanism as inapplicable: database-role DDL and
    CREATE OR ALTER do not need PostgreSQL's external-role or rebuild evidence.

    Incoming/renamed cluster-role presence is reconciled in the facade from
    the same queried schema used for the baseline checksum. It is not asked
    again against a potentially different catalog, and the reported count is
    only that checked scope. The prior behavior for an unchanged recorded role
    remains the separate baseline-absence question in #312. The role rename
    map and its successful report travel together; a failed check produces no
    success report. CLI regressions pin named JSON refusals and successful
    answers for all three existing checks, alongside their apply paths (#305).

<a id="decision-436"></a>

436. **A staged checkpoint compares the rename that its statement performed.**
    A PostgreSQL cross-schema rename emits a schema transfer and then a name
    change. The checkpoint between them correctly retained the intermediate
    identity, but its movement check still used the original-to-final logical
    rename. On resume, the final rename therefore reported the intermediate
    table as unexpectedly gone and refused an otherwise valid deployment.

    The checkpoint comparison now substitutes the emitted statement's exact
    `renames` endpoints for that one logical table rename. It still compares
    the table's untouched shape, rows, grants and incoming references; it does
    not exempt intermediate names from checking. The closing read keeps the
    full plan. Live CLI tests force a second-statement failure, read the first
    checkpoint back on another connection, reject changes made while paused,
    and resume to the declared destination. A companion test adds an unplanned
    column during the first transfer and requires refusal at that checkpoint,
    rather than letting the name change hide it (#299).

<a id="decision-486"></a>

486. **Constraint-drop approval distinguishes uniqueness from FK/CHECK
     relaxation (issue #241).** Removing a UNIQUE constraint carries the
     `destructive` risk because it removes a uniqueness guarantee, even if
     every existing row stays unchanged. Dropped indexes and removed primary
     keys already face that gate; declaring uniqueness as a constraint must
     not make its removal bypass approval (issue #110, PR #237).

     DROP FOREIGN KEY and DROP CHECK retain their existing empty intrinsic
     risk set. They relax validation of future writes without themselves
     rewriting stored values. The extra approval for lost uniqueness is an
     explicit product boundary, not a general classification of every lost
     integrity guarantee. FK/CHECK removal can admit later inconsistent data
     or encounter operational failures; ungated does not promise otherwise.
     The declaration diff and checksum-pinned plan still expose those drops
     for review, and any other changes retain their own risks (SPEC 7.2–7.3).

     Keep this distinction in the model's intrinsic classification for both
     dialects. Changing which constraint relaxations require approval needs
     an explicit policy change rather than grouping all constraint drops by
     their similar SQL spelling. The existing focused tests
     `dropping_a_unique_constraint_is_destructive` and
     `dropping_foreign_keys_and_checks_remains_ungated` pin both sides;
     `destructive_rationale_covers_data_and_uniqueness_loss` pins the gate's
     explanation. This entry records the existing behavior; it changes no
     risk class or execution rule.

<a id="dec-316-1"></a>

**DEC-316.1. A PostgreSQL plan that creates a name the database already uses
outside the recorded scope is refused before it is saved (#316, #320, #323).**
The recorded scope is the baseline's and has to stay that way (SPEC §8.2,
DECISIONS 417). So a table, view or routine this project never recorded is
outside it even when a declaration now names it, and the differ plans a
`CREATE` for the declaration. This engine has no `CREATE OR ALTER`, so the
statement is refused at apply, after everything ordered before it has run.
The transaction keeps that from recording anything, but a plan that
predictably fails is what SPEC §7.5 exists to prevent.

`plan --db` now compares every `CreateTable` and `CreateModule` with what the
same read found outside the scope, and refuses by name and kind:

- a readable table (#323);
- a readable view or routine (#320);
- a relation pbps cannot read, such as a partitioned table or a materialized
  view (#316).

Tables and views share one namespace per schema on this engine, so each is
checked against both. A routine or trigger collides only with itself. A
`CreateModule` after a `DropModule` of the same id is a rebuild and is left
alone. An unmanaged occupant is never dropped by a plan, so nothing else in
the plan can clear the name first.

Refused, not adopted, and the scope is not widened. Adopting an object is an
explicit act with a reason, and `baseline` already is that act. The refusal
names it as the remedy for a readable occupant; the other remedies are
removing the declaration or moving the object. A `CREATE OR REPLACE` would
have been the shortest path, and it is exactly the silent replacement of an
object nobody reviewed that ADR-0002 rules out.

A sequence, an index, a partitioned index or a standalone composite type
shares the same relation namespace and is in none of those inventories (#951).
So the names the plan creates as tables and views are also asked of
`pg_class` directly, in the read-only planning transaction, and an occupant is
refused with its kind and, for an index or an owned sequence, its table. This
is a query scoped to the plan's own new names, not a wider inventory. Here the
plan can clear a name first, and an occupant it clears is not one:

- an index it drops;
- the index behind a unique constraint or primary key it drops, which carries
  the constraint's name (`<table>_pkey` for an unnamed key);
- an index or owned sequence of a table it drops or moves to another schema,
  since `SET SCHEMA` takes them along;
- a sequence whose owning column it drops.

What a cross-schema rename carries counts the other way (#1084). `SET SCHEMA`
moves the table's indexes and owned sequences into the destination schema under
their own names, before any table or view is created. So the read also asks
what each transferred table owns. A created name in the destination that meets
one is refused, naming the object and the rename, unless the plan drops it
first. That is an index it drops, or a sequence whose column it drops. A view
the plan rebuilds in the destination counts as created here: its drop runs
before the rename, so the carried object takes the name its re-creation needs.

An index takes a relation name too (#1355), so all three comparisons (the
unrecorded tables, views and unreadable relations above, the `pg_class` read,
and what a rename carries) also cover the index names the plan creates, each
in its table's schema: an added index, the
index behind an added unique constraint or a named primary key, which carries
the constraint's name, and those a created table declares. An unnamed key is
left out: PostgreSQL moves its `<table>_pkey` aside when that is held
(DEC-465.1). Indexes are added after the tables, renames and drops, so every
name the plan frees counts as free for them, and every name a rename carries
counts as held.

A name taken after the plan was saved is left to the apply. The `CREATE` fails
inside the transaction and the ledger records nothing, which is the outcome a
recheck could only have reported earlier. SQL Server is answered by
DEC-1077.1.

<a id="dec-1077-1"></a>

**DEC-1077.1. A SQL Server plan that creates a name another object in its
schema holds is refused at plan time (#1077; follows DEC-316.1).** SQL Server
keeps tables, views, routines, triggers, sequences, synonyms and constraints
in one `sys.objects` namespace per schema. A `CREATE TABLE` at any of their
names fails with Msg 2714. A module's `CREATE OR ALTER` fails when the name
holds another kind of object, and silently replaces one of its own kind. The
catalog inventory reads tables and modules, not sequences, synonyms or
constraints, and nothing asked about the rest, so the plan was saved and the
statement failed at apply.

`plan --db` now reads `sys.objects`, in the read-only planning transaction,
matched under the database's collation, for:

- every name the plan creates: each `CreateTable`, each `CreateModule`, and a
  trigger in its table's schema;
- every name a rename may move a generated default to (#975);
- the constraints, defaults and triggers of every table the plan renames,
  transfers, drops, or changes the columns or constraints of.

It then walks the plan in its own order, which is the order it runs in
(`order_key`), moving that namespace as the emitter's statements do:

- a drop removes an object, and a dropped table takes its children along;
- a rename moves a table, and a transfer moves its children into the new
  schema;
- a table or column rename moves a generated default to its new generated
  name, but only when the default is still at the old name and nothing holds
  the new one at that point, which is the emitter's own guard;
- a dropped column takes its default, and a changed default is replaced;
- added constraints, defaults, tables and modules take their names.

Each `CREATE` is judged when the walk reaches it. An occupant is refused with
its `type_desc` and, for a constraint or trigger, its table, and with whether
the database holds it or the plan puts it there first.

So whether a name is free follows from the order the changes run in, not from
a list of exemptions. Six review rounds on #1147 each found one more ordering
the list missed:

- a column's default leaving with the column;
- a replaced key leaving only after the tables are created;
- a drop freeing a default's target;
- a rename chain across skipped revisions;
- a transfer vacating a target;
- one table rename vacating another's.

The walk also refuses the names the plan moves into (#1153), which the
snapshot could not see. The read is what bounds it. An object the plan moves
that the read did not return is unknown to it, and a name only a rebuild uses
is not asked at all.

Both engines' reads are routed by `engine`, not a driver branch in `deploy`:
`refuse_created_name_occupants` for PostgreSQL, and `order_created_object_names`
for SQL Server, whose walk also orders the plan (DEC-1366.1).

Refusing the same-kind module rather than letting `CREATE OR ALTER` replace it
is DEC-316.1's reasoning. Replacing an object this project never recorded is
the silent replacement ADR-0002 rules out, and `baseline` is the explicit act
that adopts it.

<a id="dec-1192-1"></a>

**DEC-1192.1. A SQL Server plan refuses when it cannot prove the occupant read
saw everything (#1192; extends DEC-1077.1).** `sys.objects` is filtered by
metadata visibility: an object under an effective `DENY VIEW DEFINITION`
returns no row, and DEC-1077.1's read took that absence as a free name, so a
hidden sequence at a new table's name planned and then failed at apply.
For each name the plan claims that the read found no object at, `plan --db`
now asks for `VIEW DEFINITION` on its schema, which answers for a missing
grant and a schema `DENY` alike, and refuses while any effective object
`DENY` of `VIEW DEFINITION` or `CONTROL` reaches the login, the proof
`key_drop_blockers` uses (DECISIONS 460). A name the read found an object at
needs no proof: a schema holds one object per name, so one this login sees
leaves no room for a hidden one, and a plan that vacates and reclaims it is
not refused. The tables read only for what the walk moves or removes with
them claim nothing, and a drop-only plan proves nothing.

The object half is not scoped to the plan's schemas, and that is measured,
not chosen: the `DENY`'s own row stays visible, but `OBJECT_SCHEMA_NAME` of
the hidden object reads NULL, and `HAS_PERMS_BY_NAME` answers 0 for a hidden
name and an absent one alike. Nothing this login can read says which schema
the object is in or whether it holds a planned name. A plan refused by a
`DENY` elsewhere is the cost; reading a hidden name as free is the bug.

<a id="dec-1793-1"></a>

**DEC-1793.1. Both historical declaration readers use one raw Git object
stream per tree, with exact framing and checked child completion.** Listing
only names required a `git show` child for every declaration, even for a
no-op flat schema. The NUL-delimited, full-tree listing now carries validated
object IDs. A lockstep `cat-file --batch` request reads that exact blob,
consumes it and releases its bytes before requesting the next one. Empty
declaration listings start no batch process. The reader checks object ID,
type, length, trailing LF, final EOF and exit status; unreadable or truncated
evidence cannot become an empty schema. Non-blob declaration entries and
non-UTF-8 paths refuse rather than silently disappearing.

Historical configuration, identity admission and the ordinary Git environment
and configuration keep their existing boundaries. No filters or text
conversion run. Diagnostics go to an exclusively created temporary file:
an undrained stderr pipe could block the child while the caller waits for
stdout, and buffering all diagnostics would defeat the memory bound. Error
rendering reads at most 64 KiB. Early returns kill and reap the child and
remove its capture. Parsed schema state and the tree listing still scale
with the project; declaration payload buffering scales with one blob.

Pinned by fabricated framing/listing refusals, real subprocess completion
and cleanup cases, constant Git-process counts for both `plan` and
`validate --since`, historical path/configuration moves, and corrupted Git
objects. Release measurements at 1,000 and 4,000 files record no-op results,
wall time, RSS and Git invocation counts; elapsed time is evidence, not a
timing assertion in CI. Git read failures treated as absent remain #1814.

<a id="dec-1803-1"></a>

**DEC-1803.1. A first data takeover is a typed change even when its rows
already match (#1803; ADR-0004).** The connected plan base borrows the
new declaration's mode to compare the live rows. That prevents unnecessary
inserts, but also hides the first transition into row management from the
differ. A matching table then had an empty plan, and apply recorded nothing;
subsequent verification still ignored its rows.

Select declared scopes absent from the recorded scopes whose tables exist
in the live schema, then carry `SetDataMode { from: None, to: Some(mode) }`
through every connected diff derivation. It is the existing zero-SQL change,
with dialect risk classification and the final table name resolved by
identity. The ordinary saved-plan checksum, approval, union-scope baseline
check, transactional read-back and ledger write apply without an empty-plan
exception. Table presence, not a nonempty row set, makes empty exact tables
eligible too. Already recorded scopes, mode switches, removed blocks and
new tables are not first takeovers; ensure-key additions and removals remain
#1808. Both live engines pin matching exact/ensure and key-only rows, empty
exact tables, subsequent no-ops and drift, checksum/baseline refusals, and a
rename combined with takeover and its approval gate.
An intervening row edit is refused without adopting the scope; the ordinary
failed-attempt audit entry remains, as SPEC §7.5 requires.


<a id="dec-1808-1"></a>

**DEC-1808.1. Changes to recorded ensure keys are explicit zero-SQL plan
entries (#1808; ADR-0004).** The connected differ compares the union of
recorded and declared rows, so matching added keys are already present in
its baseline, while removed ensure keys need no DELETE. Neither is proof
that the recorded management scope is unchanged.

Compare the two ensure scopes by retained table uid and carry
`SetEnsureKeys { table, from, to }` through connected diff re-derivations,
using the final table name and sorted key sets. First takeovers, mode
switches, new tables and same-name replacements are different transitions.
The scope change emits no SQL and adds no data-update/delete risk; it uses
the ordinary checksum, approval, union baseline check, deployment lock and
post-apply ledger write. It sorts with `SetDataMode` after row writes. The
saved-plan format becomes 37 for the new variant and to refuse older plans
that can silently omit an ensure scope transition. Both live engines test
additions, removals, empty scopes, no-ops, row writes, renames and checksum
refusals; a stale baseline retains the failed-attempt audit per SPEC §7.5.


<a id="dec-1173-1"></a>

**DEC-1173.1. Standing-table row-security changes have explicit, gated access
risks and UID-verified origins (#1173).** `RowSecurityOrigin::Standing` extends
`CreatePolicy` and `SetRowSecurity`; `DropPolicy { table, name, policy }` retains
the complete dropped definition. There is no `AlterPolicy`: every definition
change is a drop and create. A latent policy on a disabled table is classified
as if enabled, so a later ENABLE cannot hide the earlier access decision.

ENABLE, FORCE, creating a restrictive policy and dropping a permissive policy
carry `revoke`. DISABLE, NO FORCE, creating a permissive policy and dropping a
restrictive policy carry the new gated `row-security` class, approved with
`--allow row-security`. Independent flag transitions combine their labels;
no-op flags add none. `grant-widen` retains its existing ungated permission
semantics. Every policy replacement carries both labels, regardless of which
field changes. The existing generated-risk calculation pairs drop and create
by owning table UID and policy name, including across renames; it does not
infer predicate implication. Intrinsic labels alone miss a mode flip whose
drop and create both point in the same direction.

Operations completing a newly created table remain risk-free. Shared admission
resolves the table holder at the operation and verifies the claimed origin
against the actual preceding creation of that UID, before applying the
created-table payload and completeness checks. A spelling reused by another
table cannot borrow a creation's exemption. Drops require standing owners.
Both saved-plan consumers rederive the contextual risks and reject edited
labels. A matching checksum authenticates bytes, not their origin claim.

PR A registers the new kind and its removal effects, but leaves differ
transitions, relative teardown ordering, staged/apply guards and actual
standing-table SQL to the later PRs of #1173. PostgreSQL emission temporarily
refuses all standing operations after the CLI approval gate; SQL Server
continues to refuse PostgreSQL RLS operations. Created-table delivery remains
available. The plan format becomes 47 for the new kind, origin and risk label, after
#2124 took 46. State 29 and schema set 53 are inherited from master without
an additional bump: this slice leaves declaration/state shapes unchanged,
and published envelope risk labels are unrestricted strings.

Pinned by the full flag-transition matrix, intrinsic and replacement risk
cases including both mode flips, UID/rename/name-reuse controls, both saved
admission paths, strict wire payloads, real policy-removal effects, and CLI
approval before the temporary delivery refusal. Mutation checks remove the
row-security gate and the origin comparison independently; their refusal tests
must fail before the guards are restored.


<a id="dec-1173-3"></a>

**DEC-1173.3. Row-security changes require transactional execution (#1173).**
A policy replacement drops the old policy before creating its replacement;
flags follow policies. A staged checkpoint between those statements could
commit an access state the approver never selected. The connected planner
refuses `--staged` before lowering any RLS change, and shared saved-plan
admission refuses it again, including created-table operations and RLS hidden
in a descriptive table payload. A matching checksum cannot waive this rule.

Standing PostgreSQL policy and flag operations use transactional SQL and the
existing effective-owner predicate, `pg_has_role(current_user, relowner,
'USAGE')`, before planning and before apply writes. Explicit policy removals
release catalog dependencies through the existing removal mechanism; unchanged
policies are never automatically rebuilt. The closing guard keeps untouched
policies exact and compares touched policy command, mode and recipients exactly,
with USING and WITH CHECK presence checked separately. Probes retain their
pre-plan RLS context and lazy unchecked wrapping (DEC-1172.3).

No version changes: this closes an undeliverable execution path without changing
plan 47, state 29 or schema set 53. Unit and PostgreSQL 16/18 tests pin staged
admission, ownership, releases, transitions, rollback, stale baselines and guards.

<a id="dec-2322-1"></a>

**DEC-2322.1. Cross-database dependencies are checksum-pinned assumptions beside
Schema, never managed changes.** A SQL Server `dependency:` file names exactly
three parts and a table or view with a nonempty column shape. It has no UID,
change kind or lowering route. Saved plans retain the declarations and their
`compared` or `declared, not compared` outcome; offline previews retain the
latter. Plan format 50 identifies this additional closed wire shape. Neither
apply nor its read-back queries dependencies: the engine binds managed SQL
inside the ordinary apply transaction, and a binding failure rolls it back.
The declaration and comparison are shown in plan and explain, human and JSON.

On SQL Server 17.0.4075.5, a non-sa login without database access receives
HAS_DBACCESS=0 and error 916; with access but without VIEW DEFINITION it sees
no object row and OBJECT_ID is NULL. With database VIEW DEFINITION, a missing
object has no row while an existing object is visible. A nonexistent database
has DB_ID/HAS_DBACCESS NULL and USE raises 911. An effective object DENY hides
an existing object despite database VIEW DEFINITION: its permission row stays
visible, while HAS_PERMS_BY_NAME returns 0 for both hidden and absent objects.
Comparison therefore requires positive visibility evidence, including the
DEC-1192.1 effective-denial check for an absence claim. A visible object with
object VIEW DEFINITION is readable independently. Failure of a query is never
an empty catalog or an accepted assumption. Denying VIEW ANY DATABASE makes
DB_ID NULL even for an existing database, while HAS_DBACCESS still reports 0;
an absent database reports NULL for both. When needed, a read-only USE probe
distinguishes engine errors 911 (missing) and 916 (inaccessible), without a
server visibility grant. Other errors retain their source and refuse.
A readable dependency must match kind, the exact column set, normalized native
types (including length, precision and scale), and nullability. The connection's
actual target database is refused by database ID. Resolver companion databases
and the existing undeclared-three-part refusal remain #2323's separate slice.


<a id="dec-2397-1"></a>

**DEC-2397.1. Check deployed ancestry before planning management removals.**

Connected `plan --db` / `plan --env` reads the target's latest snapshot before
local identity resolution. It inventories tables, columns and roles that would
disappear from management by comparing recorded identities, reviewed local
identities and declarations, preserving known renames and explicit rename
annotations. Computed columns have no uid and retain their existing name
identity. A dropped table appears once, without its implicit column removals;
all distinct removals are listed, sorted and never truncated. PostgreSQL role
removal is included: keeping the principal but revoking grants can undo the
application another branch deployed just as dropping an object can. Neither a
local tombstone nor a recorded drop reason bypasses the ancestry check.

The deployed commit must be equal to HEAD or its ancestor. Reuse the baseline
reader's Git command boundary; no Git library, shell or identity inference is
added. A missing/non-commit object refuses with fetch and merge/rebase remedies,
including the existing shallow-clone advice. An unreadable repository or failed
Git query refuses with a repair remedy. A known absence of a checkout or Git
executable, a selected NULL SHA, or no retained non-failed row instead keeps
existing behavior with a note in human and JSON output. Missing evidence is not
an assertion that the checkout is current. Plans without management removals
are not blocked by this check.

Use the newest non-failed row at or before the observed latest row. Normally
this is the snapshot already read; when the latest is failed, read only the
older row's projected id and Git SHA, without decoding historical snapshots.
Failed rows preserve the current state but may stamp an attempted checkout, so
using that SHA could bless the same stale checkout that just failed apply.
A selected NULL remains NULL: searching further for a non-NULL SHA would claim
evidence newer than it is. Pruned evidence is known absence; query failures are
errors. This is target-wide evidence, not per-object provenance, so it names
the latest recorded successful state rather than each object's introducing
commit. No state or plan wire shape changes.

<a id="dec-2397-2"></a>

**DEC-2397.2. Keep apply independent of checkout ancestry.**

The ancestry check belongs to plan construction. `apply --plan` must keep
working on a host with no checkout (decision 23). Its approved artifact already
pins the exact changes, identity mapping, risk approvals and target baseline
(§7.3; decisions 6 and 24). If the target moves after planning, the existing
checksum comparison under the deployment lock refuses before DDL; the failed
attempt remains an audit record, not new deployed provenance. Rechecking the
applying host's Git history would reject an approved plan for evidence unrelated
to its construction and would not strengthen that checksum boundary.

<a id="dec-2401-1"></a>

**DEC-2401.1. Target assertions share the assertion result contract, but each
engine establishes its own boundary (#2401 PR A).** Target-only entry points
verify database identity and effective write/DDL permissions on the fresh
assertion session before user SQL. PostgreSQL reuses the owned READ ONLY
transaction runner unchanged; SQL Server consumes a bounded native result stream
and relies on the separate credential, never a target mode change. Result shape
is not read-only enforcement (DEC-2401.2). Effective EXECUTE on a procedure-like object
(`P`, `PC`, `X`, `RF`) is write-capable even through ordinary ownership chaining;
refuse it by object name, including inherited schema/database grants. Any
user-defined CLR assembly refuses by name, regardless of permission_set or direct permissions:
ownership-chained wrappers can execute it; CAS is not a boundary under CLR
strict security. Without CLR, T-SQL functions retain allowed execution rights.
Refuse access to another user database or a linked-server mapping for this login/all logins, naming the database or
server. Require VIEW ANY DATABASE for complete database access reads and VIEW
ANY DEFINITION before a visible server's missing mapping is conclusive. Unknown
answers refuse; neither hidden metadata nor a zero-row query proves no writes.
Reuse this oracle in accessible system databases too, including permanent tempdb
objects and CREATE TABLE. Access alone is allowed; complete metadata and the
same effective permission checks are required. Session temporary objects and
nominal legacy DEFAULT/RULE object rights are excluded; real schema/parent DDL
rights remain checked; table types use the TYPE oracle. Restore the target
before assertion SQL. Include `sys.system_objects` procedure securables in the
same inventory; their object DENY is managed in master and applies across
databases, unlike a database-wide DENY in master alone (native 4629/229).
Intrinsic session-setting rights and control of the login's own principal do
not confer target data/DDL rights; native controls retain those ordinary logins.
The existing PostgreSQL API stays available to #1165. CLI selection and saved
plan/ledger observations follow in PR B; no assertion runs during apply.

<a id="dec-2401-2"></a>

**DEC-2401.2. SQL Server assertions use native result shape, not lexical
statement recognition (#2401).** Three review findings exposed false refusals:
R1's parenthesized query operands and Unicode identifiers, R3's unquoted keyword
identifiers (THROW), and R6's CTE with parenthesized query operands. Delete the
parallel SQL recognizer instead of extending it. Target and scratch accept a
native batch with exactly one tabular result set; zero or multiple sets are
InvalidResult, and errors after a result never pass. Keep the deadline and the
write boundary: effective privileges on a target, READ_ONLY on scratch.
Non-result statements are allowed: an author can already write a vacuous
zero-row assertion, so framing did not protect its meaning. GO/sqlcmd commands
remain engine/driver errors. This supersedes #2598's statement-count proposal.

<a id="dec-2401-3"></a>

**DEC-2401.3. Assertion admission includes host and delegation authority
(#2605, fixed in #2401 PR A).** PostgreSQL excludes the three host-file/program
roles from ADR-0019 §6 through the existing SET/INHERIT actor closure: READ ONLY
cannot contain their external effects or connections. SQL Server checks state W
permissions held by grant-capable user/login tokens in each audited context,
including columns, schemas, databases and the server. Native GRANT AS role still
succeeds when the login's data permission is denied; do not filter delegation
through a data-right verdict. A DENY replacing the sole W grant removes that
option; unreadable metadata still refuses. Keep ordinary non-delegable reads.

<a id="dec-2401-4"></a>

**DEC-2401.4. `plan --assert` records plan-time observations; it adds no
guarantee at apply (#2401 PR B).** The assertions run through PR A's
`run_target` entry points, one fresh connection each, in the order given and
before the resolver and rehearsal, so a violation or a refused login stops
before any costly work. The connection is read only from
`PBPS_ASSERTION_CONN`; absent, blank or non-UTF-8 refuses naming it, and the
engines refuse the planning login itself. Files are read once with the same
containment and SHA-256 as `pbps test` (`plan_test::files::read`), so the same
bytes have the same hash in a manifest and on the command line; every input
problem is reported together, before any connection. A pass is recorded as
`SavedPlan::target_assertions` (path, hash, `pass`), omitted when empty: like
`rehearsal` (DEC-2379.1) the plan version stands, plans without `--assert` keep
their bytes, an older reader refuses the field, and the wire fingerprint seals
it, order included. The outcome type has one variant because every other result
writes no plan; a record naming no file or hash is refused by
`validate_analysis`. `apply` copies the list into the ledger entry
(`StateSnapshot::target_assertions`, snapshot version 37, omitted when empty;
staged checkpoints are unchanged and the closing entry carries it) and runs
nothing: SPEC §7.5 stands. The published schema set moves to 90 for the plan
and `explain` JSON fields.

Outcomes map to findings. A violation, SQL error, invalid result, boundary
violation or admission refusal is an answer (`plan.assertion.rows`, `.sql`,
`.boundary`, `.refused`; exit 2). An unreadable answer, transport failure or
deadline is not (`plan.assertion.unanswerable`; exit 1). The deadline needed its
own type: `DbError::DeadlineExceeded` replaces the `Refused` sentence PR A's two
`run_target` paths used, so "took too long" is never read as "refused" and no
code matches message text. The default timeout is the manifest's
`assertion_ms` default. Assertions are an observation: a row added after `plan`
is not caught at apply, and the docs' guarantee table says so (SPEC §14.1).

<a id="dec-2511-1"></a>

**DEC-2511.1. An empty `.git` directory is not checkout metadata (#2511).**
When git answers "not a git repository", the ancestry check (DEC-2397.1) reads
that as no checkout only if no `.git` in the project or in any ancestor could
hold metadata; otherwise git failed to read a repository, and the answer stays
unreadable. An empty `.git` directory does not count, and the search goes on
above it. Git's own discovery skips one (measured, git 2.53.0), so it holds no
history that could have been read. It is also what a restricted shell leaves in
a shared parent: its sandbox creates `/tmp/.git` as a mountpoint while it
lives, and every gitless project under `/tmp` had its removals refused.

Everything else still refuses as unreadable evidence: a `.git` directory with
any entry, one that cannot be listed, a `.git` file, a `.git` link (even to an
empty directory, or to nothing), and a `.git` that cannot be stat'ed. There is
no retry, and `GIT_DIR` is read as before. A `.git` directory that is gone by
the time it is listed is absent, as one that was never there.

Giving the test runners a private `TMPDIR` was rejected. It covers only those
runners: a user's project is still refused when a placeholder stands in an
ancestor of it, for instance the working directory of a sandboxed session.
