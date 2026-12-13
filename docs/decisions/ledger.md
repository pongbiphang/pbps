# The ledger and the state snapshot

The tables pbps keeps in the target, the lock, and the versions of the recorded
state. Part of the [decision record](../DECISIONS.md), which says how to add an
entry here.

<a id="decision-4"></a>

4. **`StateSnapshot` carries `ids`**: state and identity travel together.

<a id="decision-11"></a>

11. **`__pbps_state` protects against mistakes, not tampering**: only the
    deployment account writes `__pbps_state` / `__pbps_lock`; the audit
    baseline is git + CI logs.

<a id="decision-19"></a>

19. **The ledger's T-SQL lives in `pbps-mssql::state`**, its types and prune
    policy in `pbps-db::ledger`. The columns beside `state_json` are projected
    from the snapshot at record time, never passed separately, so they cannot
    come to disagree with it. `applied_at` is the *server's* clock, formatted
    as ISO 8601 text by the query — tiberius is built without `chrono`.

<a id="decision-46"></a>

46. **The lock is asked before initialization, in all four commands.** `status`,
    `doctor` and `explain` each asked `is_initialized` first, because
    `lock_holder` used to select from a table a never-initialized database does
    not have. Item 45 removed that reason; the ordering then only hid the
    half-present ledger. `doctor` called it "uninitialized" and exited **0**
    with an apply blocked, and `explain` printed the approval command for a
    target that was changing under it. A guard whose reason has gone is not
    harmless — it is a filter nobody re-reads.

<a id="decision-84"></a>

84. **The state snapshot is version 4, because the schema gained roles.**
    Adding `roles` to `Schema` under version 3 let an older binary read a
    newer snapshot with serde dropping the field: its `verify` compared
    every table and no role, and said "no drift" about grants it never
    looked at. A reader refuses a version it does not know, so the bump is
    what turns a partial reading into a refusal. The ids file stays at
    version 1 (its `roles` section is a compatible evolution by design), and
    an older binary meets the role *files* first, which it refuses to load.

<a id="decision-138"></a>

138. **A version 3 state snapshot is still read, as an environment with no
    managed roles.** 84 bumped the snapshot to version 4 when `Schema` grew
    `roles`, so that an *older* client would refuse a state it could only
    read in part — and the check was equality, so this client refused the
    older version too. Every environment recorded before this release holds
    a version 3 entry as its latest, and the recovery the message named,
    `pbps baseline --reason ...`, reads that entry first and failed the same
    way: a deployed environment had no path to the new version at all. The
    fields 4 added default to empty on read, and an environment recorded
    before roles were managed is exactly one with no managed roles, so 3 is
    read as its own; the next record writes 4. Anything older than 3 is
    still refused, for the reasons 2 and 3 give, and anything newer for the
    reason the check exists.

    Superseded by DEC-3406.1 (#3406): no older state version is read; every number but the current one is refused with the remedy.

<a id="decision-203"></a>

203. **The state snapshot's oldest readable version becomes its current one.**
    A version 5 snapshot spells a trigger as `app.audit` with its table in a
    field beside it. This build reads that key as a view and has nowhere to
    put the table, so "no modules of that shape" would be a *missing* reading
    presented as a true one — the failure this tool exists to prevent. The
    meaning of the module map changed, not just its contents, so the snapshot
    is refused with the remedy (`pbps baseline`) rather than upgraded in
    place. Cheap because the format numbers are still pre-release and reset at
    the first tagged release (145). The saved plan goes 4 → 5 for the same
    change with the same reasoning, and refuses the same way.

<a id="decision-207"></a>

207. **The state keeps what was declared beside what it read back, and a
    version 6 state reads as having declared nothing.** `StateSnapshot`
    gains one field, `declared`, holding the three ADR-0009 counts: each
    managed module's definition as declared when last written, the three
    verbatim expressions — `Column::default`, `CheckConstraint::expression`,
    `Index::filter` — as declared, and the bindings of ADR-0013 §3. One
    struct rather than three loose fields, because the three move together:
    `bootstrap` records them from the declarations it created everything
    from; `apply` takes the previous state's record and advances it by the
    plan — from the plan alone, since `apply --plan` needs nothing else (SPEC
    §7.3): a change that writes an object carries the text it wrote, a drop
    forgets it, a rename re-keys it; a staged checkpoint carries the previous
    record, since nothing plans against a checkpoint; `baseline` and
    `snapshot` record none, because they applied nothing and either obvious
    filling is wrong (ADR-0009 §2.2). The version goes to 7, and 6 stays
    readable: a version 6 state recorded nothing as declared, so an empty
    record is what it truly says — the rule that keeps 4 readable (160) and
    not the one that refused 5 (203), where the same spelling had changed its
    meaning. The issue that scoped this said such a state would be refused;
    reading it is the better answer, and this entry is where the change of
    mind is written down.

    Superseded by DEC-3406.1 (#3406): a version 6 state is no longer read; only the current number is.

<a id="decision-218"></a>

218. **An entry this build cannot read is carried, not thrown.** `state list`
    reads rows written by every version that ever touched the environment,
    including ones older than `OLDEST_READABLE_VERSION`. Parsing each row into
    a `StateSnapshot` and returning `Err` on the first failure meant one
    unreadable row erased the whole timeline above it — the newest entries, the
    ones a person is looking at the list to find.

    So the reader projects the ledger's own columns (id, time, kind, operator,
    provenance) and treats the recorded state as optional: a row that will not
    parse, or whose version this build does not read, keeps every column the
    ledger stores and carries the reason in `unreadable`, with a
    `state.entry-unreadable` finding naming the row. `history` keeps the
    stricter contract — a caller asking for states wants states — and the two
    doc comments point at each other. (The one finding id named here became
    two in 222, once the two ways a row can be unreadable were told apart.)

    This is the repository's absent/empty/unreadable rule applied one level
    down: it holds for a row as much as for a ledger.

<a id="decision-219"></a>

219. **Presence is asked by attempting the statement, never by `OBJECT_ID`.**
    `is_initialized` asked the catalog whether `dbo.__pbps_state` exists. The
    lock reader had asked the same way and was fixed one shape earlier; the
    ledger reader was not swept with it.

    Measured against the pinned server, with a contained user holding no
    permission on an existing `__pbps_state`: `OBJECT_ID` answers NULL and
    `HAS_PERMS_BY_NAME` answers 0 — the same answers an absent table gives.
    Attempting `SELECT TOP (0) 1 AS present FROM dbo.__pbps_state` separates
    them: **208** when the table is absent, **229** when it exists and is
    hidden, **207** when it is there with a shape this build does not know, and
    every other failure stays a failure. `TOP (0)` still resolves the object and
    still checks the permission, so the probe costs no rows.

    Fixed in `is_initialized` itself rather than at the new call site: `latest`,
    `history`, `timeline`, `prune`, `doctor` and `explain` all asked through it,
    and each turned "not authorized to look" into "this database has no pbps
    ledger" — `doctor` reporting `uninitialized`, `explain` offering
    `bootstrap`, `state list` printing an empty history for an environment with
    years of it. All six inherit the fix with no signature change, and both
    outside callers already routed an error correctly.

<a id="decision-222"></a>

222. **"Older than this build reads" and "damaged" are two answers, not one.**
    `timeline_from_row` parses the recorded state and then version-checks it,
    and both failures were carried as a string. The warning built from that
    string said the entry "was recorded by a version this build cannot read" —
    so a row whose JSON is truncated told the operator to go and find a newer
    pbps, which is not a thing that exists for a damaged row.

    `TimelineEntry` now holds `Result<StateSnapshot, Unreadable>`, with
    `Unreadable::UnsupportedVersion` and `Unreadable::Malformed`. The envelope
    carries the same split as a tagged object — `{"kind": "malformed",
    "detail": ...}` — because a page that draws "upgrade pbps" must be able to
    decide *not* to draw it, and reading that out of a sentence is not something
    a schema can promise. Two finding ids for the same reason: an id is what a
    consumer keys on, and these two are different jobs.

    A `Result` rather than a snapshot beside an optional reason: exactly one of
    the two is true of every row, and the struct that could hold both needed a
    comment saying it never would.

    **One reader, not two.** The version-before-shape order `from_json` was
    given for #50 is exactly what this needs, so `StateSnapshot::read_json` *is*
    that reader with its failure typed, and `from_json` is `read_json` with the
    two flattened into the one sentence a reader of a single state wants. A
    second copy of the ordering in the ledger crate would have been a second
    place to get it wrong.

    That ordering is also what makes the distinction worth drawing. Without it,
    an old row fails on whichever field of its older shape serde reaches first
    and is `Malformed` — measured, on a base before it, and it had a fixture of
    this test passing while proving the wrong thing. With it there are three
    cases and the reader gets all three right: below the range is
    `UnsupportedVersion` and says which command fixes it; unparseable is
    `Malformed`; and a *readable* version carrying an unknown field is
    `Malformed` too, because within a version this build reads, a field it does
    not know is a hand-edited or corrupt row. The live test carries one of each.

<a id="decision-284"></a>

284. **The PostgreSQL ledger lives in `public`, and the qualified names move
    out of `pbps-db` into the dialects.** SPEC §8.1 puts the two tables in
    `dbo`, which is a SQL Server schema, and `pbps_db::ledger` held
    `dbo.__pbps_state` as a constant — in the crate documented as holding no
    engine SQL. It now holds `STATE_TABLE_NAME` and `LOCK_TABLE_NAME`, the two
    words that are the same on every engine because they are this tool's own,
    and each dialect holds the qualified spelling beside the statements that
    use it. Each is asserted to be its own `LEDGER_SCHEMA` plus that name, so a
    schema edited in one place and not the other cannot leave two constants
    that each look right.

    `public` rather than a `pbps` schema of its own, decided on what it costs
    the deployment role: creating a schema needs `CREATE` **on the database**,
    which covers creating *any* schema, while creating two tables in `public`
    needs `CREATE` on that one schema. The narrower grant is the one a tool
    that argues against `db_owner` should be asking for. `public` is also the
    schema every database is created with, which is what `dbo` is on the other
    engine.

    Measured on 18.6, and it is why `doctor` asks about it: since PostgreSQL 15
    `public` is `{pg_database_owner=UC/pg_database_owner,=U/pg_database_owner}`
    — every role has `USAGE` and none has `CREATE` — so a fresh deployment role
    cannot create the ledger until somebody grants it.

    This is what #185 was waiting for: the pull's exclusion filter hides
    `__pbps_state` in *every* schema because it has no schema to name. It has
    one now, and qualifying the filter stays that issue's work with that
    issue's tests.

<a id="decision-285"></a>

285. **The lock is a table on this engine too, not an advisory lock.**
    `pg_advisory_lock` is the obvious PostgreSQL answer and it answers a
    different question: it is held by a *session*, and measured, `pg_locks`
    shows nothing of a `pg_try_advisory_lock(42)` once the connection that took
    it has gone. SPEC §8.1's lock is the one thing here that must **survive**
    the pipeline that took it — a pipeline killed mid-apply is exactly when the
    next one must not start — which is also why `pbps unlock` exists as a
    command rather than as a timeout. A row in a table is what a dead process
    leaves behind.

<a id="decision-286"></a>

286. **The lock is taken with `INSERT ... ON CONFLICT (id) DO NOTHING`, and
    zero rows affected is the refusal.** The SQL Server ledger inserts and, when
    the insert *fails*, reads the holder to name it. That shape cannot be
    ported: measured on 18.6, a failed statement aborts the whole transaction,
    so the `SELECT` that would name the holder comes back
    `25P02: current transaction is aborted, commands ignored until end of
    transaction block`. A lock taken inside a caller's transaction would report
    nothing and destroy the transaction on the way.

    `ON CONFLICT` is still a gate rather than a check-then-act: a second
    inserter blocks on the primary key's index until the first commits and then
    does nothing, so exactly one caller ever sees a row count of 1. If the first
    rolled back, the second gets the lock. The live suite pins both halves,
    including that the contending caller's transaction is still usable
    afterwards.

    The one case the read cannot answer is a holder that released between the
    insert and the read. That is reported as contention without a name rather
    than as a lock this call did not win, because claiming it would be a claim
    that is false.

<a id="decision-287"></a>

287. **The ledger's times are defaulted from `clock_timestamp()` and read
    through `to_char`, never cast.** Two measurements, one per half.

    `now()` is the transaction's start time and does not move inside it —
    measured, two reads 300ms apart in one transaction return the same value —
    so a staged checkpoint and the entry that closes it would carry the same
    instant and read as simultaneous. `clock_timestamp()` is the statement's,
    which is what `SYSUTCDATETIME()` gives the other ledger.

    And the text is rendered rather than cast, because a cast is the reading
    session's business: measured, under `DateStyle = 'German, DMY'` the same
    value casts to `31.08.2026 09:14:22.517` — not sortable as text, not
    parseable as ISO 8601, and produced by an operator's own setting rather
    than by anything this tool did. `to_char(applied_at, 'YYYY-MM-DD"T"HH24:MI:SS.MS')`
    holds no locale-sensitive field (`TM` is what would make one), so it renders
    the same under every `DateStyle` and every `lc_time`. The column is
    `timestamp(3)` holding a UTC wall clock rather than a `timestamptz`, for the
    same reason one step further out: a `timestamptz` is rendered in whatever
    `TimeZone` the reading session has.

<a id="decision-288"></a>

288. **`is_initialized` attempts a statement here too, and this engine answers
    the three cases apart in the SQLSTATE.** DECISIONS 219 had to find that out
    by measurement on SQL Server, whose catalog *hides* an object a login has no
    permission on: `OBJECT_ID` and `HAS_PERMS_BY_NAME` both answer as if the
    table were absent, so "not authorized to look" arrived at every caller as
    "there is no ledger". Measured on 18.6, PostgreSQL separates them itself:
    `42P01` for a relation that is not there, `42501` for one that is and may
    not be read — and `42501` again where the *schema* is closed, which is the
    same answer for the same reason.

    The lookup is still not used, and that is measured too: `to_regclass` does
    not return NULL for an object in a schema this role cannot enter, it raises
    `42501`. So the guard would have to handle an error anyway, and where it
    does not raise it is silent about the difference. An absent *schema* answers
    `42P01` like an absent table, which is the right answer to "is there a
    ledger": there is not, and `bootstrap` makes both absences visible.

<a id="decision-291"></a>

291. **A reason is cut by characters here and by UTF-16 units there.** The
    column is `varchar(1000)` and this engine counts characters: measured,
    `varchar(4)` accepts four emoji and reports `length = 4,
    octet_length = 16`, where `NVARCHAR(4)` refuses them. A shared helper would
    have to be wrong on one of the two engines, so each dialect has its own with
    its own unit and its own test.

    The engine has two answers about overflow and only one of them is loud:
    measured, `'😀😀😀😀😀'::varchar(4)` truncates silently and returns four,
    while inserting the same value into a `varchar(4)` column is
    `22001: value too long`. The user-supplied `--reason` therefore reaches the
    column as it was written and fails loudly; only the best-effort audit paths
    truncate, where a failed attempt that cannot be recorded is the opposite of
    what the row exists for.

<a id="decision-292"></a>

292. **`ensure_tables` treats a concurrent creator's failure as success.**
    `CREATE TABLE IF NOT EXISTS` is not atomic against another session doing the
    same thing: the check and the create are two steps, and the loser gets
    `23505` on `pg_type_typname_nsp_index` — the row for the table's implicit
    composite type is where the collision lands — or `42P07`. Both mean the table is
    there now, which is what the caller asked for; anything else is still a
    failure. Every command that writes a ledger row calls this, so two
    pipelines starting together really do race on it.

<a id="decision-293"></a>

293. **The ledger's DDL is not sent when there is nothing to create**, and that
    is a permission decision rather than an optimization. Measured on 18.6: a
    role holding `SELECT`, `INSERT` and `DELETE` on both ledger tables and no
    `CREATE` on their schema gets `42501: permission denied for schema public`
    from `CREATE TABLE IF NOT EXISTS public.__pbps_state` — **even though the
    table is already there.** The engine checks the schema privilege before it
    notices the relation exists.

    That is exactly the least-privilege configuration SPEC §8.1 asks for and
    `pbps_pg::doctor` reports as ready, once 289's create-time requirement has
    been spent. Every `record` and every `lock` calls `ensure_tables`, so the
    whole deployment failed on a grant `doctor` had correctly said was no longer
    needed.

    So `ensure_tables` asks the catalog first, and this is **not** the question
    219/288 refuses to ask there. That one is "does *this caller* have a ledger
    to read", which only a statement can answer without turning "not authorized
    to look" into "nothing there". This one is "would `CREATE TABLE IF NOT
    EXISTS` do anything", which is about the database and not about the caller —
    so it is asked as a join on `pg_class` and `pg_namespace`, which are
    world-readable, and asked in the statement's own terms: *any* relation of
    that name, whatever its kind, because that is what `IF NOT EXISTS` looks
    for. A narrower predicate would send DDL the engine is about to skip, which
    is the failure this removes.

    The race is unchanged and still tolerated (292): between the probe and the
    `CREATE`, another session may create the table, and `23505`/`42P07` still
    mean it is there now.

<a id="decision-296"></a>

296. **Tolerating the creation race is not enough inside a transaction, so the
    `CREATE` runs under a savepoint.** 292 tolerates the loser's `23505`/`42P07`
    because the table is there now, which is what the caller asked for. Measured
    on 18.6, that is only true in autocommit: the error **aborts the loser's
    transaction**, so a bare `Ok(())` hands back a connection whose every next
    statement is `25P02: current transaction is aborted`.

    ```text
    A: BEGIN; CREATE TABLE IF NOT EXISTS public.__pbps_state (...);   -- holds the lock
    B: BEGIN; CREATE TABLE IF NOT EXISTS public.__pbps_state (...);   -- blocks
    A: COMMIT;
    B:   -> 23505 duplicate key ... pg_type_typname_nsp_index
       SELECT 1  -> 25P02: current transaction is aborted
       COMMIT    -> ROLLBACK
    ```

    That is not a hypothetical caller: `record` runs inside the apply's own
    transaction (147), so a deployment would have failed on a race this arm
    claims to have handled — and failed two statements later, with an error
    about a transaction rather than about the race.

    The savepoint is taken by **trying** it: `SAVEPOINT` outside a transaction
    block is `25P01` and harms nothing, so one round trip both establishes the
    savepoint and tells this call whether it is in a transaction at all. It is
    taken only on the path that sends DDL, which 293 has already made rare. The
    untolerated failures roll back to it too, so a caller can still run the
    diagnostics it wants to print — without that, even those come back `25P02`.

    This is the third instance of one shape in this dialect: an error path
    written for an engine where a failed statement costs a statement, on an
    engine where it costs the transaction. The other two are the lock (286) and
    the reason it does not read its holder after a failed insert.

<a id="decision-297"></a>

297. **Every answer this ledger gives by tolerating an error is taken under a
    savepoint, and the tolerated `42P07` is verified rather than believed.** 296
    fixed one arm; a sweep of the file — which is what PITFALLS' own entry says
    to do about this shape — found three more, and one of them was tolerating
    the wrong thing.

    **The savepoint, everywhere.** `is_initialized`'s answer *is* an error
    (`42P01`, there is no ledger), and so are `unlock`'s and `lock_holder`'s
    against a missing lock table. Measured, each aborts the transaction it
    happens in, so each returned `Ok(...)` on a connection whose next statement
    is `25P02` and whose `COMMIT` is a `ROLLBACK`. `latest`, `history`,
    `timeline` and `prune` all reach `is_initialized`, so one guard covers the
    readers. It is a struct (`Recoverable`) rather than four copies of the same
    three lines, because the next arm someone adds should have somewhere to
    reach for.

    **And the collision is checked, not inferred.** `42P07` names *a* relation
    the DDL would create, not the ledger. Measured, an unrelated
    `public.pk___pbps_state` — the name this DDL gives the ledger's primary key,
    and an ordinary name for something else to have — makes
    `CREATE TABLE IF NOT EXISTS public.__pbps_state` fail with `42P07` while the
    ledger is **still absent**. Read as "somebody else created it", that is
    `ensure_tables` reporting success over a database with no ledger, and the
    next `record` failing with `42P01` about a table this call said it had made
    sure of. So the answer comes from the catalog — both tables there, or the
    engine's own error, which names the squatter.

    The cost is one round trip per call that can tolerate something: the
    `SAVEPOINT` attempt, which outside a transaction is `25P01` and does
    nothing. That is the same round trip a separate "am I in a transaction"
    probe would cost, and it answers both questions.

<a id="decision-386"></a>

386. **The ledger is hidden by name *and* by kind.** SPEC §8.1 names two
    **tables**, and `modules_query` already reads that way: a view is kept
    whatever it is called, and only an ordinary table is filtered by name. The
    grants query applied the name filter to every `pg_class` row, so a project
    declaring a view `app.__pbps_state` had it pulled as a module while its
    `relacl` row was thrown away — the grant on it read back as absent, the
    apply's own read-back refused the plan for not having achieved its
    postcondition, and every plan after it proposed the same `GRANT` again.

    The filter is `relkind = 'r'` first and the two names second, so nothing
    but the tool's own kind of object can be hidden by carrying one of its
    names. `validate_table` refuses a declared *table* of either name
    (DECISIONS 274), which is why the table half needs no second thought and
    the view half needed this one.

<a id="decision-441"></a>

441. **A relation of another kind occupying a ledger name is caught after
    `ensure_tables`'s DDL, not by narrowing `ledger_is_there`'s probe.**
    Deferred from a review finding on #205 (issue #217): that probe joins
    `pg_class` on the two ledger names without filtering `relkind`, so a view
    of either name counts, and `ensure_tables` returns `Ok(())` for a database
    that has no ledger table at all.

    The narrow fix does not fix it, and this is measured on 18.6, not assumed.
    Filtering `relkind = 'r'` in the probe only makes it answer 0 where a view
    occupies the name; `ensure_tables` then still runs `CREATE TABLE IF NOT
    EXISTS public.__pbps_state`, which *also* skips a view of that name
    (`NOTICE: relation "__pbps_state" already exists, skipping`) and reports
    success. The probe deliberately asks the same question the DDL asks
    (DECISIONS 288) — any relation of that name, whatever its kind, because the
    point is to predict whether the DDL would do anything — so narrowing the
    probe does not stop the wrong prediction, it only moves which of the two
    questions gives it.

    So the confirmation goes **after** the DDL block instead — once a relation
    of each name exists, freshly created or already there, one catalog
    question filtered to `relkind = 'r'` decides whether both are ordinary
    tables, and names the occupant and its kind when one is not. That is a
    question the probe cannot answer earlier, because before the DDL has run
    or been skipped a view and an about-to-be-created table look the same to
    it.

    A kind check does not make the recording trustworthy, and is not asked to.
    Measured on 18.6: a matching auto-updatable view over a table with the
    ledger's own columns absorbs the insert (`INSERT 0 1`, `RETURNING id`
    yields a row, the row lands in the view's base table) — a *kind* check
    never sees this case fail, because the view answers correctly for `id`, and
    an ordinary table of the ledger's name and columns passes `relkind = 'r'`
    and does exactly the same silent redirection. What the confirmation buys is
    a clear, named refusal in the cases that already fail loudly one step
    later — `must be owner of table t` from `migrate_timeline_columns`'s
    `ALTER` on a view, or a confusing insert failure — not a guarantee that
    whatever answers `relkind = 'r'` is the tool's own ledger.

    Nor does the confirmation cover every path: it runs on `ensure_tables`,
    which only `record` and `lock` call. `prune` and `unlock` reach
    `is_initialized` (or, for `unlock`, nothing) instead and never call
    `ensure_tables`, so a decoy view still lets `prune`'s `DELETE_UP_TO` and
    `unlock`'s `DELETE_LOCK` write through it into the view's base table —
    measured on 18.6 on both, not assumed. Adding an `ensure_tables` call to
    either would make a command whose whole point is to delete also create
    ledger infrastructure, which this PR does not do; the gap is tracked as
    issue #396.

    A live test creates a view named `public.__pbps_state` over a table with
    the ledger's columns and asserts `ensure_tables` fails naming the view's
    kind, and that `record`'s `INSERT` never runs — the view's base table
    stays empty. A negative case beside it holds two ordinary ledger tables
    through both the creating and the already-there path of `ensure_tables`,
    and confirms `record` still succeeds.

    `pbps_mssql` does not share this shape, measured the same way: T-SQL's own
    guard is `OBJECT_ID(N'dbo.__pbps_state', N'U') IS NULL`, already filtered
    to `'U'` (user table), so a decoy view makes it evaluate true and send
    `CREATE TABLE dbo.__pbps_state`, which then fails loudly — measured,
    `Msg 2714: There is already an object named '__pbps_state' in the
    database.` — rather than skip. No corresponding change was made there.

    Superseded in part by DEC-3406.3 (#3406): `migrate_timeline_columns` and its
    `ALTER` are deleted, so of the two later failures named above only the
    insert's remains.

<a id="dec-313-1"></a>

**DEC-313.1. Before its first write, a PostgreSQL command compares the ledger's two
tables with the recipe pbps creates them from, and refuses when they
differ.** (#313, amending SPEC §8.1's trust model.) A role with `CREATE`
on `public` can create `__pbps_state` and `__pbps_lock` before pbps
does, grant them to `PUBLIC`, and attach a trigger; the deployment
account's next `lock` or `record` then runs that trigger with its own
privileges. Measured on 18.6 with separate attacker and deployment roles:
the marker the trigger writes appears on the first `lock` without this
check, and never with it. #217 had already refused a ledger name held by
a view; an ordinary table of the right name passed.

**A known layout, compared whole.** The ways a write can run code are
catalog rows — a trigger, a rule, a row-security policy, a column
default, a CHECK expression, an index expression, a column type with its
own input function — and listing them would be an open set. The recipe
is two `CREATE TABLE` statements whose catalog projection (columns with
type, nullability, identity and default; non-`NOT NULL` constraints;
index definitions) is closed and was measured identical on 18.6 and
16.15, apart from the `contype = 'n'` rows 18 adds, which are left out
because `attnotnull` carries them. Triggers, rules, policies and row
security are listed so any of them is a difference. The facts are
deparsed under the catalog reader's canonical settings
(`catalog::canonical_query`), since a setting the deployment role
carries — `quote_all_identifiers = on`, measured — otherwise renders the
recipe pbps created as someone else's. A `__pbps_state`
missing any of #103's five timeline columns is the recipe too: each is
a plain nullable integer with no default, and the migration adds
whichever are missing.

Superseded by DEC-3406.3 (#3406): a `__pbps_state` missing any of those columns is no longer the recipe and nothing adds them; each missing column is a difference the recipe check lists and refuses, like any other.

**And the owner**, because the shape alone is checked once: an owner can
add a trigger after the check passes. Trusted is the deployment account,
a role whose privileges it inherits or that it can `SET ROLE` to, the
database owner, or a superuser — owners whose powers the account already
has. Both membership tests: `pg_has_role(…, 'USAGE')` is false for a
`NOINHERIT` membership, which has `SET` (measured on 18.6 and 16.15). A least-privilege
deployment whose ledger a superuser or the database owner created keeps
working; one whose ledger belongs to some other role is refused by name,
with the owner in the message.

The comparison reads only world-readable catalogs, so `doctor` asks it
of the least-privileged account and reports `ledger.untrusted`, through
a field kept out of the published envelope schema (like `env_name`) so
that no schema version moves for a finding. `prune` and `unlock` do not
take the `ensure_tables` path and are #396's; SQL Server's ledger is not
this decision's.

*Amended by [DEC-863.1](#dec-863-1): the database owner is no longer trusted
for owning the database.*

<a id="dec-834-1"></a>

**DEC-834.1. Every login role that can add a trigger to the ledger must be
able to become the deployment account (#834, #838; amends DEC-313.1's owner
rule).** DEC-313.1 compared the ledger's shape once and trusted its owner when
the deployment account could inherit it or `SET ROLE` to it. That left two
ways to add a trigger after the check that the owner test never saw: a
`TRIGGER` grant — to one role, to `PUBLIC`, or through default privileges —
which PostgreSQL lets a grantee use without owning the table; and a group
owner whose *other* members inherit it. Either trigger then runs with the
deployment account's privileges on its next `lock` or `record`.

The rule is now the one `crates/pbps-pg/src/data_triggers.rs` applies to a
reference-data table's triggers: find every login role that can act — by
inheritance or `SET ROLE` — as a role owning a ledger table or holding
`TRIGGER` on it, and require each to be able to `SET ROLE` to the deployment
account or to a superuser role, or to be the database owner. Such a role can
add nothing that runs a privilege it lacked. The superuser path is asked on its
own because `pg_has_role` does not follow it: measured, a login role granted
`postgres` has `SET` on `postgres` and not on the deployment account, yet
`SET ROLE postgres; SET ROLE <deployer>` reaches it. And the role acted as must
also have `USAGE` on the ledger's schema: without it `CREATE TRIGGER` is
refused at the schema (`permission denied for schema public`, measured), so a
`TRIGGER` grant it cannot use is no reason to refuse a ledger. `NOLOGIN` roles are not actors
themselves: they act only through their members, each of whom is asked in its
own right, so a group role can still own the ledger while the deployment
account is its only login member. A login role that owns the ledger and cannot
become the deployment account is now refused even when the deployment account
can become it — it could log in and add the trigger itself.

Measured on 18.6 and 16.15 with separate deployment, attacker and group roles:
a `TRIGGER` grant to the attacker, a `TRIGGER` grant to `PUBLIC`, and a group
owner the attacker also inherits are each refused naming the attacker, while
a `TRIGGER` grant to the deployment account and a `NOLOGIN` group owner the
deployment account holds `NOINHERIT` are accepted.

*Amended by [DEC-863.1](#dec-863-1): "or to be the database owner" no longer
holds.*

<a id="dec-862-1"></a>

**DEC-862.1. A role with a live session is an actor even when it can no longer
log in (#862; amends DEC-834.1).** DEC-834.1 counted only `rolcanlogin` roles
as editors of the ledger, on the reasoning that a `NOLOGIN` role acts only
through its members. `ALTER ROLE … NOLOGIN` does not end a session the role
already has, so a role that connected while it could log in and was then made
`NOLOGIN` keeps its ownership or `TRIGGER` grant in that session, and can add a
trigger between the check and the write. An editor is now a login role or any
role with a backend in `pg_stat_activity` connected to this database
(`usesysid` and `datid`, which every role may read — a session cannot change
database, so one elsewhere cannot use a grant here) and, where the
deployment account can see it, a client backend rather than a background
worker. Another role's `backend_type` is visible only with `pg_read_all_stats`
or as a superuser (measured; it is NULL otherwise), so an unclassifiable row
is counted — a least-privileged account refuses while such a worker runs, and
`pg_read_all_stats` lets it tell the two apart; a `NOLOGIN` group with no session of its own is still not one, so a
group owner whose only login member is the deployment account keeps working.

<a id="dec-868-1"></a>

**DEC-868.1. A confidential record keeps its whole snapshot and checksum in a
separate protected ledger table, and leaves nothing a pre-feature reader can
project (#594, #868; chooses the layout ADR-0016 decision 5 left open).** A
pre-feature binary cannot be changed, and it reads two places: its timeline
query projects `__pbps_state.plan_checksum` for every row, whatever the state
version, and `latest`, `history`, its fallback query and `status` parse
`state_json`, which holds a second copy — `status` prints it literally in a
staged-resume command. Any design that leaves a confidential verifier in either
place is exposed by readers that will never learn a new flag, so versioned
metadata, redaction in new clients, a warning or an operator assertion cannot
be the boundary.

*Chosen: protected storage.* For a confidential record the ordinary row in
`__pbps_state` keeps its identity and non-verifier columns (`id`, `applied_at`,
`kind`, `git_sha`, `operator`), writes `plan_checksum` and `reason` as NULL —
`reason` because a failure's tool-written reason can quote a checksum (a staged
resume against a different plan names the checkpoint's), so it is not a
non-verifier column — and
stores a stub `state_json` carrying only a new state-format version and the
confidential classification, with the matching `state_version`. A pre-feature
reader therefore sees a NULL checksum and an unsupported version; its `status`
and `plan` refuse on the version instead of printing anything. The complete
snapshot — not a list of fields thought to be sensitive, which would be the
open set this project refuses to maintain — the plan checksum and the reason are written
to `__pbps_state_confidential` (`public` on PostgreSQL, `dbo` on SQL Server),
keyed by the ordinary row's `id`, in the same transaction as the ordinary row,
so neither exists without the other. Ordinary records, and every existing row,
are unchanged: no migration touches them, and the protected table is created
only when the first confidential record is written.

*Rejected: qualifying readers of the existing ledger.* Proving that everyone
who can read `__pbps_state` is authorized, and refusing otherwise, needs no
new storage but requires revoking the human read-only access SPEC §8.1
recommends before any confidential plan, and a later `SELECT` grant would
expose every historical confidential checksum at once. Protected storage keeps
the ordinary ledger readable by the people it serves today.

*Who may read it.* Before a confidential plan is published and again before
apply DDL, pbps qualifies the protected table from the catalog, read-only: every
role that can read it — through ownership, `SELECT`, a predefined role such as
`pg_read_all_data` or `db_datareader`, a server-level or ownership-chain path,
or membership — must be able to become the deployment account or be a
superuser/`sysadmin`, and the ledger-integrity rules (DEC-313.1, DEC-834.1)
apply to it as to the other two tables. There is no database-owner exemption
(#863). Statement and audit capture that would record the INSERT's values —
PostgreSQL `log_statement` of `mod` or `all`, statement-duration logging,
`auto_explain` with parameters, `pgaudit` object or write auditing; a SQL Server
audit specification or extended-event session covering the table, its schema or
the database — counts as a reader it cannot qualify. Anything it cannot
establish, including a catalog it may not read, refuses the confidential
operation; pbps never changes a grant or an audit policy to pass. A principal
that can take a backup is a reader too, whatever its `SELECT`: on SQL Server
`db_backupoperator`, `db_owner` and holders of `BACKUP DATABASE`/`BACKUP LOG`;
on PostgreSQL roles with `REPLICATION` (a base backup copies every table) and
`pg_read_all_data`/`pg_read_server_files`/`pg_execute_server_program`. Each must
meet the same rule or the operation refuses. Once a qualified principal has
taken a backup, the copy's storage is its holder's responsibility, as a
downloaded plan file is (ADR-0016 decision 5); pbps cannot observe it.

*Before the table exists.* It is created on first use, so the first
confidential plan meets no table to qualify — and neither refusing that plan
nor reading absence as safety is acceptable. An absent table is qualified as
the table the deployment account would create: its owner is that account; its
initial readers are the grants the ledger schema's default privileges give a
new table of that owner (`pg_default_acl` on PostgreSQL; on SQL Server the
`SELECT`/`CONTROL` held on schema `dbo` or the database, which a new table
inherits); plus the global readers (superusers/`sysadmin`, `pg_read_all_data`,
`db_datareader`, `db_owner`) and the statement and audit capture above. Each
must meet the same rule as for an existing table. The apply then creates the
table inside its own transaction and qualifies the *actual* table again before
the first confidential write, so a default privilege or grant added between the
two checks still refuses.

*Readers.* New binaries join the two tables. A confidential row whose protected
half is unreadable is reported `Denied`, never with a checksum; one whose
protected half is missing is `Malformed` (absent, empty and unreadable stay
three answers). `state list` and `status` show the classification and a
non-executable placeholder, never the checksum, outside a qualified protected
output. The UI calls the CLI of the same build, so a field added to its row
contract ships with the parser that accepts it.

*Failure and recovery.* Both halves of a record are one transaction on both
engines, so an interrupted write leaves neither. The gate is re-established
before a staged apply's first statement and on `--resume`; losing the
qualification mid-run refuses the next statement, and the failed attempt is
recorded as a confidential record or not at all.

*The test contract for parts 2–4.* Live on both engines: an unqualified
protected table (a stray reader, statement logging on) refuses before output,
DDL or recording; the ordinary row of a confidential record has a NULL checksum
and a stub `state_json`; removing the gate or writing the checksum to the
ordinary row fails a negative control. And a pre-feature binary built from a
pinned commit, run against ledgers holding ordinary and confidential records —
human and JSON `state list`, `status` including a staged checkpoint, the
unsupported-version and fallback paths, and direct `SELECT *` on the ordinary
table — never outputs a confidential checksum, while ordinary records' history
and approval by the same SHA-256 keep working.

*Superseded by [DEC-952.1](#dec-952-1): the fingerprints are keyed, so there is
no verifier to store apart and no protected table.*

<a id="dec-878-1"></a>

**DEC-878.1. Each engine writes a confidential record's two halves in one
statement, and prunes them together behind the protected table's integrity
gate (#878; implements DEC-868.1's storage).** PostgreSQL inserts the ordinary
row in a data-modifying CTE whose `RETURNING id` feeds the protected insert;
SQL Server's ordinary insert carries `OUTPUT INSERTED.id … INTO
dbo.__pbps_state_confidential` beside `OUTPUT INSERTED.id` for the caller. One
statement, so a protected insert that fails — measured with the protected
table's `INSERT` withheld from a least-privileged account — leaves no ordinary
row either. On SQL Server the same clause is a guard: the engine refuses
`OUTPUT … INTO` a table with an enabled trigger (Msg 331), so a trigger added to
the protected table cannot run inside a confidential insert.

No foreign key joins the halves. It would need `REFERENCES` on `__pbps_state`
from a least-privileged deployment account, it adds engine-created triggers on
PostgreSQL, and on SQL Server it would forbid the `OUTPUT … INTO` above; the
one-statement write and the one-statement prune keep the halves together
instead. Prune deletes both halves up to the same id in one statement on
PostgreSQL and in one transaction on SQL Server, after the protected table is
held to its recipe (DEC-313.1's method; on SQL Server a new shape, trigger,
security-predicate and owner check, since DEC-313.1 was PostgreSQL's). The SQL
Server batch takes an exclusive table lock *before* re-checking for a trigger,
so none can be added between the check and the delete. The protected table is
in both engines' ledger-name filters, so the pull never takes it for managed
schema. Reader qualification is #879 and #880.

*Superseded by [DEC-952.1](#dec-952-1); #952 removed the protected table this
entry describes.*

<a id="dec-901-1"></a>

**DEC-901.1. The ledger comparison reads the table's own row, the identity
column's sequence and every relation at a ledger name, and `prune` and `unlock`
ask it before they delete (#901; amends DEC-313.1).** DEC-313.1 compared what
hangs off the two tables and called that projection closed. It was not: an
`UNLOGGED` ledger (truncated after a crash), a typed one (`ALTER TYPE …
CASCADE` changes it without owning it), one in an inheritance tree (reads reach
a table never inspected), a descending identity (`ORDER BY id DESC` stops
meaning newest-first) and a table with no columns (no facts, so skipped as
absent) all kept every column, constraint and index of the recipe and passed.
The facts now include persistence, access method, replica identity, a type the
table was created `OF`, either end of `pg_inherits`, and the identity
sequence's type, start, increment, bounds, cache and cycle. The recipe's
values were measured identical on 18.6 and 16.15, and `pg_sequence` is
world-readable there, so `doctor` can still ask this of the least-privileged
account. A view or another kind at a ledger name is a problem in the words the
write path's refusal already used (#217), so `doctor` names it rather than
reading an absent ledger.

`prune` and `unlock` run the same check before their DELETE, which fires a
trigger and follows a view exactly as `lock`'s INSERT does (#396). Not through
`ensure_tables`: a command that deletes should not create the ledger as a side
effect, and an absent lock table still answers "not held". Every ordinary read
and delete names the tables with `ONLY`, so a read that runs no check, such as
`latest`, cannot take a descendant's row as the newest snapshot (#900).

A subset of #103's timeline columns stays the recipe, but the migration now
asks for all five rather than `state_version` alone, so a ledger lacking one of
the others is migrated before `record` writes to it (#841).

Superseded by DEC-3406.3 (#3406): there is no migration and no accepted subset; a ledger lacking one column is refused like one lacking all five.

Because the recipe now requires `heap`, both `CREATE TABLE`s say `USING heap`
instead of taking `default_table_access_method`: a deployment account whose
setting names another installed method would otherwise create a ledger that the
check then refuses. `emit.rs` writes the clause on managed tables for the same
reason. Measured on 18.6 with a second method built on the heap handler.

The protected table DEC-878.1 added was held to the same table-level facts and
created `USING heap` too, until #952 removed it (DEC-952.1). `prune`'s one gate now covers all three tables, so a
view at the protected name is refused before the combined delete (#885). A
table inheriting from the protected one is refused rather than deleted around
with `ONLY`, as for the other two.

<a id="dec-912-1"></a>

**DEC-912.1. A login role that can reset the ledger's id sequence must be able
to become the deployment account too (#912; extends DEC-834.1's editor rule).**
DEC-901.1 compares the identity sequence's configuration, not who may use it.
`setval` needs only `UPDATE` on the sequence, and a value set below the newest
id makes the next records sort under older ones, so `latest`, `history` and
`prune` read the wrong row as newest. Every login role, or role with a live
session, that can act as a holder of that `UPDATE` (directly, through
`PUBLIC`, or through a role it can `SET ROLE` to) and cannot become the
deployment account or a superuser is now a problem, named as able to reset the
sequence.

Unlike the trigger rule, this one has no schema `USAGE` clause. `CREATE TRIGGER`
resolves the table by name, so a grantee without `USAGE` cannot use its grant,
but `setval` also takes an oid, which needs no name lookup: measured on 18.6, a
role with `UPDATE` and no `USAGE` on the schema moved the sequence. `USAGE`
alone allows only `nextval`, which moves forward and reorders nothing. `ALTER
SEQUENCE` needs ownership, which follows the table's owner and cannot be
changed apart from it, measured on 18.6 and 16.15, so the trigger rule's owner
test already covers it. A role that rule names is not named twice.

And the role must be able to call `setval`. `UPDATE` alone is not enough once
`EXECUTE` on both of its overloads is revoked from `PUBLIC`: measured on 18.6
and 16.15, each call is then refused, and naming such a role would refuse a
ledger nobody can reorder. One role reached by `SET ROLE` must hold both the
`UPDATE` and the `EXECUTE`, since the call runs with that role's privileges.

<a id="dec-894-1"></a>

**DEC-894.1. On SQL Server, a project table that the database collation folds
onto an ordinary ledger name is refused before the ledger is written, not
adopted (#894; extends DEC-878.1's spelling fact to `__pbps_state` and
`__pbps_lock`).** `OBJECT_ID` compares names under the database collation, so
on a case-insensitive database `dbo.__pbps_state` resolves to a project's own
`dbo.__PBPS_STATE`. The pull and validation reserve only the exact spelling,
and `CREATE_STATE`'s `IF OBJECT_ID(…) IS NULL` then skipped creating the ledger,
so `record`, `lock`, `prune` and `unlock` wrote to the project's table.
`ensure_tables`, `prune` and `unlock` now compare `OBJECT_NAME(OBJECT_ID(…))`
with the exact spelling under `Latin1_General_BIN2`, and refuse by the found
name when they differ. The table is the project's and stays the project's:
reserving every folded spelling instead would take a name from projects on
case-sensitive databases, where `dbo.__PBPS_STATE` is a different table and
`OBJECT_ID` is exact (measured on the pinned server, both collations). Reads
are not gated. A folded table without the ledger's columns fails them loudly,
and the next write refuses by name.

<a id="dec-954-1"></a>

**DEC-954.1. SQL Server ledger names are compared with a `|` appended to both
sides, because `=`, `<>` and `IN` pad trailing spaces even under
`Latin1_General_BIN2` (#954; completes DEC-878.1 and DEC-894.1).** Measured on
the pinned server: with a project table `dbo.[__pbps_state ]`, `OBJECT_ID(N'dbo.__pbps_state')`
resolves to it on every collation, `OBJECT_NAME(…) COLLATE Latin1_General_BIN2
<> N'__pbps_state'` is false, and an `INSERT INTO dbo.__pbps_state` lands in
it. So the spelling checks passed a padded name, and the pull's filter hid the
project's table as the ledger. Appending the same character to both sides puts
any trailing space before it, where padding cannot reach. It is one idiom for
all three comparisons. A `DATALENGTH` test would work too, but only paired
with its own name: an `IN` list of lengths lets `'__pbps_lock '` through,
because it is exactly as long as `'__pbps_state'`.

The object-name side is tested `IS NOT NULL` before the sentinel is appended.
Under `CONCAT_NULL_YIELDS_NULL OFF`, which a server's `user options` can make
the default and pbps does not pin, `NULL + N'|'` is `N'|'` (measured), so an
absent table would otherwise read as misspelt and refuse creating the ledger.
The pull's filter compares `sys` names, which are never NULL.

<a id="dec-372-1"></a>

**DEC-372.1. A ledger row holding a value `record` never writes is refused for
that row, and a negative `state_version` is such a value (#372).** `timeline()`
reads the projected columns of every row in one batch. A negative or NULL
`tables_count`/`modules_count`, a negative staged count, or a negative
`state_version` was a `BadRow` that `?`d out of `projected_row`. So one
hand-edited or foreign-written row failed the whole call, and every readable
row went with it. That is the "thrown, not carried" shape DECISIONS 218 rules
out, and #353 had already fixed it twice on this same function, for an
unsupported version and for a half-populated staged pair. Each of these is now
the row's `Unreadable::Malformed`, naming the column and the value. The NULL
count is included, although it failed one step earlier, at the "must not be
NULL" read, because it is another route into the same kind of bad row. Only a
failure to read a column at all is still thrown.

`state_version` was the open question. It is this crate's own monotonic
marker, so a negative one could be read as evidence that the whole read is
wrong: schema drift, or another writer sharing the table name. It is carried
like the counts anyway. A query that had drifted from the table would show on
every row and every column, not on one value in one row, and the version
check that already refuses an unsupported version carries that row too.
Making the one malformed marker a hard failure would recreate, for this
column, the batch-wide outage the rest of this entry removes.

<a id="dec-952-1"></a>

**DEC-952.1. External-input fingerprints are HMAC-SHA256 under a per-environment
key that pbps generates and checks but does not keep; nothing a resolver plan
records is a verifier to hide, so the ledger stores it as it stores any plan
(#952; supersedes DECISIONS 490 in part, DEC-868.1 and DEC-878.1,
amends ADR-0016 decision 5).**
The secret was never the fingerprint. A bare SHA-256 over a definition that
carries a literal is a guessing oracle for anyone who can compute it, and
DEC-868.1 answered by hiding the oracle. It kept the checksum in a protected
table and proved from the catalog that every reader of that table could become
the deployment account. That proof re-derives an engine's effective
permissions, the second implementation DECISIONS 521 warns against. On SQL
Server it did not converge: #880 / PR #928 ran 16 review rounds, and nearly
every round found another real authorization path. It also could not have held.
Measured on SQL Server 2025 (#918), the INSERT's parameters reach the plan cache
and Query Store, readable by principals the proof never asks about.

Keying removes the oracle rather than hiding it. Without the key, a fingerprint
tests no guess, and neither does a checksum or snapshot derived from it.

*The key.*
- It is per environment, never shared, never defaulted. A key one environment's
  fingerprints were made under is no evidence for another's.
- An environment names its source exactly as it names its connection string:
  `fingerprint_key_env` (a variable) or `fingerprint_key_file` (a file readable
  by its owner only). Both is refused when `pbps.yml` is read.
- Owner-only is proved from Unix permission bits. On a platform without them,
  where pbps reads no ACLs, a key file is refused rather than trusted, and
  `key generate --out` refuses to write one. The variable form works
  everywhere.
- A variable that is unset and one that is set but not valid text are
  different faults, reported with different remedies.
- It is base64 of at least 32 bytes, HMAC-SHA256's own output length.
  `pbps key generate` prints one, or writes a new mode-0600 file and never
  overwrites an existing one, because a replaced key voids every pending plan.
- `pbps doctor` reports its key identifier: the first 8 bytes of an HMAC under
  the key over a fixed label. The identifier tells keys apart and reveals
  nothing usable.

*Why pbps does not keep it.* The only places pbps could keep a key are the
target database, whose readers are the problem, or the local disk, which the
machine that plans and the machine that applies do not share. A service would
be the approval or key-management system ADR-0016 refuses, and SPEC 14.3's
air-gapped rule refuses it too. The operator's secret tooling already delivers
the connection string. It delivers the key the same way.

*Two kinds of key.* A fingerprint that outlives the process, sealed into a plan
and compared at apply, is made under the environment's key. The sealed plan
records the key identifier, and `apply` under another key refuses with a replan
remedy (#614, #616, which seal and recheck and did not exist when this was
decided). A fingerprint compared and dropped within one process needs no shared
key: the capture comparison and the authorization-context digests use a random
per-process key (`FingerprintKey::process`). No bare SHA-256 over a private input
exists anywhere, not even in memory.

*The primitive.* It is RustCrypto's `hmac` 0.13 over `sha2` 0.11, the pair
`postgres-protocol` already resolves (DECISIONS 434), rather than a new `hmac`
0.12 for the workspace's `sha2` 0.10. RFC 4231 test case 2 pins it. Every part
is length-framed, so moving a boundary between rule, component and input changes
the message.

*What stays.* The source of retained definitions is still private while it is
reconstructed (#617). Keying the verifiers does not declassify the definitions
they cover. A leaked key restores the guessing exposure to its holders, who
already hold the credentials that read the definitions.

<a id="dec-863-1"></a>

**DEC-863.1. The database owner is an editor like any other: it must be able to
become the deployment account or a superuser, or the ledger is refused (#863;
amends DEC-313.1 and DEC-834.1).** Both entries exempted the database owner from
the editor rule. The reasoning was that its powers were ones the account
already had. They are not. Owning the database gives a non-superuser owner no
privilege of the deployment account's. If it reaches `TRIGGER` on a ledger
table (through `PUBLIC`, a grant, or the table's ownership) and has `USAGE` on
the schema, it can attach a security-invoker trigger. That trigger then runs
with the deployment account's privileges on its next `lock` or `record`.
Measured on the pinned 18.x server: with the database owned by a non-superuser
login role and `TRIGGER` on `__pbps_lock` granted to `PUBLIC`, the owner is now
named. Once that role is granted the deployment account, it is not.

*The behaviour change.* One layout that used to pass is now refused before
any write: a non-superuser database owner that owns the ledger tables, or
holds `TRIGGER` on them, while the deployment account holds DML only. Each
refusal, and the same text in `doctor`, names the role and gives the remedies
as statements to run, with both role names quoted:
- `GRANT "<deployer>" TO "<owner>";`, so that the owner can `SET ROLE` to the
  deployment account;
- `ALTER TABLE public.<table> OWNER TO "<deployer>";`, when the owner acts
  through the table's ownership;
- or revoke the `TRIGGER` (for the sequence, `UPDATE`) grant it reaches the
  table through.

A `NOLOGIN` group owner whose only login member is the deployment account
remains accepted (DEC-834.1).

<a id="dec-463-1"></a>

**DEC-463.1. A PostgreSQL ledger migration that fails with SQLSTATE `42501`
prescribes ownership only when the catalog shows ownership is missing, and
keeps neutral guidance otherwise (#463).** The timeline-column migration
(DECISIONS 435) runs an `ALTER TABLE` on `public.__pbps_state`, and PostgreSQL
authorizes `ALTER TABLE` by ownership, not by a grantable privilege. A role that
reads and writes the ledger without owning it therefore fails with `42501`, and
telling it to obtain ownership, through `pbps doctor`'s migration readiness
check, is the actionable answer.

`42501` alone does not establish that cause. It is also what an event trigger
raises when it rejects the `ALTER`, whatever the role owns. An owner blocked
that way, told to go and obtain the ownership it already holds, is sent
somewhere that cannot help. So on `42501` the migration asks the catalog one
more question, whether `current_user` holds `USAGE` on the table's owner role
(`pg_has_role(current_user, relowner, 'USAGE')`). It prescribes ownership only
when the answer is that it does not.

That diagnostic can itself fail or come back without an answer. It runs under
a savepoint, so a failure leaves the caller's transaction usable. Its failure
means "unknown", and unknown is not "missing"
(`migration_ownership_missing` returns `None`). In that case, and for every
code other than `42501`, the error carries neutral guidance: investigate the
original database error, which stays in the chain. A diagnostic that guessed
would replace a true error with a confident wrong one.

Pinned by `only_verified_missing_ownership_recommends_obtaining_rights`
(`crates/pbps-pg/src/state.rs`) for the three-way guidance, by
`an_owner_trigger_permission_failure_does_not_claim_missing_ownership` for the
owner an event trigger blocks, and by
`a_role_without_ownership_is_refused_by_name_on_a_pre_migration_ledger` for
the DML-only non-owner who is correctly told to obtain ownership (both in
`crates/pbps-pg/tests/live.rs`).

Superseded by DEC-3406.3 (#3406): the timeline-column migration, its `42501` diagnosis and these tests are deleted; no command runs `ALTER TABLE` on the ledger.

<a id="dec-898-1"></a>

**DEC-898.1. Concurrent ledger creation is tolerated on PostgreSQL and
serialized on SQL Server.** Two pipelines reaching an empty database at once
both run the create, and one of them loses.

On PostgreSQL the loser's error surfaces as one of three codes: `42P07` on the
table, `23505` on the catalog's unique index, or `42710` on the table's
composite row type, which PostgreSQL creates under the same name. The first two
were already tolerated. The third was not, and the race failed in CI twice. All
three are now handed to the catalog recheck, which alone decides success. So a
stand-in of the ledger's name, such as a bare row type, is still refused by
name.

On SQL Server the create is `IF OBJECT_ID(...) IS NULL` then `CREATE TABLE`, a
check-then-act. Measured on the pinned server, the loser's `CREATE` failed with
Msg 2714 on 37 of 300 calls over 150 races. Tolerating 2714 after the fact, as
PostgreSQL does, is not available: `record` runs inside the apply's
`XACT_ABORT ON` transaction, which the error has already doomed. So every
statement that creates or reshapes a ledger table runs under an exclusive
`sp_getapplock` owned by a transaction. The loser waits for the winner's commit
and then finds the table. The batch's own transaction nests in a caller's
transaction, and the lock lasts until that caller's commit. A failure rolls
back only a transaction the batch opened itself.

Pinned by `two_pipelines_initializing_the_ledger_at_once_both_succeed`,
`a_refused_ledger_create_leaves_no_transaction_open` and
`the_ledger_created_inside_a_callers_transaction_follows_that_transaction`
(`crates/pbps-mssql/tests/live.rs`). On the PostgreSQL side it is pinned by
`a_concurrent_creator_is_recognised_by_each_code_it_can_surface_as`
(`crates/pbps-pg/src/state.rs`) and
`a_row_type_of_the_ledgers_name_without_the_table_is_still_refused`
(`crates/pbps-pg/tests/live.rs`).

<a id="dec-1188-1"></a>

**DEC-1188.1. The lock names the process holding it, inside `locked_by`, and
leaves the liveness call to the operator.** DECISIONS 285 makes `pbps unlock`
the human override for a lock that never expires. That override is only as
safe as the answer to "is the holder gone?". A git `user.name` answered it
badly: a CI runner usually has one account for every job.

So `engine::lock` renders `pbps_db::LockHolder`. It records the operator, the
host, the pid, the CI job, and the application name the holder's session
carries. The application name is read back from the engine, not assumed: a
connection string may name its own, and PostgreSQL cuts a name to 63 bytes. It
is JSON-quoted as the row's last field, so `holder_application_name` reads it
back exactly whatever the operator's name contains. Every reader of the lock
already shows `locked_by`. A new column would have been ledger DDL, with a
recipe change on both engines, and a human could check nothing more.

Each connection this process opens is named `pbps/<pid>/<nonce>` unless its
connection string names one. The nonce stops a later process that reuses the
pid from answering for this one. A name the string gives is kept, because
someone asked for it; the lock records it all the same.

Each dialect turns the recorded name into its session query, and the "locked
by" refusal and `pbps unlock` both print it. The query is also where the
engines differ, as measured:
- PostgreSQL 18.6 lists another role's session and its `application_name` to
  any role.
- SQL Server 17.0.4075.5 shows a login without `VIEW SERVER STATE` only its own
  session.

So the text says that an empty result from such a login proves nothing. A
session ending is also not the process exiting. The check stays the
operator's, and pbps makes no automatic liveness decision.

Pinned by `a_lock_names_its_holders_process_and_says_how_to_find_its_session`
(`crates/pbps-cli/tests/flow.rs` and `flow_pg.rs`) and
`a_session_is_named_for_this_process_unless_the_string_names_it`
(`crates/pbps-db/tests/live_mssql.rs` and `live_pg.rs`).

<a id="dec-1178-2"></a>

**DEC-1178.2. State version 8 adds a table's clustered layout and still reads
6 and 7; plan version 11 turns 10 away.** A state that lacks `clustered` reads
as the default layout, and that is a true reading of what the old reader
recorded, which is the rule that keeps 6 readable (DECISIONS 207). The old
reader declared no clustered index but a key's. Since #1186 it declared no key
laid out otherwise, either. A table it recorded before #1186 with a
nonclustered key is the exception, and it is not silent: the live read now
carries `clustered: heap` or names the clustered object, so the drift check
stops the next plan and `verify` names the table. Re-recording is `baseline`.
Raising the oldest readable version would force that on every environment to
catch a case the drift check already catches.

A plan is the other way round. A version 10 plan would deserialize, every key
in it clustered by default, and this build spells `CLUSTERED` where the old
one left it to the engine: the reviewed plan could be refused (1902) or build
a layout nobody reviewed. It is turned away as stale, and the remedy is a new
`plan --db`. Pinned by
`a_clustered_layout_round_trips_and_moves_through_the_cli`
(`crates/pbps-cli/tests/flow.rs`), whose last step removes the layout from the
recorded state and expects drift.

Superseded by DEC-3406.1 (#3406): versions 6 and 7 are no longer read.

<a id="dec-1175-3"></a>

**DEC-1175.3. State version 9 adds a column's collation and still reads 6 to
8; plan version 13 turns 12 away.** An absent collation is the database
default. That is what every column an older reader recorded was: a column
under another collation was reported as a limitation (DECISIONS 443), and no
recorder accepts a managed table carrying one. A state older than that report
reads back as drift. A version 12 plan would restate every `ALTER COLUMN`
without a collation, which this build's emitter reads as the default, moving
a collated column to it. So it is refused as stale.

Superseded by DEC-3406.1 (#3406): versions 6 to 8 are no longer read.

<a id="dec-1444-2"></a>

**DEC-1444.2. State version 14 adds a table's replica identity and still reads
6 to 13; plan version 18 turns 17 away.** An absent identity is the default.
That is what every table an older reader recorded had: one with any other
identity was left out of the pull as a limitation, and no recorder accepts a
managed table carrying one. A plan is read at its own version only, and an
older build reading a version 18 plan would create a table without the
identity it was reviewed with, so the version is what refuses it there.

Superseded by DEC-3406.1 (#3406): versions 6 to 13 are no longer read.

<a id="dec-1441-2"></a>

**DEC-1441.2. State version 15 adds a table's storage parameters and still
reads 6 to 14; plan version 19 turns 18 away.** Unlike the replica identity
(DEC-1444.2), an absent value is not always a true reading of an older
state: the older reader did not read `reloptions` at all, so a tuned table
was recorded without them. It is not silent. The live read now carries them,
so the drift check stops the next plan and `verify` names the table, as with
the clustered layout of DEC-1178.2; re-recording is `baseline`. Raising the
oldest readable version would force that on every environment, to catch a
case the drift check already catches. A plan is read at its own version
only, and an older build reading a version 19 plan would create a table
without its parameters.

Superseded by DEC-3406.1 (#3406): versions 6 to 14 are no longer read.

<a id="dec-1442-2"></a>

**DEC-1442.2. State version 16 adds index storage parameters and still reads
6 to 15; plan version 20 turns 19 away.** As with a table's (DEC-1441.2), an
older reader did not read an index's `reloptions`, so an older state of a
tuned index reads as drift that `verify` names, and `baseline` re-records it.
An older build reading a version 20 plan would build the index without them.

Superseded by DEC-3406.1 (#3406): versions 6 to 15 are no longer read.

<a id="dec-1443-2"></a>

**DEC-1443.2. State version 17 adds a table's persistence and still reads 6
to 16; plan version 21 turns 20 away.** An absent `unlogged` is a permanent
table, which is what every table an older reader recorded was: it left an
unlogged one out as a limitation, and no recorder accepts a managed table
carrying one. An older build reading a version 21 plan would create the
table permanent.

Superseded by DEC-3406.1 (#3406): versions 6 to 16 are no longer read.

<a id="dec-1176-2"></a>

**DEC-1176.2. State version 18 adds a table's `system_time` and still reads 6
to 17; plan version 23 turns 22 away.** An absent `system_time` is an ordinary
table. Every table an older reader recorded was one, because that reader left
a table with a period or system versioning out as a limitation. An older build
reading a version 23 plan would create an ordinary table, without its period
or history.

Superseded by DEC-3406.1 (#3406): versions 6 to 17 are no longer read.

<a id="dec-1167-2"></a>

**DEC-1167.2. State version 19 admits array column types and still reads 6 to
18; plan version 24 turns 23 away.** An older reader left a table with an
array column out as a limitation, so no recorded column is an array, and an
older state reads exactly as it did. An older build cannot parse `T[]`, so it
refuses a version 24 plan or state rather than misreading one.

Superseded by DEC-3406.1 (#3406): versions 6 to 18 are no longer read.

<a id="dec-1170-2"></a>

**DEC-1170.2. State version 20 adds a table's `partition_by` and
`partition_of` and still reads 6 to 19; plan version 25 turns 24 away.** An
older reader left a partitioned table and every partition out as a
limitation, so every table it recorded is neither, which is what the absent
fields read as. An older build reading a version 25 plan would create an
ordinary table where a partition tree was planned. The published schema set
is 29.

Superseded by DEC-3406.1 (#3406): versions 6 to 19 are no longer read.

<a id="dec-1172-2"></a>

**DEC-1172.2. State 26, plan 43 and schema set 51 carry row-security state;
the oldest readable state stays 6.** (#1172 PR A.) Table gains independent
enable/force flags and a policy map (DEC-1172.1). Earlier catalog readers
excluded tables with either flag or any policy, including disabled policies,
and a limitation on a managed table refuses recording. An old state's
missing fields therefore mean disabled flags and no policies, rather than
unread metadata. Default fields are skipped on serialization, preserving
ordinary-table schema bytes and checksums. Historical state and plan byte
fixtures keep their original envelope versions. A new envelope advances its
version deliberately; prior published schema archives are never rewritten.

PR C advances state/plan/schema-set to 28/45/52 for authored policy predicates and created-table operations (oldest state stays 6); the generated schemas change only their publication stamp.

Superseded by DEC-3406.1 (#3406): no oldest readable state is kept; only the current number is read.

<a id="dec-1523-2"></a>

**DEC-1523.2. State 29 admits type references; plan 46 requires their pins; published schema set 53 adds trusted_roles.** States 6–28 remain readable. Measured on 16 and 18, a referenced domain remains a domain in the column catalog: an older reader's omission cannot represent the new state. Plans require the current version so an older apply cannot skip prerequisites.


<a id="dec-2402-1"></a>

**DEC-2402.1. External data work is a self-reported ledger event, carrying the
previous managed state and never establishing schema provenance.**
`state record-data-work` records either a script path and SHA-256 of the bytes
read now, or a nonblank external version (at most 1024 UTF-8 bytes). It never
executes the script, verifies the reported result, or changes reference data.
The report requires a retained `apply` row with its expand checksum in this
target ledger, checked under the ordinary apply/baseline lock; baseline,
bootstrap, staged, failed and data-work rows cannot supply that evidence.
Pruned evidence refuses, as does a missing, empty or unreadable previous
snapshot. A staged checkpoint must be finished or explicitly baselined first.
There is no built-in contract assertion here; #2401 owns plan-time assertions.

The `data_work` kind carries identity, expand checksum, `completed`/`failed`
outcome and optional notes (at most 4096 UTF-8 bytes) in `state_json`. Explicit
reason and operator use the existing fields and storage bounds, including
DEC-2330.1's operator precedence. Bounds refuse rather than truncate. Recording
a failed outcome successfully exits 0. The reporting checkout's Git SHA is
audit metadata; top-level `plan_checksum` is absent because no plan ran.
Schema, identities, declared expressions/bindings, module dependencies and
baseline evidence are copied from the newest snapshot under the lock. A later
failed apply clears this report payload when constructing its own audit row.

Snapshot version 34 introduces this optional payload; versions 6–33 retain
their original meaning and remain readable, with no data-work record. Appending
constructs a version-34 snapshot without rewriting old rows. A data-work payload
in an earlier version is malformed. The free-text kind already fits both
engines' tables, so this adds no columns or DDL. Existing legacy projection
migration remains unchanged. Older clients refuse version 34 before parsing.
`state list` retains projected-only reads and shows the new kind, operator and
reason; `state show` carries the complete record. The recording command uses
the findings envelope. Published schema set 64 is ordered after #2432's 63,
with a complete new archive and no changes to prior archives (DECISIONS 465).

`StateKind::establishes_schema()` exhaustively classifies Apply, Baseline,
Bootstrap and Staged as schema evidence, and Failed and DataWork as audit-only.
Both engines bind an SQL allowlist derived from this match, bounded by the
snapshot ID already observed. The planning shortcut uses the same method;
no reporting checkout can replace deployed-commit evidence (DEC-2397.1).
Drift/verify and ordinary baseline reads still use the newest managed snapshot.
A data-work outcome does not acquire failed-deployment or resume semantics.

Superseded by DEC-3406.1 (#3406): versions 6 to 33 are no longer read, and appending copies the newest state of the current number.

<a id="dec-964-1"></a>

**DEC-964.1. Distinct environments cannot share a declared fingerprint-key
source or a successfully loaded KeyId (#964; completes DEC-952.1).**
Configuration rejects repeated variable names and repeated file addresses after
joining the declared file to the config directory. Comparison ignores harmless
dots and separators, keeps native path identity and parent components, and
never opens or canonicalizes a key. Only a mixed relative/absolute comparison
needs a once-captured absolute base; failure to establish it is a configuration
error, not evidence that sources differ. Runtime Project roots and loading paths
remain unchanged. Symlinks, hard links, copied files and other address aliases
are not an inode-identity proof.

The rule is parser-wide, including configuration read from history. Historical
shared-source YAML is refused with its original cause; valid historical distinct
sources do not require their key files to exist. Do not silently substitute
today's paths or add a historical bypass.

Doctor loads each requested environment once, discards each secret after
obtaining its public KeyId, and groups only successful IDs. Every member of a
shared group gets an `environment.shared-fingerprint-key` Error naming all
members in sorted order, replacing its ordinary key Note. Independent load
errors, unconfigured sources and unique successful IDs retain their findings.
The requested order is preserved. This implements the specified public-ID
comparison; a truncated ID is not mathematical proof of equal secret bytes.

Selection stays local: no selected target checks all configured environments,
`--env` checks only that environment, and bare `--db` checks no named key. This
diagnostic never opens unselected secrets to make an estate-wide uniqueness
claim. It changes neither key generation/loading nor HMAC domains or persisted
formats, and rotates no key. Sharing is an ordinary Error/exit-2 finding when
the diagnosis is otherwise answerable; an independently unreadable environment
retains doctor's exit-1 precedence.


<a id="dec-2950-11"></a>

**DEC-2950.11. The SQLite ledger's state table is plain `TEXT`, never `STRICT`, with `AUTOINCREMENT` and character-width `CHECK`s, and it is created only when the catalog says it is missing (#2950).** The table lives in the application's file, and the oldest library an application may run is the project's version floor (3.35, DEC-2950.4). So the text stored in the file has to open there, and what pbps runs on its own bundled library is a separate matter. Each statement below was run on the bundled SQLite 3.54.1 unless it says it is documented.

- **The recipe is the stored text.** The engine stores `CREATE TABLE IF NOT EXISTS main.t (...)` as `CREATE TABLE t (...)`, with neither `IF NOT EXISTS` nor `main.` (measured). The recipe is therefore a body, the statement is built from it, and the text a table pbps made must read back as `CREATE TABLE ` and the body, which makes a comparison of a live table with its recipe a string equality. A test writes the text out, because files that pbps has touched hold it.
- **Columns and types.** The columns are the ones SPEC 8.1 gives every engine. `applied_at` is `TEXT` with `strftime('%Y-%m-%dT%H:%M:%f', 'now')`: UTC, ISO 8601, three decimals, the text the other engines return. Two statements in one transaction can share a millisecond (measured), so it records when and `id` is the order. `id` is `INTEGER PRIMARY KEY AUTOINCREMENT`, because a plain integer key hands the id of a deleted newest row to the next insert (measured: ids 1, 2, 3 after deleting 3 and inserting again) and `latest`, the revision a plan pins and the prune boundary all read a bigger id as a newer entry. The widths are `CHECK (length(col) <= n)`, which counts characters: 1000 emoji (4000 bytes) pass a limit of 1000 and 1001 fail with code 275. They equal PostgreSQL's, so a state recorded under any engine fits any ledger, and `plan_checksum` is at most 64, not exactly 64, so a shorter value is taken where that engine takes it. `length()` stops at an embedded NUL, so the cut in `truncate_reason` is the bound and the `CHECK` is the backstop. A `--reason` the user supplied is not cut and fails loudly.
- **Written by SQL, bound by value.** Every statement is `main.`-qualified: an unqualified name finds a `TEMP` table of that name first (measured). A nullable value is `NULL`, which the connection's value type holds, so there is one `INSERT ... RETURNING id` for both a staged checkpoint and any other entry. `record` and `ensure_tables` never `BEGIN`: they are plain statements and a savepoint, so they join an apply's transaction and are rolled back with it, and outside one they are statements of their own.
- **The table is created only when the catalog says it is missing.** The probe is `main.sqlite_schema`, which needs no lock, and the engine has no code for "no such table" (the generic code 1, text only), so the catalog is also the only clean way to ask. A name held by a view, an index or anything but a table is refused: `CREATE TABLE IF NOT EXISTS` over a view reports no error and makes no table (measured), so without the check `ensure_tables` would return `Ok` over a database with no ledger. What the probe does not do on this library is spare a lock: `CREATE TABLE IF NOT EXISTS` on a table that is there takes the write lock on 3.46.1 and 3.53.1 and does not on the bundled 3.54.1 (all measured), so the rule is kept for the check and no test can tell a skipped statement from a sent one.
- **Waiting is the state layer's.** The connection waits for nothing by default. Eight processes creating the ledger at once: with no wait seven failed `database is locked`, with two seconds all eight succeeded (measured). The ledger's statements wait five seconds, and a refusal after that says the other connection's lock is not this tool's and `pbps unlock` does not clear it. In the delete journal mode a reader that stays open makes a writer's commit fail after the wait; the creation then leaves no transaction open.

Rejected:
- **`STRICT`.** It needs 3.37, and an older library cannot read the schema of a file that has a `STRICT` table, so a ledger written as one would make the whole file unreadable at the floor. This is documented behaviour; no library older than 3.46 was available to measure it.
- **A JSON function in the DDL.** `state_json` is `TEXT`; a `CHECK (json_valid(...))` would make every write fail on a library without the function, which is built in only from 3.38 (documented, not measured here).
- **Epoch integers for the time.** They would need a render step, could not be read by a person, and the other engines return ISO text.
- **Sending `CREATE TABLE IF NOT EXISTS` on every call.** It would make no check of what holds the name, and on older libraries it would take the write lock for nothing; kept out of the common path, not relied on.
- **A plain integer key.** Its ids are reused.
- **Truncating in the column and not in the snapshot.** The operator is cut in the snapshot before it is serialized, so the JSON and the column agree on what was recorded.


<a id="dec-2950-12"></a>

**DEC-2950.12. A read of the SQLite ledger is a read: it never creates, writes or changes the connection, and absent, empty and unreadable stay three answers; the timeline is one statement and carries an unreadable row with that row (#2950).** The readers are `latest`, `entry`, `deployed_revision`, `has_applied_plan` and `timeline` in `crates/pbps-sqlite/src/state/read.rs`. The write path and the reasons for the table's shape are DEC-2950.11.

- **A read creates nothing and writes nothing.** A fresh database's schema is empty after any read, and a read of a ledger changes neither the data version nor the schema version. The only thing a read sets on the connection is the wait for another writer. A read is not stopped by a writer elsewhere in either journal mode (measured: the reader sees the last committed data while another connection holds `BEGIN IMMEDIATE`).
- **Three answers.** No state table is `NotInitialized`, whose remedy is `baseline` or `bootstrap`. A table with no entries is `Ok(None)` or an empty list. An entry that cannot be read is `BadEntry` for the call that asked for it, naming its id, and the raw entry stays reachable through `entry` so the caller learns why. Something that is not an ordinary table in the state name is refused and is neither absent nor present, as in DEC-2950.11. Every reader asks first, so `deployed_revision` and `has_applied_plan` also answer `NotInitialized` for an absent ledger; PostgreSQL answers those two with the engine's "no such table", which this engine cannot tell from any other error (the generic code 1, text only), and an absent ledger read as `false` or `None` would be the wrong answer to "was this applied".
- **One statement for the timeline.** It selects the projected columns, and `state_json` only for a row with no `state_version`, as `CASE WHEN state_version IS NULL THEN state_json END`. PostgreSQL and SQL Server need a second, chunked statement because a role may be denied the column and because a ledger from before the projection exists (superseded by DEC-3406.3, #3406: neither server engine reads `state_json` for the timeline at all); this ledger is created with the projection and SQLite has no column privileges, so there is no migration, no probe for the columns and no chunking, and no window in which a concurrent prune takes a row between two statements. A row whose projection is complete never reads or parses its snapshot (tested with a snapshot that is not JSON).
- **An unreadable row is that row's.** A version outside the readable range, a count that is negative, NULL beside a version, a half staged pair, a value of the wrong type in a projected column, and a snapshot that does not parse are each carried as `Unreadable` on the row, and the rows around it are intact. The version is asked before any other projected column is read, so a newer build's row that also holds a value this build cannot parse is refused as the version it is. A column of the statement that is missing or NULL where the table says `NOT NULL`, and a statement that returned the wrong number of columns, are thrown, because they would show on every row. A wrong type in a projected integer column is carried because SQLite does not enforce a column's type, so a hand-edited row can hold one and a drifted statement could not.
- **Nothing is defaulted.** A NULL optional column is `None`, never an empty string; `Record::optional_text` and `Record::optional_integer` read NULL as absent and a value of another type as an error, so a mistyped value cannot read as its absence.
- **`LIMIT` is bound from a `u32`**, which is never negative; a negative value would read as "no limit".

Rejected:
- **A second statement for the rows with no projection.** It needs a parameter list that grows with the rows, and leaves a window between the two statements.
- **Creating the ledger on a read** so that an absent one reads as empty. `state list` against a database that was never initialized would then write to it, and an account that may only read could not run it.
- **Throwing a row's unreadable value.** One hand-edited row would hide every entry above it.


<a id="dec-2950-13"></a>

**DEC-2950.13. The SQLite apply lock is a row backed by an operating-system lock on a sidecar file, and the environment identifier is a one-row table (#2950).** The statements are in `crates/pbps-sqlite/src/state/lock.rs` and `identity.rs`; the table shapes follow DEC-2950.11.

- **Why a row, and why a proof beside it.** The lock on the other engines is a row because a dead holder must leave something behind (decision 285). On this engine a transaction cut short is rolled back by SQLite itself (measured: a process aborted before its commit leaves neither its DDL nor its ledger row, the file opens at once and `integrity_check` is `ok`, in both journal modes), so the row of a dead holder guards nothing and only costs a `pbps unlock`. SQLite's own write lock cannot be the whole lock: the CLI takes the lock before its reads and long before the apply's transaction, and records a failed attempt after the rollback, still under the lock. So the row stays, and `lock` also takes an exclusive operating-system lock on a file beside the database, held in a guard for the command. A later `lock` that finds the row tries that lock without blocking: it cannot, so the holder is alive and the run is refused naming the holder; it can, so the holder is gone, and its row is cleared and replaced by this run's, which the result reports.
- **The guard.** `lock` returns `Taken { guard, cleared }`. The guard owns the file handle, releases on drop and when the process ends, and `release(c, guard)` deletes the run's own row and then lets go. The wiring keeps the guard in the connection of the command that took the lock; no trait changes here and there is no global state.
- **Order and races.** The file lock is taken first and the row is written second, in one unit: `DELETE ... RETURNING` of a stale row, then `INSERT ... ON CONFLICT DO NOTHING RETURNING token`. At most one run holds the file lock, and a run that does not is refused before it reaches the row, so two runs finding one stale row cannot both clear it and both win (tested with ten rounds of six threads on separate connections, for a free lock and for a stale row; exactly one wins and it is the one that reports the cleared row). The delete is the unit's first statement, a write, so the unit takes the write lock at once and cannot fail on a stale read. A run that takes the file lock and then fails or loses releases it. The row is deleted before the file lock is released and carries a random token, so a run never deletes another's row.
- **Without a proof, the row alone.** Where the sidecar cannot be opened or created, where the system reports the lock unsupported or fails otherwise, and for a database with no file (in memory or private), the row alone holds and only `unlock` clears it: never two holders. The row records which it was (`proof` is `file` or `row`), so a run that can take the file lock never clears a row whose holder could not, and a run that cannot never clears a row whose holder could; the refusal says which, so a message can say why a stale row was not cleared.
- **The sidecar** is `<database>-pbps-lock`, which cannot meet SQLite's `-journal`, `-wal` or `-shm`. It is empty and is never deleted: deleting a locked file and making it again leaves two files and two holders on Unix, and no rule that deletes it only when free is safe against a run opening it at that moment. The name is resolved from the connection's own file name (`pragma_database_list`), which SQLite makes absolute with symbolic links followed (measured: a link to the file and a path through a linked directory both report the real path), so two spellings of one file meet on one sidecar. The path is also made canonical by this tool, for the platforms where SQLite does not follow links (not measured: no such platform was at hand; on Linux SQLite's own answer is already canonical). Two hard links to one file are two paths to everything and do not meet, so the row records which sidecar its holder locked (`sidecar`, the path's bytes in hexadecimal), and a run clears a stale row only when that is the sidecar it holds itself; a row taken through another path is refused and left for `unlock`, alive or gone, because the lock this run took says nothing about that holder (tested with a hard link). `unlock` clears the row whoever holds it, needs no file lock, and does not touch the sidecar.
- **Measured, and kept in the suite.** `a_killed_holders_lock_is_released_and_its_row_is_cleared` starts a helper process that takes the lock and reports, kills it (not a clean exit) and takes the lock; it is a plain test that runs on every platform CI runs unit tests on, which is Linux and Windows. It was run on Linux here. macOS is documented, not measured. The lock is the standard library's (`File::try_lock`, stable since 1.89, the workspace's `rust-version`), so no dependency was added.
- **A network file system** cannot be detected portably and is not tried. Where the system reports the lock taken, it is believed. A file system that grants the lock to two hosts would clear a live holder's row; that is the risk, it is the file system's own, and a file shared that way is not one SQLite itself supports locking on.
- **The identifier** is one row of `__pbps_environment`, 32 lowercase hexadecimal characters made by SQLite (`randomblob(16)`), written in the same unit as the table's creation and never altered, and read by `environment_identity`. It is not `application_id` or `user_version` (a signed 32-bit number each, and the fields an application already uses for itself, so writing them would overwrite what it put there), and not a column of the state table (`state prune` trims it, and a later column is an `ALTER` with a migration). It follows a byte copy, `VACUUM INTO` and a restore (measured): it names a lineage, not a file. `Ok(None)` means none was written, because there is no ledger or the ledger predates the table; a read never invents one, and the next write that creates the missing table gives the ledger one. A table with no row, or a value that is not an identifier, is damage and an error. The other engines' `cluster_identity` is a `String` that is always there because the server has it; this one is an `Option` because a file may not have one yet.
- **`is_initialized`** still means the state table is there. The lock and identifier tables are made by `ensure_tables` beside it, and a view in either name is refused before anything is made.

Rejected:
- **SQLite's write lock alone for an ordinary apply.** It would leave the window between the drift read and the transaction, and nothing held while a failed attempt is recorded.
- **Deleting the sidecar.** See above.
- **A lease or a timeout on the row.** A live holder's row would be broken by a slow apply.
- **Reading liveness from the process id.** It needs a platform check, a start time against reuse, and is wrong across hosts.
- **A new dependency for the lock or the identifier.**


<a id="dec-2950-14"></a>

**DEC-2950.14. The SQLite ledger is trusted when each table's stored text is the recipe's and nothing else hangs off a ledger table; every write asks, a read does not, and what the text cannot show is a stated limit (#2950).** The check is `crates/pbps-sqlite/src/state/problems.rs`: one query of `main.sqlite_schema` for every entry whose name or `tbl_name` is a ledger name, and the text of each ledger table compared by string equality with `Recipe::stored()`; the shape and the meaning follow DEC-313.1 on PostgreSQL (a known layout compared whole, not a list of dangers).

- **What is a problem**, one line each, naming the object through `Escaped`: a ledger table whose stored text differs (the line says from which character, with a few characters of each side and no second `CREATE`); a name held by a view, an index or another non-table (in the words `ensure_tables` refuses it in); an index or a trigger on a ledger table; a table with a foreign key onto one. Measured on the bundled 3.54.1, each of these is a different string or a different catalog row: a column added by `ALTER TABLE ADD COLUMN` appends `, name type` before the closing parenthesis, `RENAME COLUMN` and `DROP COLUMN` rewrite the text in place, `RENAME TO` quotes the new name, `WITHOUT ROWID`, `STRICT` and a virtual table (`sqlite_schema.type` is `table` for it; the text begins `CREATE VIRTUAL TABLE`) each change it, and a name in another case changes it too. Shadow tables of a virtual table have other names and are not ledger names.
- **The stored text is stable.** Measured on 3.54.1 and on an installed 3.46.1 with identical results: the library stores `CREATE TABLE ` and then the statement from the name on, whatever case or spacing the keywords had, with no `IF NOT EXISTS` and no `main.`; a quoted name keeps its quotes and a comment before the name is dropped. A library whose version differs from both was not measured; a ledger made by one that stored the text otherwise would be reported as different, in the safe direction, and the remedy names the way out.
- **Checked beyond the text: a foreign key onto a ledger table.** Measured with foreign keys on, `DELETE` from the state table (the prune) deleted the rows of a child declared `ON DELETE CASCADE` and failed with a constraint error for one declared without an action. The ledger's text shows neither, so the check asks `PRAGMA main.foreign_key_list` for every table of `main`, one statement each, and not the table-valued `pragma_foreign_key_list` in a `SELECT`: a `FROM` name is an ordinary table first, and measured, an application table of that name in `main`, in `temp` or in an attached file made the table-valued form fail with `is not a function`, which would have refused a genuine ledger for an unrelated table (a test for each place). No object found, of any kind or in any schema, changes what the statement returns. The lock's file name is asked the same way, by `PRAGMA database_list` through the driver, because a table named `pragma_database_list` answered the table-valued form with its own rows (measured: a path of its choosing). Measured on 3.54.1 and 3.46.1, the pragma does not load a virtual table's module: a table of a module the library lacks (`pragma table_info` fails on it with `no such module`) answers with no keys, so the question cannot turn into an error on an application's file (a test with such a table).
- **Stated as limits, measured.** A table in `temp` is another schema: the statements are `main.`-qualified, so a `temp` table of a ledger name shadows nothing and the write lands in `main` (a test). A `TEMP` trigger on a ledger table exists only on the connection that made it, which is this tool's own, so it is not looked for. A trigger on another table that writes the ledger runs only when that table is written, which no ledger function does; SQLite refuses a qualified name in a trigger body, so it reaches `main` only by an unqualified one. A `writable_schema` edit that leaves the text as the recipe's is not seen; one that changes it is (a test). The rows are data and not shape and the check does not read them: the lock's `proof` and `token` (the table's `CHECK` bounds `proof`), the identifier (`environment_identity` already refuses a damaged one) and `sqlite_sequence`, whose reset to 0 let a new row take the id of a deleted newest one (measured: 3, deleted, then 3 again).
- **Absent, partial and unreadable are three answers.** No ledger, or a state table with no lock or identifier table, is an empty list: the next write makes what is missing (DEC-2950.13), and a missing table is no difference. An unreadable catalog, a busy database included, is an error and never an empty list (a test holds the file with an exclusive lock in the delete journal mode). The check reads and writes nothing and runs under `busy::waiting`, which puts the caller's wait back.
- **Every write asks; of the reads, only the two one-row ones.** `ensure_tables` asks before it makes a missing table, so `record` and `lock` (which call it) and an untrusted state table with a missing lock table refuse before anything is made beside it; `prune`, `unlock` and `release` ask before their `DELETE`, because a delete fires a trigger and follows a foreign key as an insert does. A read answers as on PostgreSQL, so it costs no second query. What a read does over a user table in a ledger name is in the report of this part. **Two reads do ask**, `environment_identity` and `lock_holder`: each answers from a one-row table, and measured, a user's own table of that name with the ledger's column names answered in its place (a 32-character hexadecimal value was returned as the identity, a row as the holder). The identity is what an environment is known by, so a wrong one is not seen by looking at it. The reads of the state table stay ungated, as on the other engines: `state list` and a diagnosis must be able to show an untrusted ledger's rows.
- **Measured: what a write did over such a table before the check.** With the three tables' check absent, `ensure_tables` returned `Ok` for a user table of a ledger name (it is a table, so it was "there"); `unlock` deleted every row of a user table in the lock's name; `record` inserted into a user table in the state table's name when the columns agreed and failed on the first missing column otherwise; `lock` reported a holder from the rows of a user table with the lock's column names. Each is refused now, with the table and the rest of the ledger untouched (tests for each of the three names, with the other two tables genuine and with nothing else present).
- **The message** says what was found, that this tool will not write to the tables, and the remedy of the other engines: restore them if this tool made them and they were changed by hand, otherwise rename or drop them and let this tool create its own; dropping the state table deletes the history, so the file is kept first. There is no account to grant to or revoke from, because one account owns the file.
- **The unit that makes the ledger takes the write lock first.** The check stands between the probe that finds a table missing and the unit that makes it, and it widened a window the unit already had: outside a transaction a savepoint takes the write lock only at its first write, and `CREATE TABLE IF NOT EXISTS` over a table another run has just made writes nothing, so the unit then held a read lock when its seed asked for the write lock, and with another run writing the engine refused at once, not after the wait (measured: six runs taking the lock on a new file gave "busy" in about one attempt in a hundred with the check, none in 1,200 without it, none in 1,200 after this). Outside a transaction the unit is therefore `BEGIN IMMEDIATE` ... `COMMIT`, which waits for the lock like any statement; inside an apply's transaction it stays a savepoint, as DEC-2950.11 has it, and commits nothing the caller has not. The lock's own write unit is the same function.

Rejected:
- **Comparing the columns the pragmas report.** A `CHECK` left out or a `WITHOUT ROWID` leaves them identical (a test); the stored text is what the recipe was built to be compared with.
- **A list of dangers** (triggers, indexes, views). It is the open set DEC-313.1 refuses to maintain; the text and the catalog rows under a ledger name are closed.
- **Reading `temp` as well.** Only the connection that made a `temp` object can see it, and the connection is this tool's.
- **Checking the rows** (`proof`, `token`, the identifier, the sequence). They are data and the tables' own `CHECK`s bound the ones that can be bounded; a check of them is the record problem DEC-313.1 leaves to the trust model.


<a id="dec-2988-1"></a>

**DEC-2988.1. The ledger flow that is the same on every engine is written once, in `pbps-db`; an engine supplies whole statements and its codes as one `LedgerSpec`, and the steps that are its own are hooks (#2988).** `pbps_pg::state` and `pbps_mssql::state` held two copies of the reads, the timeline, the writes and the lock, kept in step by comments in one that pointed at the other for the reasons, and a third engine was about to add a third copy. The copies differed in the statement sent, in a few codes, and in whether a tolerated failure needs a savepoint.

- **The flow lives in `pbps_db::ledger::flow`, beside the ledger's types.** It needs `Conn`, `Row`, `Param` and `LedgerError`, which `pbps-db` owns. `pbps-dialect` has no connection, and `pbps-db` depends on it, not the reverse. `pbps-db` still holds no engine SQL: every statement is text in its engine's crate and reaches the flow as a value.
- **A statement is the engine's whole text.** The engines differ in shape, not in spelling: `TOP (n)` goes before the column list and `LIMIT n` after the ordering, `OUTPUT INSERTED.id` before `VALUES` and `RETURNING id` after it, and `ONLY` exists on one of them. A whole text stays reviewable beside the measurement that explains it, and a rule such as "no statement interpolates a value" still reads a statement and not the pieces of one. A statement whose length depends on a count is a function of that count.
- **What differs by a value is a field of the spec, not a branch on the engine.** These are the code for a missing table, how a row limit is bound, the session-lookup text, and the savepoint. An engine on which a failed statement aborts the transaction supplies the savepoint's statements and the code for "no transaction"; another supplies none, and the same guard then sends nothing. The flow never asks which engine it runs on.
- **The spec lists its own statements.** `LedgerSpec::statements` names every field, so a statement added to the spec does not compile until it is listed, and each engine's statement tests read that list: every statement names its qualified table and binds every value.
- **The steps the flow calls and does not contain are three hooks:** `ensure_tables` (creation, its race, the trust or misspelling check, the migration), `refuse_untrusted` (asked before the deletes of `prune` and `unlock`) and `timeline_columns_present`. They are a small trait beside the spec and arrive with the flow that calls them; the reads need none.
- **The engines keep their public functions.** `pbps_pg::state::latest(conn)` and the like stay, as one call into the flow with the engine's spec, with the engine's measured reasons in their comments. No caller and no live test changes; both live suites passing unchanged is the acceptance of each step.
- **The stop point of #2988 is recorded as not met.** Measured before any code, the flow that is the same is about a third of PostgreSQL's module and somewhat over half of SQL Server's, so neither module ends "well under half". The larger part of each is that engine's own safety work. The maintainer chose to go ahead: a fix to the flow is then made once, and a new engine writes no flow, only its statements, its codes and its own hazards.

Superseded by DEC-3406.3 (#3406): there are two hooks, `ensure_tables` without a migration and `refuse_untrusted`; `timeline_columns_present` is gone.

Rejected:
- **Statements built from fragments** (a table, a placeholder style, a timestamp rendering, a limit clause). It removes more lines and puts each engine's grammar in `pbps-db`; an engine with neither `RETURNING` nor `OUTPUT` would then need a change to the builder and to the flow.
- **Default ledger methods on the `Engine` trait.** The trait would then own the flow and every engine's spec would have to be reachable through it; a free function that takes the spec leaves the trait as it is.
- **The flow in `pbps-dialect`.** It has no connection.
- **A trait with one method per statement.** Plain data can be listed and tested as data; methods cannot be enumerated, so the statement tests would go back to hand-kept lists.

<a id="dec-3073-1"></a>

**DEC-3073.1. A state snapshot records the engine it was recorded on, and a reader refuses another engine's (#3073).** A saved plan has always carried its dialect, and `apply --plan` refuses a plan of another engine by name. A snapshot carried none, so `plan --base` with a snapshot file from another engine was loaded and compared: the user was told that every table had disappeared from the declarations, when the mistake was the file.

- **The field is optional and written by the stamp.** `StateSnapshot::dialect` is the engine's name as the saved plan spells it. `StateSnapshot::new`, `stamp` and `recording_data_work` take it as an argument, so a path that records a snapshot without saying the engine does not compile. A snapshot written before the field has none and is accepted as before.
- **A snapshot file is checked against the project.** `plan --base` refuses a present, different name with both names, after the version and the build are checked (the order `apply --plan` uses) and before the identities are validated, the identity files are written or anything is compared.
- **A ledger row is checked against its database.** A row in a database's own ledger that names another engine cannot be written by this tool. It is read as malformed, through the reader that every read which decodes a row already uses, so nothing that compares or plans from a row takes such a one. The SQL Server resolver's capture does not decode the row: it carries the stored text as a seal, to tell whether the ledger moved between two captures, and checks the engine no more than it checks the version or the build. Planning reads the ledger separately, through the reader.
- **The engine says its name.** `Engine::dialect` and `LedgerSpec::dialect` give the name where only a connection is in hand. One test pins that each equals its `Dialect::name`, and that no two engines share one.
- **The fingerprint moves and the number does not** (DEC-2412.3). The snapshot is not part of the published schema set, so nothing under `schemas/` changes.

Rejected:
- **Requiring the field from now on.** A snapshot without it is every snapshot written so far, and the hand-written ones in tests and documents. Refusing them buys nothing the build fingerprint does not already refuse.
- **Setting the field where each snapshot is recorded.** One forgotten site writes a snapshot that every reader accepts on any engine; an argument cannot be forgotten.
- **A new kind of unreadable entry for the ledger row.** It would be one more arm in every place that reports an unreadable entry, for a case that is corruption and is already reported as such.

<a id="dec-3096-2"></a>

**DEC-3096.2. `apply` asks whether the database has a ledger before it takes the lock, and refuses there when it has none (#3096).** Taking the lock creates the ledger's tables. An apply used to ask for the latest entry only after that. On a database whose ledger had been dropped, as an ORM's push or migrate drops the tables it does not know, the apply found the tables the lock had just made, empty, refused as "a ledger but no entries", and left them behind. Measured on SQLite, PostgreSQL 18 and SQL Server 17: afterwards `status` said "the ledger exists but has no entries", a state the refused apply had made.

- **The question is the one every ledger read already asks:** whether the state table answers (`is_initialized`). It is asked right after connecting, before any other check of the connection, because the lock is the first statement that can write.
- **The refusal says what the evidence shows, and no more.** Every plan `apply` accepts was made against a state a ledger recorded (its origin is a database). So a target with no ledger has lost it since, or is not the database the plan was made against. The message names both, quotes the plan's baseline, says that nothing was changed, and gives the two ways on: restore the database, or check it with `pbps diff` and start the history again with `pbps baseline`.
- **Only the state table decides.** A database that lost only its lock table still applies, and the lock creates it as on first use. Nothing recorded is lost there.
- **The same for every engine.** The check sits in the apply service, not in an engine: all three create the ledger's tables in the lock.
- **`snapshot` without `--force` asks the same question first.** Its refusal of a database with no recorded state had the same effect. With `--force` it records the first state, so it takes the lock and makes the ledger as before. The other commands that take the lock create the ledger on purpose (`bootstrap`, `baseline`) or already ask first (`state record-data-work`). `state prune` and `unlock` create nothing.

Rejected:
- **Asking under the lock, as before, and dropping the tables the lock made.** The refusal would then delete tables, and a concurrent bootstrap's tables look the same.
- **A lock that does not create the tables.** `bootstrap` and `baseline` take the lock on a database with no ledger and need it to create them.
- **Telling the two causes apart.** Nothing in the target says which happened, and nothing outside it is kept (#3096 decided against new storage).

<a id="dec-3096-3"></a>

**DEC-3096.3. A database with no ledger that holds declared objects is named both ways by `status`, `doctor`, `plan` and `verify` (#3096).** Each said "pbps has never recorded a state here" of any database without `__pbps_state`. That is true of a new one, and wrong for one whose ledger an ORM's push or migrate dropped. The first way on each gave, `baseline`, then started the history again at entry #1 without a word about what was lost.

- **The evidence is the one `bootstrap` already reads:** `managed_state_full` over the declared scope, then the names its refusal lists (`occupied_names`, split out of `refuse_nonempty_bootstrap`). So a database bootstrap would refuse is never called new.
- **A declaration the identity file does not name yet counts by its declared name.** The managed read scopes by identity, so a new declaration, or a project with no identity file, is outside it. A database holding such an object under the declared name is not new either, including one the catalog cannot read or express, which the read lists as left out. `plan` never meets one here: it refuses an identity file that does not name a declaration before it asks. Tables and types count this way. A role counts only where the engine keeps it in the database (SQL Server), since a PostgreSQL role belongs to the cluster.
- **Otherwise the text names both possibilities and both ways on.** It says the database holds N of the declared objects, and lists up to five of them. It says either pbps never managed it or its ledger was removed. It says to restore the database from a backup to keep its history, or that `baseline` adopts it and starts the history again at entry #1. `plan` no longer suggests `bootstrap` there, which would refuse.
- **Only a database with no ledger pays for the read.** `status` and `verify` load the declarations only then. `doctor` reuses the ones it already loaded, with each routine's argument types spelled as the engine spells them, as `load` spells them for the other three; otherwise a held routine declared with an alias would read as absent.
- **An unanswered question is not an empty database.** When the declarations do not load or the catalog cannot be read, the text says that whether the database holds declared objects could not be read, and why.
- **The read ignores the project's `unmanaged:` policy.** The question is about declared objects, and `unmanaged: error` would turn it into an unreadable answer. `verify` reads the same way and applies the policy afterwards.
- **The JSON identifiers stay** (`uninitialized`, `state.uninitialized`). The state is the same, no ledger; the text says what the database holds, and `apply` refuses either way (DEC-3096.2).

Rejected:
- **A separate identifier for "no ledger, objects present".** It would let automation tell the two apart, but it is a new value every consumer has to learn, for a state no command proceeds on.
- **Keeping today's wording when the declarations cannot be loaded.** That would call a database whose ledger was removed new whenever a declaration is broken.

<a id="dec-3377-1"></a>

**DEC-3377.1. A staged checkpoint records where each managed type stands, and the type-comment guard reads under that map (#3377).** (#2729, PR B3.) A rebuilt domain stands at a temporary name from its creation to its rename, and a guard that took the plan's final names looked for it at an address the catalog did not hold, so it skipped a comparison it owed.
- **The record is the snapshot's `ids.types`**, uid to qualified name, temporary names included. It is the identity map a checkpoint already persists, so no format number moves; what changes is what it holds.
- **It starts at the plan's base** (`before_changes` of the plan's identities) on a fresh run, and at the persisted checkpoint's own map on a `--resume`. It does not start at the final names.
- **It advances incrementally.** Only a statement that moves a type changes it: a `declared_type` that creates, swaps, renames or drops, and then only that uid; one that certifies a type where it already stands (a label added or renamed, an in-place alter) copies nothing; the map before the statement is kept for the statement's own guard. A plan of N statements does O(N) map work. The per-statement replay of every earlier statement is gone, and so is the clone of the plan's changes and identities per checkpoint: a statement's view borrows them and copies only to edit the endpoints of a rename it carries out.
- **One map serves the checkpoint's catalog read, the comment comparison and `live_ids.types`.** The statement's guard borrows the apply's map rather than copying it, so a statement that moves no type copies nothing.
- **The old type is held beside its replacement.** The map gives one address per uid, so between a rebuild's replacement and the swap's drop of the old type it names the replacement. The declared-type pin check (`check_definitions`) holds the old type, still standing under its own name, to what the statements before the replacement left of it (its approved definition, `pin.before`, if none ran: a label renamed first is held as renamed) as well, until the drop. The replacement is the first statement of the uid *at its temporary address*, whatever ran on the uid before it; the swap's drop is the second. The read and its checksum hold the replacement; the old type's own comment is not carried by the swap and is not compared. An enum (a label added by hand) and a domain (a check added) are held alike.
- **A resume reads the checked cut alone.** The checkpoints to come are measured against the checkpoint's own schema, so the resume builds no watch projection and reads no rows for one; its permission and limitation checks run over the same read.
- **The plan's type-comment summary is built once for the apply** and shared by every checkpoint's guard; only the addresses and the reads change from one to the next.
- **Every rebuild emitter certifies its temporary type.** A rebuilt enum's or domain's replacement is certified at its temporary name by the statement that creates it and by the swap's drop and rename, so a checkpoint between them records where the replacement stands. The checkpoint records the replacement for the uid, so the old type's name no longer resolves there: a saved plan's pin requirement does not read it as an external type while that rebuild is under way (`pinned_managed`). The managed kinds are enum and domain; the other emitters' type statements (create, drop, rename, add or rename a label, alter a domain) certify as before.
- **A resume** takes the persisted checkpoint, not a fresh read, as the earlier read of the checkpoints to come. The fresh read is first held to it **whole**: `state_checksum`, which keeps every comment (table, column, index and constraint, type, domain check), over the same scoped read and the checkpoint's identities, not `drift_checksum`, which strips them. No statement of the plan ran between the two reads, so nothing is exempt, and a comment set by hand to the text a statement still to run is to write is a difference like any other. A difference refuses the resume before any statement runs, so the checkpoint does not advance, and names what differs: the two checksums, and each comment that differs (`Schema::comment_differences`). What `state_checksum` leaves out is what no read holds steadily or the project does not manage: a standalone sequence's counter and text search objects without an identity, as for the drift check.
- **An address the map says the plan touched and the read does not hold is an error**, not a skip.
- **The type definition guard is not read through this map.** It is name-based (the replacement may stand at its temporary name under any definition, DEC-1635.7) and does not compare a comment; feeding it the map would make every checkpoint look like a rename of the rebuilt domain.

Rejected:
- **A second persisted field for the addresses.** The identity map already is that record.
- **Replaying the statements so far at each checkpoint.** It gives the same map at O(N) a checkpoint and keeps no state a resume can trust.

<a id="dec-3406-3"></a>

**DEC-3406.3. Nothing migrates `__pbps_state`; a table without the projected columns is refused by the statements that need them, with no claim about who made it, and no server engine reads `state_json` for the timeline (#3406).** DEC-3406.1 applied to the ledger table: the `ALTER TABLE` that added the five columns of DECISIONS 435, the query for a table without them, the second query that read an old row's `state_json`, and the shape hook that chose between them are deleted.

- **No category for an earlier build's ledger.** Whether a table without the five columns was made by an earlier build, by another tool or by hand cannot be told from the table. It is a state table of another shape, refused where its shape matters, and no message says who made it.
- **PostgreSQL: a recipe difference.** Each projected column is a fact of the recipe (DEC-313.1). The check before every write refuses the table as it refuses any that is not the recipe, and lists each missing column; `doctor` lists the same lines. The refusal's remedy covers the case in its own words: tables another build of pbps made are saved, dropped and created again like anyone else's.
- **SQL Server: asked at the lock, and before the deletes.** That engine has no recipe check. `lock` asks one statement that names the five columns and nothing else (`PROBE_PROJECTED`) and refuses on Msg 207. The lock is the first write of every command that changes the database, so an apply stops before it runs a statement. `prune` and `unlock`, whose deletes name none of the columns, ask the same, so no command writes to a table `doctor` reports. `doctor` reports it through the same function (`pbps_mssql::state::ledger_problems`), the one ledger difference it looks for on that engine. A table that answers Msg 207 is asked its spelling before it is called a state table: in a case-insensitive database the name resolves to a project's own `dbo.__PBPS_STATE` (#894), which gets the spelling's refusal (rename the table, or use another database) from `lock`, and from `doctor` as a check that was not made; it is never reported as a ledger to drop. The second statement is asked only after Msg 207. A denial of the question (Msg 229, 230) counts as "the columns are there". Measured on the pinned SQL Server and on PostgreSQL 18.6: a statement's names are resolved before its permissions are checked, so a table without the columns answers 207 and 42703 even to a principal that holds nothing on it.
- **Never asked inside the apply's transaction.** `record` runs inside `SET XACT_ABORT ON; BEGIN TRANSACTION`, where a failed statement, a denial read as an answer included, rolls the transaction back and leaves the next statement running outside it. So SQL Server's `ensure_tables` asks nothing about a table that is there, and `record`'s insert, which names the columns, is what meets a table that lost them after the lock.
- **One sentence where a statement names the columns** (`pbps_db::ledger::state_lacks_projected_columns`): the timeline's read on both engines, and SQL Server's insert. It names the table and the columns, says the table was left as it was found, and points to `doctor`. It does not tell the user to drop anything. The engine's code is the same for every column (SQL Server 207, PostgreSQL 42703, `LedgerSpec::missing_column`), so after such a failure the flow asks for the five columns by themselves (`LedgerSpec::probe_projected`) and says the sentence only when they are what is missing; a table that lost another column keeps the engine's error. Nothing is asked on the ordinary path.
- **A read that names none of the columns is not refused.** `is_initialized`, `latest`, `entry` and `history` answer as on any ledger, and the presence probe names only `id`: a principal granted the snapshot's columns alone still reads one entry. `plan` and `status` are therefore not refused for the table's shape. An earlier build's rows are refused by the state reader's version check (DEC-3406.1), and a table with no row is refused at the first write.
- **A row with no `state_version`** in a table that has the columns is carried in the timeline of both server engines as `UnsupportedVersion`, like a row at a version this build does not read (DECISIONS 218). Its `state_json` is not asked for. SQLite reads that row from its own `state_json`, as before (DEC-2950.12).
- **`Unreadable::Denied` is gone**, with `state.entry-denied` and the `denied` kind of `state list`: only the deleted query could produce them. A principal denied `state_json` still lists the timeline, which never asks for it.

SQLite's ledger was created with the columns and never had the migration.

Rejected:
- **One refusal by name, "a ledger this build cannot read", made at the presence probe.** This entry's first form. The probe had to name the five columns, a principal denied them then needed a second question, a create answered by "absent" needed a third, and the remedy told the user to drop a table whose origin the probe could not know.
- **A shape probe before each command.** It is a second query on the path every `plan` and `apply` takes, for a table only a development build made.
- **Reading an old table's rows as unreadable entries.** A write would still need the columns, so `state list` would show a history that no command can add to.
- **The catalog for the shape** (`COL_LENGTH`, `sys.columns`). They answer nothing for a table the login may not see, which would read as columns that are missing.
- **The shape question in SQL Server's `ensure_tables`.** It would run inside the apply's transaction: a denial there rolls the apply back, and the insert that follows would record a state for it.
