# `pull` and the catalog read

Reading a database into declarations: what is read, what is omitted, and how
omissions are reported. Part of the [decision record](../DECISIONS.md), which
says how to add an entry here.

<a id="decision-13"></a>

13. **Normalization targets what the catalog stores**, not what the user wrote
    (`numeric`→`decimal`, `float(24)`→`real`, `varchar`→`varchar(1)`);
    introspection reads the stored form back, and any gap is a phantom diff.

<a id="decision-14"></a>

14. **`pull` never drops what it cannot express** (computed columns, UDTs,
    indexes whose physical kind the model has no place for — clustered,
    columnstore, XML, spatial, hash — unmanageable modules): each becomes a warning or an
    inventory entry, and a table with no expressible columns is left out whole.
    The round-trip `load(render(pulled)) == pulled` is pinned by
    `pbps-cli/tests/pull_roundtrip.rs`, for modules as well as tables.

<a id="decision-17"></a>

17. **`pull` inventories what it cannot manage.** Everything it finds and
    cannot express is listed with the reason (ADR-0002); that is separate from
    `warnings`, which are defects in the pull itself.

<a id="decision-60"></a>

60. **The catalog reports what the model cannot hold; it never folds it.** A
    `DENY` is not "no grant", a column-level `SELECT` is not a table-level one,
    and `WITH GRANT OPTION` is not a plain grant. Each becomes a `pull` warning
    naming the role and the target, and a plain grant is recorded only for the
    last of them (with the warning), because the declaration can express that
    much and the difference is one the next drift check will not be able to see
    — which is said, rather than hidden.

<a id="decision-177"></a>

177. **A name is kept as the database spells it; `trim()` asks whether there
    is one, and nothing more.**
    Measured on SQL Server 2025: `CREATE ROLE [ app_pad ]` stores the padding,
    and so does `[trail ]`. `needs_quotes` refuses any scalar that is not its
    own `trim()`, so `pull` writes such a name back quoted and YAML hands it
    to the loader intact — where `convert_role` trimmed it. A freshly pulled
    project therefore named a role the database does not have while the ids
    file named the one it does, which reads as an ambiguous replacement rather
    than a clean plan, and `init --from` fails its staged round trip. The
    `renamed_from` beside it had the same trim and the worse consequence: it
    names a principal the database *has*, and trimmed it renames one that is
    not there.
    Both keep the scalar now, with `trim()` used only for "is there a name at
    all". Swept: `TableName::from_str` and `ObjectName::from_str` never
    trimmed, so a padded table or module name already round-trips, and `seq`
    renders every element through `scalar`, so `columns: [" c "]` does too.
    **One asymmetry is left, and deliberately.** A foreign key's target is one
    composite scalar — `dbo.region(region_id)`, the column names joined with
    `", "` inside it — so a padded column name there is indistinguishable from
    the separator's own whitespace. The same column survives in `columns:` and
    does not in `references:`. Fixing it is a *format* change, not a stray
    trim: either the separator stops taking a space (which reinterprets every
    file already written) or the composite grows a quoting rule of its own.
    That is a decision, not a bug fix, and it is recorded here rather than
    made in passing.

<a id="decision-178"></a>

178. **177 one crate over, and the sweep that missed it.** `GrantTarget`
    trimmed too — the whole scalar, and again after the `schema::` prefix. I
    swept `pbps-load` for destructive trims and the name types beside it, and
    stopped at the crate boundary; the parser that turns a grant's map key
    into a target lives in `pbps-model`. Measured: `CREATE SCHEMA [ app]`
    keeps its padding, `pull` renders the key as `"schema:: app"` (quoted,
    because the `::` makes `needs_quotes` true whatever else is in it), and
    the reload named a schema the database does not have.
    **It amends 126.** That entry counted "a target with surrounding
    whitespace" as a third spelling of one target, beside `SCHEMA::` and
    `schema::`. The engine says otherwise: `[ app]` and `[app]` are two
    schemas, and `[ dbo].[t]` and `[dbo].[t]` two tables. So they are not two
    spellings to refuse but two targets to keep, and the test that pinned the
    old reading now pins this one. What survives of 126 is its mechanism and
    the case it was really about: the prefix is case-insensitive, two
    spellings of it are one key, and the loader still refuses the second
    rather than letting the map keep whichever came last.
    The cost is a stray space in a hand-written target no longer being caught
    by the duplicate check. It is caught later, as a grant on a securable the
    declarations do not have — which is where a name that does not exist
    belongs, and 126's message would have been the wrong one for it anyway.

<a id="decision-247"></a>

247. **A catalog row of a kind the reader does not know is reported, never
    folded into the nearest kind it does.** `pg_constraint.contype` is an open
    set at the engine's end, and PostgreSQL 18 proved it: every `NOT NULL` now
    has a constraint row of kind `n`. A reader that had parsed the characters it
    knew into an enum and let the rest fall through to "a check" would have
    started reporting one phantom check per `NOT NULL` column on an engine
    upgrade — and the differ would have planned to drop each one. So the kind
    travels as the engine's own character, the assembler matches the kinds it
    holds, and anything else becomes a named limitation carrying the
    constraint's own definition. The cost is a warning on a database using a
    feature pbps does not manage; the alternative is a plan against a phantom.

<a id="decision-248"></a>

248. **A foreign key whose referential action the model cannot spell is left
    out and named, not read back as the nearest action it can.** PostgreSQL has
    `RESTRICT` and `ReferentialAction` does not. The two are close enough to
    tempt: `NO ACTION` and `RESTRICT` both refuse the delete. They are not the
    same — `NO ACTION` is checked at the end of the statement and can be
    deferred, `RESTRICT` fires immediately — so a pull that folded one into the
    other would let a plan replace a key's behaviour while reporting no change
    at all. The key is therefore absent from the pull and present in the
    warnings, which is the shape every other unexpressible fact takes here.

    *Amended by [DEC-1633.1](#dec-1633-1): `ReferentialAction` now has
    `Restrict`, so a `RESTRICT` key is pulled as itself. The rule stands for an
    action character the pull does not know.*

<a id="decision-249"></a>

249. **A foreign key's referenced columns are read out of
    `pg_get_constraintdef`, not resolved with a second catalog join.**
    `confkey` holds attnums on the *referenced* table, which the constrained
    table's attnum map cannot answer for. Resolving them properly means another
    join, and it would put the answer inside the query file — where no test can
    reach it without a server. The definition already spells them and its shape
    is fixed, so the assembler parses it there, in the pure half, and refuses
    the parse when the column count disagrees with `confkey`. A misparse
    becomes a named limitation rather than a foreign key over the wrong
    columns.

<a id="decision-250"></a>

250. **The whole catalog read is one `REPEATABLE READ READ ONLY` transaction,
    and the canonical search path is set inside it.** Five autocommit
    statements are five snapshots. A table dropped between the tables query and
    the columns query comes back as a live table with no columns — which
    assembles cleanly, compares as a table whose every column was deleted, and
    plans accordingly; nothing about it looks like a failure. One snapshot
    makes the five reads unable to disagree about what exists. `READ ONLY` is
    the engine enforcing what a comment would otherwise only promise (measured:
    `cannot execute CREATE TABLE in a read-only transaction`). And the path is
    set with `is_local`, so **ending** the transaction restores it — measured on
    `COMMIT` and on `ROLLBACK` alike. That is the difference between handling
    "a read failed halfway and left the session changed" and making it
    unrepresentable.

<a id="decision-251"></a>

251. **A property of an object the model cannot hold means the object is left
    out; a fact about the rows already there means it is carried.** Both are
    named either way, and the line decides which way the resulting plan is
    wrong. `RESTRICT`, `DEFERRABLE`, a `gin` index: carried, each compares
    equal to an object that behaves differently, so a plan reports no change
    while the behaviour stays wrong — the failure this tool exists to prevent.
    Left out, the plan tries to create something that is already there and
    fails on apply, loudly, with the warning saying why. `NOT VALID` is the
    other kind: the constraint itself is exactly what the model says, and what
    recreating it changes is which rows get checked. Carried and named, that is
    a plan that may fail on apply rather than one that lies.

    *Amended by [DEC-1633.1](#dec-1633-1): `RESTRICT` is no longer such a
    property. The model holds it, so its key is carried.*

<a id="decision-252"></a>

252. **A foreign key's referenced columns are resolved against the referenced
    table's own columns, which the pull already has. Supersedes 249.** That
    entry chose to parse them out of `pg_get_constraintdef`, on the grounds that
    `confkey` names attnums on the *other* table and a second catalog join would
    put the answer where no test can reach it. The parse is wrong on a legal
    name: `FOREIGN KEY (x, y) REFERENCES q(x, "a)b")` stops at the `)` inside
    the quoted identifier, produces two items, passes its own count check
    against `confkey`, and records the column `"a`. The count check was the
    guard, and it agreed with the wrong answer. What 249 missed is that the
    columns of every table in the pull are already in the assembler: no parse,
    no second query, and an attnum with nothing behind it is the same named
    limitation as everywhere else.

<a id="decision-253"></a>

253. **A pull inside the caller's own transaction is refused, not
    accommodated.** PostgreSQL does not nest transactions: inside an open one a
    plain `BEGIN` is a warning, so the `COMMIT` that ends a successful read
    would commit whatever the caller had written, while the `REPEATABLE READ
    READ ONLY` snapshot 250 exists for was never established. A savepoint would
    give back the framing but not the meaning — a read inside somebody's
    transaction answers from their uncommitted writes, which is not what "what
    the database looks like" is. So the pull asks first and refuses.

    The asking is a `SET LOCAL` on a custom GUC, read back in a second
    statement: a local setting outlives its own statement only inside a
    transaction block. Every cheaper question was measured and reads the same in
    both states **through this driver** — `xact_start = query_start` and
    `transaction_timestamp() = statement_timestamp()` are both false even
    outside a transaction, because the extended query protocol opens the
    implicit transaction before the statement's own clock starts. Measured with
    `psql`, which speaks the simple protocol, both looked like reliable
    detectors.

<a id="decision-254"></a>

254. **The pull's canonical scope pins how values print, not only how names
    do.** 250 set `search_path` empty so that a rendered name does not depend on
    the reader's session. The expressions this pull carries are carried verbatim
    (ADR-0013 §4), and the same argument applies to every setting the deparser
    consults: measured on 18.6, `quote_all_identifiers` turns `id > 0` into
    `"id" > 0`, `DateStyle` turns `'2020-01-02'::date` into `'02.01.2020'::date`,
    `TimeZone` moves a `timestamptz` default to another wall clock,
    `IntervalStyle` turns `'1 day 02:00:00'` into `'1 2:00:00'`, and
    `bytea_output` turns `'\x0102'` into `'\\001\\002'`. Two operators with
    different sessions would otherwise see drift on an unchanged database, and a
    plan would rebuild every constraint and index it touched.

    `extra_float_digits` is pinned on the same argument without a case that
    demonstrated it. `lc_monetary` is deliberately **not**: it belongs to the
    same class, and `SET` fails outright on a locale the server does not have,
    which would turn a readable database into an unreadable one for a difference
    nobody has yet shown.

*Amended by [DEC-1916.1](session.md#dec-1916-1): `TimeZone` is the target's
own zone, not UTC. It is still fixed for a target, which is what keeps two
pulls of one database agreeing.*

<a id="decision-255"></a>

255. **A name is round-tripped through the declaration format, not checked
    against a rule.** `TableName` is written `schema.name` and read back by
    splitting on every `.`; `ColumnRef` the same with three parts. PostgreSQL
    will hand out a schema called `"a.b"`, and then a pull that succeeded
    produces a schema whose own file does not load — or worse, one where
    `a.b` + `t` and `a` + `b.t` write to the same key. The pull performs the
    round trip on every table name and every column name it is about to record,
    and a name that does not survive takes its whole table out with a warning.

    Performing it rather than validating against a list of forbidden characters:
    the format is what decides, the format changes, and a rule written here
    would be a second opinion that can fall out of step with it. The whole table
    goes, not the offending column, because a table missing one column is a
    table a plan would add it to.

<a id="decision-256"></a>

256. **The foreign keys are assembled in a second pass, after everything that
    could take their uniqueness away.** A foreign key is legal only against a
    unique index on the referenced table, and `conindid` says which one. That
    index may not reach the pull — its key constraint carries an `INCLUDE`
    payload, or is `NULLS NOT DISTINCT`, or is deferrable, or any of the other
    reasons 251 leaves an object out — and a key recorded against it describes a
    schema that cannot be built: adding the key back fails for want of a
    uniqueness nothing mentions.

    Whether it survived is not knowable from the constraint's own row, only from
    what the constraint and index arms did, so the arms report it: they return
    whether they recorded the object, and the foreign keys run afterwards
    against the set that did. Asking the arms rather than re-deriving the
    predicates, because a second copy of "which indexes this file refuses" is a
    second opinion that can fall out of step with the first.

    This is the third time in this file that a decision was reachable through a
    map built before the decision was made — 252's `confkey`, round 8's refused
    table, and this. The shape is in PITFALLS.

<a id="decision-257"></a>

257. **The pull's own SQL carries no backslash escape.** 254 pins the settings
    that decide how the engine *prints* an answer. This is the other direction:
    `standard_conforming_strings` decides how the engine *reads* the query's own
    string literals, and with it off a backslash in an ordinary literal is
    consumed — measured, with a warning nothing here reads. `'pg\_%'` becomes
    the pattern `pg_%`, its `_` becomes a wildcard, and a project's schema
    called `pga` disappears from the pull, which is a plan that creates tables
    that are already there.

    The setting is now pinned in the canonical scope, and no query depends on
    that having worked: the schema filter is `left(nspname, 3) <> 'pg_'`, and a
    test asserts that no query contains a backslash at all. A filter with no
    escape in it cannot be read two ways, which is worth more than a filter that
    is correct as long as a `SET` succeeded.

<a id="decision-258"></a>

258. **The declaration round trip asks for the same value, not for a value.**
    255 made the pull perform the round trip rather than reason about it, and
    the first version of it for a column's type asked the wrong question: does
    the spelling parse. Measured, `bit(3)` is a legal type this catalogue does
    not hold, so it is stored opaque — the base `bit(3)` with no arguments — and
    it writes out as `bit(3)` and parses back as the base `bit` with the
    argument `3`. That parses, and it is a different type: a schema written and
    reloaded is not the schema that was pulled, and wherever equality falls back
    to the raw spelling it is a difference no plan can act on.

    The check is now `render, parse, compare equal`, and it is asked of the
    value the column will actually be recorded with — one function decides that
    value for both the guard and the construction, because a check on something
    *like* what is stored is a check on nothing.

<a id="decision-305"></a>

305. **Extension-owned objects are left out of the pull silently, and that is
    not the "absent, empty and unreadable" failure.** `CREATE EXTENSION …
    SCHEMA app` puts an extension's functions and views in a project's schema.
    A reader without the `pg_depend deptype = 'e'` filter reports every one of
    them as an undeclared module, and the next plan offers to drop objects
    whose declaration lives in a `.sql` file the extension owns and this
    project does not have.

    Not reported as a limitation, unlike a materialized view: a limitation is
    something the *model* cannot hold, and these are somebody else's objects.
    `DROP EXTENSION` is how one goes away. Reporting them would put a line per
    extension object in front of every reader, which is how a report stops
    being read.

    **Amended: the limitation reader is a reader.** The filter was on the
    module queries and not on the unheld-module query, so an extension's
    materialized view or aggregate in a project schema came back as a
    limitation — which is worse than noise, because `managed_limitations`
    refuses every command for a limitation whose name is in the managed set. A
    rule the ordinary reader applies and the reader beside it does not is a
    rule with a hole in it, and the hole is on the path that refuses.

    **Amended again: the table readers are readers too** (issue #201). The
    filter reached the module queries and the unheld-module query and stopped
    there, so `CREATE EXTENSION … SCHEMA app` and `ALTER EXTENSION … ADD TABLE`
    — measured, both put an extension's table in a project's schema — left it
    pulled as an ordinary undeclared table. Under `unmanaged: error` the next
    command refuses a database nothing is wrong with, and no declaration can
    claim it back: its definition lives in the extension's own `.sql` file. The
    filter is now on the ordinary table reader, on the limitation reader beside
    it, and on the predicate that decides which relation a trigger is read
    with — a user's trigger on an extension's table is the user's, and it is
    named as unheld rather than pulled naming a table the schema does not have.
    The grants reader is deliberately not among them: a grant on an extension's
    object is a grant a role really holds, and hiding it would be *absent*
    reading as *empty*.

<a id="decision-385"></a>

385. **A schema the pull does not read is a schema a declaration may not
    name.** The rule was already there for a table and a module — a table
    declared in `information_schema` is created and then invisible — and a
    grant target reaches the same schemas by a shorter road, because
    `schema::x` names one directly and nothing else has to exist. Measured,
    `GRANT USAGE ON SCHEMA information_schema TO r` runs; the pull skips the
    schema, so the grant reads back as absent, the apply's own read-back
    refuses it for not having achieved its postcondition, and every plan after
    it proposes the same `GRANT` again.

    The three copies of the filter — the table check, the module check and now
    the grant check — became one function beside the SQL it mirrors
    (`catalog::a_projects_schema`), and the live test
    `the_schemas_the_reader_skips_are_the_ones_a_declaration_may_not_name`
    reads every schema the cluster has and requires the reader's answer and the
    validator's to agree about each. A list written in this repo would be the
    thing that drifts.

<a id="decision-423"></a>

423. **A transactional PostgreSQL catalog read has one statement snapshot
    and its managed recording is revalidated.** The caller remains READ
    COMMITTED so a closing read sees concurrent commits and its own DDL.
    A savepoint does not give separate catalog queries a common snapshot: a
    constraint committed after its query could be absent from a successful
    recording. All catalog relations now travel in one UNION ALL statement,
    as checked JSON row batches decoded into the existing catalog model.
    This is internal transport; declarations and saved plans do not change.

    Before bootstrap or transactional apply records the result, the CLI
    captures the managed schema and rows again. A changed managed projection
    refuses rather than recording an unstable view (SPEC §7.6). Unmanaged
    inventory is excluded under §8.2, and both captures reject unsupported
    managed facts. This is optimistic revalidation, not a lock on arbitrary
    DDL after the last observation. Owned reads retain their read-only framing;
    the shared framing also protects multi-statement row reads.

    A live two-connection regression commits a CHECK on an untouched managed
    table between captures and observes refusal, then commits unrelated
    unmanaged DDL and observes acceptance. It also proves the reader sees
    its own uncommitted table, preserves the caller transaction, and rolls
    that table back while the independent writer's constraint remains.

<a id="decision-424"></a>

424. **Read absent PostgreSQL constraint flags under their older semantics.**
    `conenforced` and `conperiod` arrived in PostgreSQL 18. Direct column
    references made every catalog-backed CLI command fail on PostgreSQL 16,
    including an otherwise valid bootstrap. Looking them up in the catalog
    row's JSON representation keeps one query across these versions: an
    absent enforcement flag means enforced, and an absent period flag means
    non-temporal. PostgreSQL 18 still supplies its actual flags, so unsupported
    NOT ENFORCED and temporal constraints remain refusals.

    The ordinary CLI deployment loop now also runs on the pinned PostgreSQL
    16 server: bootstrap, connected plan, apply, clean verify, and ledger
    entries. A manually added CHECK must then appear as drift on both
    versions. Removing the compatible lookup makes the older-server test
    fail at bootstrap. This measures that path, not every feature on every
    PostgreSQL release; the separate permission-version preflight remains
    deferred in #321.

<a id="decision-425"></a>

425. **An introspection limitation keeps its object's namespace.** A
    PostgreSQL aggregate called `app.t(bigint)` is not a defect of the table
    `app.t` or of the routine `app.t(integer)`. Storing every limitation under
    a `TableName` made connected plans and recorders refuse those valid
    managed objects. The connected catalog result now carries a relation
    target, a structured module identity, or an unnameable module diagnostic.
    Relations share the table/view namespace; routines retain argument types
    and triggers retain their parent. A declaration cannot name an unnameable
    identity, so that diagnostic is not assigned to another same-named object.

    Both PostgreSQL catalog exclusions and pure module assembly preserve the
    target, and the CLI matches it against the corresponding managed scope.
    SQL Server table limitations keep their relation targets and its existing
    unreadable-module inventory keeps its separate handling. No saved schema
    or plan format changes; the target belongs to the connected read result.

    The live regression keeps a managed table and routine beside an unmanaged
    aggregate overload: plan, snapshot, baseline and verify succeed. Making
    the table UNLOGGED still refuses, as does replacing the exact managed
    routine signature with an aggregate. Reverting to a name-only table
    filter restores the false refusal. The broader unmanaged module inventory
    work remains #303; this change scopes limitations rather than completing
    that policy integration.

<a id="decision-426"></a>

426. **An omitted PostgreSQL module is still in the unmanaged inventory.**
    Both the catalog filter (materialized views, aggregates, window functions,
    triggers on omitted relations) and the assembler (unrepresentable identity
    or deparsed definition) return an `UnmanagedModule` alongside the warning
    and limitation. Otherwise `unmanaged: error` treats the omitted object as
    absent (issue #303). Inventory targets retain the namespaces from 425:
    routine arguments, trigger parent, or the shared relation namespace; an
    unnameable identity never matches a declaration. The CLI uses those targets
    for unmanaged policy and unreadable-module matching. SQL Server keeps its
    existing shared-name behavior. This inventory does not assess whether a
    trigger is safe to execute; that separate policy is tracked in #324.
    Pinned by the live catalog omitted-module and trigger tests, the malformed
    deparse unit test, and `flow_pg::omitted_modules_obey_unmanaged_policy_even_beside_a_managed_overload`.

<a id="decision-427"></a>

427. **SQL Server's unreadable trigger still occupies a shared module name.**
    A trigger declaration carries its parent, but an encrypted catalog row
    cannot supply that parent. `SharedModule` therefore matches by object name
    across declaration kinds, preserving the SQL Server behavior before 426.
    PostgreSQL `Relation` remains distinct: a view named `audit` must not match
    the unrelated trigger `t.audit`. Conflating those namespaces either records
    a partial SQL Server schema or refuses an unrelated PostgreSQL object.
    Pinned by `a_declared_unreadable_trigger_is_never_recorded_or_planned_over`
    and the shared-module versus relation identity test (PR #325 review).

<a id="decision-443"></a>

443. **A column's collation is reported against the connected database's own
    default, not against every explicit `COLLATE`.**
    `sys.columns.collation_name` was read nowhere before this fix (#94): a
    column `COLLATE`d away from its declared type read back as the plain
    type, with no word, so a bootstrap onto a fresh database silently changed
    what every comparison, unique constraint and index seek on it meant. The
    model still holds no collation — modelling it ripples into the emitter,
    the differ and the risk classifier, a larger and separate issue — so the
    fix reports a `Limitation` naming the column, the shape already used for
    a clustered index and a computed column, rather than modelling it.

    The baseline is `DATABASEPROPERTYEX(DB_NAME(), 'Collation')`, the
    connected (source) database's own default — not "any explicit `COLLATE`"
    and not "every collated column." Measured on a live server: a character
    column declared with no `COLLATE` at all, and one declared with an
    explicit `COLLATE` that happens to repeat the database's own default, are
    byte-for-byte identical in `sys.columns.collation_name` — the catalog does
    not remember whether a matching collation was inherited or spelled out.
    "Any explicit `COLLATE`" as the baseline would flag the second column
    though the emitter reproduces it for free by writing none at all; "every
    collated column" would flag both, and every ordinary character column in
    the database besides, drowning the one that matters in noise.

    This closes only the column-level gap. A column that matches its *source*
    database's default still lands under whatever default the *target* a
    bootstrap runs against happens to have, and nothing here compares the two
    — that mismatch is #406, not this entry.

<a id="decision-482"></a>

482. **Omitted catalog objects have one managed scope and one fact per omission.**
     The CLI projects both inventories retained by 425–426 without changing
     either catalog collection. A typed limitation supersedes an inventory
     fallback only when both its target and detail match (#326). Another fact
     on the same target, or the same wording on another target, stays visible;
     SQL Server inventory-only unreadable modules retain their refusal.

     Both managed limitations and unmanaged policy use the declared table
     identities plus module identities (#327). An omitted relation replacing
     an identity-file table remains managed even though absent from the pulled
     schema. Routine signatures, trigger parents and SQL Server shared-module
     names retain their existing namespace rules. Every caller supplies the
     same ids used for its catalog scope, including verify and status's recorded
     identities. No saved artifact, declaration model or engine boundary changes.

     Unit controls preserve distinct facts and namespaces. PostgreSQL CLI tests
     replace a managed function with an aggregate and a table with a materialized
     view: verify and status report one managed omission under warn/error, while
     unrelated omitted relations and same-name routines remain unmanaged. Plan,
     baseline and snapshot still refuse the omitted managed state without adding
     a ledger entry; restoring the original objects restores clean verification.

<a id="decision-491"></a>

491. **The source-default collation reminder follows emitted character columns.**
     SQL Server's declarations do not carry the source database's default
     collation. A bootstrap target with another default may therefore give
     retained character columns different comparison semantics. Report the
     source default once through `Pulled::onboarding_notices`, shown during
     pull/init adoption, rather than attaching a managed-object limitation
     or a routine connected-read warning (#432). The source default is
     onboarding context, not evidence of drift: making it a limitation would
     refuse valid deployments even when the target has the same default.

     The reminder describes the emitted declarations, not every character
     column present in the source catalog (#434). Match collated raw columns
     by table object id and column name against the assembled, supported
     table/column inventory. Temporal/history tables, tables retaining only
     a period, computed columns, UDT columns and wholly omitted tables cannot
     trigger it by themselves. System and ledger columns are outside that
     inventory too. Their existing omission reports remain intact, as required
     by DECISIONS 14 and 17. A retained character column with a non-default
     collation still receives DECISIONS 443's separate column limitation and
     triggers the source-default reminder; a numeric-only declaration does not.

     This documents the reporting boundary, without modelling collation or
     comparing the source and target defaults. Unit cases cover active
     versioning, history, period-only tables and omitted columns with and
     without a retained numeric sibling. Live SQL Server fixtures measure
     character collations in omitted temporal/history, computed and alias
     columns, retain their limitation reports, and introduce a supported
     character column to require exactly one reminder. Existing matching and
     non-matching column controls preserve DECISIONS 443's baseline.

<a id="dec-902-1"></a>

**DEC-902.1. An adoption asks the validator what it may write, and leaves out
and names each object the validator refuses.** `pull` and `init --from` turned a
catalog read into files without asking `declaration_problems` (DECISIONS 141),
so wherever the reader and the validator disagreed the adoption wrote a project
its next command refused: an identity increment past its type's span (#504), a
table or grant in a schema named `$user` (#705), a trigger on a ledger table the
reader filters out (#891), a grant in a schema its role holds no `usage` on.
Teaching the reader each validator rule would keep the two in step only until
the next rule; asking the validator keeps them in step by construction.

Per object, not per project. `init --from` did ask, and refused the whole
adoption over one table in a schema nobody uses — honest, but it leaves the
operator nothing to start from. So each table, module or role the dialect's
`validate_*` refuses is taken out and reported where the adoption already
reports what it left behind (DECISIONS 14, 17): a table in the warnings, a
module in the unmanaged inventory, a grant among the unexpressible permissions.
A trigger whose table did not make it goes with the table. What no single
object carries — two names that collide, say — is still refused whole: the
files are staged outside the project, loaded back, and put through
`declaration_problems`, and a problem there means nothing is written.

A grant is judged by what removing it fixes, not by validating it alone. Some
rules are about a role's grants together — PostgreSQL's "a grant in a schema
needs `usage` on it" — and a grant checked in isolation would fail that rule
for want of a `usage` its role does hold. A grant is left out only if the role
has fewer problems without it; a role still refused with every grant gone is
left out whole.

The price is that a pull that used to "succeed" now reports omissions. That is
the point: the success was a project `validate` rejected.

<a id="dec-921-1"></a>

**DEC-921.1. A `--data` table that `validate` refuses is left out like any other
object, and its rows are not read (#921; extends DEC-902.1).** `pull --data`
validated the requested table before DEC-902.1's filter ran. So a table the
validator refuses stopped the whole pull when its rows were asked for, and was
merely left out when they were not. The same catalog got two answers depending
on a flag about rows.

The filter now runs before any rows are read. A requested table it leaves out is
named twice: once as left out, with the validator's reason, and once to say its
rows were not read. The other `--data` tables in the same command still get
their blocks.

A refusal was the other candidate, and it was rejected. The operator did ask for
those rows, but the table cannot be declared at all, so there is no `data:` block
it could carry, and a refusal would only send them to rerun without the flag.
What stays a refusal is a name the database does not have. That is a mistake on
the command line, not a fact about the catalog. The dialect check that follows
the row read stays too: by then it can only fail on the rows themselves.

<a id="dec-1175-2"></a>

**DEC-1175.2. `pull` declares a column's collation where it differs from the
database's default, instead of reporting it (supersedes the limitation of
DECISIONS 443).** The model holds a column collation now (DEC-1175.1), so the
column #94 made a limitation is declared with its collation, and a bootstrap
onto a database with another default keeps what `=`, a unique key and an
index seek mean on it. DECISIONS 443's baseline stands: the source database's
default is what "no collation" means on the way in. DECISIONS 491's
onboarding notice stands too, since a column under the source default follows
the target's default after a bootstrap. The key-collision check groups
declared row keys under the key column's declared collation, not the one the
catalog had before the plan. That is the collation the column has once the
plan has run, including for a table the plan creates or renames (replacing
DECISIONS 148's catalog read for this question).

<a id="dec-1445-1"></a>

**DEC-1445.1. The canonical read scope turns JIT off for itself, instead of
the catalog queries being kept under the server's JIT threshold.** Since the
per-key operator classes of #1169, the catalog batch's planner estimate is
over the default `jit_above_cost`, so a server built with LLVM compiled it on
every read. Measured on 18.6 against a near-empty database: ~280 ms of
compilation (1,048 functions) for a statement that executes in ~15 ms, paid
by every `plan --db`, `apply`, `verify` and `pull`, several times per apply,
and by every PostgreSQL live test, whose per-test time tripled with that
commit. Rewriting the query under the threshold was rejected: the estimate
grows linearly with the catalog (~20 million at 2,000 tables on 16.15,
past the optimize and inline thresholds too), and the threshold is the server's
configuration, so a large database or `jit_above_cost = 0` would cross it
again. `set_config('jit', 'off', true)` sits beside DECISIONS 254's settings:
local to the transaction or savepoint DECISIONS 250 and 418 already unwind,
so the statements an apply runs after a read are under the session's own
`jit`.

<a id="dec-1633-1"></a>

**DEC-1633.1. A foreign key's `RESTRICT` is held as its own action,
`restrict`, never mapped to `NO ACTION`, and SQL Server refuses it (#1633).**
DECISIONS 248 left a `RESTRICT` key out of the pull because the model had no
word for it. The measured surveys for #1616 found it common (pagila 12 keys,
GitLab 19), and every such key was a table pbps could not fully adopt.

The two actions differ in when the check runs. Measured on 16 and 18:
- One statement that moves a referenced value away while another row takes
  it over passes under `NO ACTION` and fails under `RESTRICT`.
- With the key `DEFERRABLE INITIALLY DEFERRED`, deleting a referenced row and
  inserting it again before `COMMIT` passes under `NO ACTION`, and `RESTRICT`
  refuses the delete at once.
- One statement deleting a parent row and the child row that references it
  passes under both, so the difference is not "RESTRICT refuses more deletes".

So the model gains `Restrict`, spelled `restrict` in a declaration:
- PostgreSQL pulls `confdeltype` / `confupdtype` `r` as it, writes it back,
  and emits `ON DELETE RESTRICT` / `ON UPDATE RESTRICT`.
- Keys compare whole, so a change between `restrict` and `no_action` is the
  drop and add any changed key is, through the same ordering and risk
  classes as `cascade`.
- An action character the pull does not know still leaves the key out and
  names it (DECISIONS 248).
- SQL Server has no `RESTRICT`. Its validation refuses `restrict` on delete
  and on update, each by name, with `no_action` as the remedy, and its
  emitter refuses one that reaches it anyway. Mapping it to `NO ACTION` would
  apply a key that checks later than declared, which DECISIONS 248 exists to
  prevent.
- An older build cannot read the new word. The plan format moves to 33, the
  state format to 22 (versions 6 to 21 stay readable), and the schema set to
  35.

pbps's own declared-data writes are unaffected. Each row write changes one
row in a statement of its own, so no statement moves a referenced value away
while another row takes it over. The two actions then decide each write
alike, and pbps declares no deferred key.

A project whose database has such a key, and which declared it as
`no_action` to get past the old omission, now gets a plan that drops the key
and adds it back as declared. Applying it turns the database's `RESTRICT`
into `NO ACTION`, as the live test measures. The plan shows that change before
it is approved; declaring `restrict` instead keeps the key as it is.

Pinned by `a_restrict_foreign_key_is_held_and_an_unknown_action_is_left_out_and_named`
and `a_referential_action_is_spelled_only_when_it_is_not_the_default`
(`crates/pbps-pg/src/`), `a_restrict_action_is_not_equated_with_no_action`
(`crates/pbps-diff/src/schema_diff.rs`),
`a_restrict_foreign_key_action_round_trips` (`crates/pbps-load/src/fmt.rs`),
`a_restrict_foreign_key_action_is_refused_on_sql_server` and
`a_restrict_foreign_key_action_is_refused_not_rendered_as_no_action`
(`crates/pbps-mssql/src/`), the live
`what_the_model_cannot_hold_is_named_and_never_silently_dropped`
(`crates/pbps-pg/tests/live.rs`), and the live
`a_restrict_foreign_key_round_trips_and_its_actions_change_on_both_servers`
(`crates/pbps-cli/tests/flow_pg.rs`), on 16 and 18.

Superseded by DEC-3406.1 (#3406): versions 6 to 21 are no longer read.

<a id="dec-1790-1"></a>

**DEC-1790.1. A forced pull replaces declarations, never existing identity
or recorded database history (#1790).** Resolving every pull against empty
identities made an unchanged table a drop and create against the ledger;
applying that destructive plan discarded its rows. Pull now validates the
existing identity file before connecting and resolves against it, using exact
names and no inferred intent. Missing files start a new adoption; malformed,
unreadable or inconsistent files require repair. Tombstones remain history,
not candidates for revival. An unchanged mapping keeps the file byte for byte.

When names disappeared or disappeared and appeared together, the validated
catalog declarations are still published, while the entire identity file is
left untouched and the command exits 2 with the ordinary identity blockers.
This leaves the same reviewable state as editing declarations manually and
lets explicit rename/drop commands settle the ambiguity. Unrepresentable names
and staging or policy failures still stop before publishing anything. No
partial resolution is saved, and force never supplies a drop reason.

Pull never baselines the database. A YAML-only rename with explicit intent can
be planned against an unchanged database; a rename already performed outside
pbps remains drift and connected planning refuses it even after identity
intent is recorded. Accepting that database state requires a separate,
deliberate baseline. Tests in `tests/support/pull_identity.rs` exercise both
histories on PostgreSQL and SQL Server, populated no-op pulls with and without
rows, byte-preserved IDs and tombstones, new names, and unchanged ledger
history. `forced_pull_refuses_damaged_identity_history_before_connecting`
pins the no-connection refusal for damaged files.

<a id="dec-1533-1"></a>

**DEC-1533.1. A parent's `partitions: external` hands its partitions to
another tool, and `pull` learns it from pg_partman's catalog or from
`--partitions-external` (#1533).** A parent whose partitions pg_partman,
pg_cron or the application makes gains one every month. Declaring each would
make every one a plan, and leaving them undeclared refused the parent
(DEC-1170.1). With the setting pbps manages the parent's shape alone: it
neither records nor compares, creates nor drops the partitions, and a change
to the parent reaches every one of them through the engine's recursion. The
connected plan's cost estimate already says that, with the count and the lock
each one takes (DEC-1687.1). One thing the recursion does not carry: on 18, a NOT
NULL a partition set of its own beside its parent's outlives the parent's
`DROP NOT NULL` (DEC-1687.1). A declared partition is brought back by its own
change, but an external one is listed nowhere. So the parent's change carries
the clearing itself. In the same statement, so that no staged checkpoint
falls between the two, it drops the NOT NULL every partition still holds on
the column, found at apply time through `pg_inherits`, on the empty path. An external partition holds no NOT NULL of its own, so none
is lost. Scoping a live read leaves a partition of such a
parent out of the managed and unmanaged sets alike, while it is only what its
parent makes it. One holding anything of its own (an index, a check, a column
default, storage parameters) is refused by name. So is one holding what the
catalog read could not take in, such as a hash index: the read names it as a
limitation instead of dropping it, and a part list alone would not see it. pbps would neither compare
nor keep that part, and dropping it silently is the wrong thing done quietly.
A command that compares against the ledger (`plan --db`, `verify`,
`status`) takes the external parents from the recorded state. `apply` takes
them by identity, from the recorded parents' uids plus the parents its plan
creates. Each read names them through the ids it scopes with. By name alone,
a rename chain that hands a declared parent's name to an external one would
read the declared parent as external before its own rename ran. The commands
that record the declarations (`baseline`, `snapshot`, `bootstrap`) take them
from the declarations.

The catalog cannot say who made a partition. So `pull` takes the set from two
places. The first is pg_partman's own `part_config`, in the schema
`pg_extension` names. That is measured on 18 with pg_partman 5.5.0, whose
`create_parent` also makes a DEFAULT partition and a template table
`partman.template_<schema>_<table>`. pg_partman was looked at first because
it is the common tool: about 2,800 stars and contributions growing yearly
since 2019, and it is offered on RDS, Aurora, Azure Flexible Server and
Supabase. The template table is left out with a note, since it is pg_partman's
own and lives outside the extension. The second place is the repeatable
`pull --partitions-external <parent>`, for every other tool, whose catalog
pbps does not read. Detection alone would miss those tools; the flag alone
would make every pg_partman user say what the database already says.
pg_partman installed with its `part_config` unreadable to the pulling role is
an error naming the grants. It is never read as "no parent is pg_partman's".

A switch between declared and external partitions is never a plan. No
statement makes it, and a plan records only what its changes do. A plan that
switched would leave the ledger on the old setting, and `verify` would refuse
the next partition pg_partman makes. So the switch is refused by name with
the way to make it, as an adoption is (#1170):

- A parent pbps holds no partition of becomes external through a baseline,
  once the declarations say so.
- One whose partitions pbps holds drops or detaches them in a plan of their
  own first, since handing them over would take their rows. The offline plan
  refuses the switch, where the setting differs. Every scoped read refuses a
  partition pbps holds under a parent read as external, the baseline that
  would record it first, so the ledger never says two owners hold one
  table.
- External partitions become declared through `pull` and a baseline. The
setting is PostgreSQL's alone, as partitioning is, and SQL Server refuses
the flag. Plan version 36 and state version 23 carry the setting, which an
older build cannot read.

Tests: `external_partitions_are_a_setting_on_the_parent_alone`
(`crates/pbps-load/src/fmt.rs`),
`declaration_schema_and_loader_agree_on_external_partitions`
(`crates/pbps-cli/src/integration.rs`),
`an_external_parents_partitions_are_left_out_while_they_are_its_own`
(`crates/pbps-diff/src/managed.rs`),
`a_parent_with_external_partitions_hands_nothing_over`
(`crates/pbps-diff/src/schema_diff.rs`), and the live
`pg_partman_parents_are_pulled_with_external_partitions` and
`pull_declares_a_named_parents_partitions_external`
(`crates/pbps-cli/tests/flow_pg.rs`), on 16 and 18.

<a id="dec-1852-1"></a>

**DEC-1852.1. A baseline does not hand another tool a partition that a drop
intent names while the recorded state still holds it (#1852).**
`pbps baseline` scopes its read with the working identity file. A
`drop-table` intent removes the table's uid from that file before anything
runs. Consider a partition pbps holds under a parent whose declaration has
just become `partitions: external` (DEC-1533.1). The scope then reads the
partition as one of the parent's external partitions, the baseline records
the handover, and the partition is never dropped.

The check is narrow on purpose. The baseline reads the latest ledger entry
only while a table tombstone is in the working file and the scope leaves some
partition external. It matches each tombstone to the recorded state by uid.
It does not try to find which live partition the held one now is. An intent
can rename it any number of times before the drop, and by hand it can be
renamed, rebound, or detached and reattached, so no name or bound
recognises it (#2172 review, four times). pbps records no identity for a
table that outlives that (#2177). So the check refuses by the parent: the
recorded parent's uid, under the name the working file gives it, with any
of its partitions left external. The outcomes:
- refused, naming the partition as the database has it, when one left
  external has the recorded parent and bound (one parent's bounds never
  overlap);
- refused, naming the parent and the partitions left external, when none
  has the bound, since which of them it is cannot be told;
- allowed: the recorded state does not hold the uid (an old tombstone, even
  when a new table reused its name), no partition of the recorded parent is
  left external, or the ledger is empty;
- refused: the ledger cannot be read, since then nothing can say which
  partition an intent names.

The refusal costs a handover of the parent's other partitions until the
pending drop is finished, which is the order it has to be finished in
anyway. There are two ways out:
- a partition still in the database is dropped or detached with a plan
  first. A plan refuses to drop a partition while it makes the partitions
  external (DEC-1533.1), so that plan keeps the parent's partitions declared;
- a partition already gone from the database is resolved by reverting the
  drop intent. The identity file then names it, the scope reports it
  missing, and the baseline stops holding it. The intent made again names a
  uid nothing holds.

Reading the ledger for every baseline was the first draft, and the live suite
refused it twice:
- a deliberate handover, `pull --partitions-external` in a new project over a
  database whose recorded state holds the partitions (#1533), names no drop
  intent, and is the move SPEC §1.3 gives `baseline`;
- `baseline` is the named remedy for a ledger entry this build cannot read,
  so it must not stop on one when nothing asks.

Without a drop intent, a partition pbps holds under an external parent is
still refused by the scope itself, as two owners (#1833).

Pinned by `a_baseline_does_not_hand_over_a_held_partition_a_drop_intent_names`
in `crates/pbps-cli/tests/flow_pg.rs` (16 and 18). It covers:
- the refusal, and the scope's own refusal without the intent;
- the baseline that goes once a plan has dropped the partition;
- two renames by the intent, with the database renamed only to the middle
  name;
- a partition rebound by hand, then dropped by hand, beside another tool's
  partition, and the way out by reverting the intent.

Also pinned by
`a_baseline_refuses_handing_over_only_a_held_partition_a_drop_intent_names`
in `crates/pbps-cli/src/deploy.rs`, which covers:
- chained renames, and an unrenamed partition;
- no partition with the bound;
- only another parent's partitions left external;
- a parent's name reused by another table;
- a column's tombstone, and an old tombstone whose name was reused;
- an empty ledger and an unreadable one.

<a id="dec-2147-1"></a>

**DEC-2147.1. The SQL Server pull leaves out a computed column or a
filtered index that reads a column it leaves out, and tells the two readers
apart by their stored text where the engine does not (#2147, #2148).**
#1438 leaves out a key, index, check or foreign key over a column the pull
cannot hold. A computed column whose expression reads one, and a filtered
index whose filter alone reads one, were still declared, so bootstrapping
the pulled table failed at `CREATE TABLE` or `CREATE INDEX`. Each now goes
with the column, with a limitation naming it. A computed column left out
this way is a left-out column itself, so an index over it goes too. One
pass suffices: the engine refuses a computed column that reads another
(Msg 1759).

The columns read are the engine's resolution, `sys.dm_sql_referenced_entities`
on each table, as for a check, and under the same managed-schema grant.
`sys.sql_expression_dependencies` would keep the readers apart by class, but
returns nothing without database `VIEW DEFINITION` (DEC-1644.1).

The function reports a computed column and a filtered index under one
`referencing_minor_id`, the `column_id` or the `index_id`, with no column
that tells them apart (measured on 2025), and the two ids often coincide.
Where the id is only one of them, the resolution answers alone. Where it is
both, each resolved column goes to whichever reader's stored definition names
it bracketed, as the engine stores every column reference. A string literal
holding `[m]` gives it to both, which at worst leaves out a reader that does
not read the column, with a limitation saying so. Without that tie-break, a
filtered index sharing its id with a computed column over a left-out column
was left out wrongly, and the live test fails.

Pinned by the unit `a_computed_column_or_filter_reading_a_left_out_column_goes_with_it`
and the live test of the same name, which lays a computed column's id over a
filtered index's.

<a id="dec-1172-4"></a>

**DEC-1172.4. Read row-security metadata before adopting its tables.** PR A
represents RLS but refuses planning it until PR C can reconstruct it. Adopting
an existing RLS table in PR B would therefore refuse every plan over that
baseline, including changes to unrelated ordinary tables. The catalog batch
reads the independent enable/force flags and every policy, including policies
on a disabled table, but the assembler leaves those tables out before building
identity lookups. Their triggers stay out with them, and both are named as
limitations. RLS on any partition-tree member still leaves the whole tree out.
PR C removes the temporary adoption boundary when its planning is available.

The policy part reads `pg_policy` directly, in the same statement snapshot and
under the empty search path. Missing or unreadable metadata fails the read;
NULL predicates stay distinct from present text. PUBLIC is OID zero, never a
role name. The preceding ordinary-table predicate already queried `pg_policy`:
measured on PostgreSQL 16.15 and 18.6, revoking its SELECT grant failed with
`42501`, while `pg_policies` continued to answer. The table-level privilege
requirement is unchanged. A role granted only `SELECT(polrelid)` could run the
old predicate and policy count, but needs the other policy columns for this
complete read; without them the batch fails with `42501` rather than claiming
an empty policy set. Neither the display view nor the table's enable flag can
stand in for a complete policy read.

PR C of #1172 supersedes DEC-1172.4's temporary ordinary-table adoption guard:
flags and policies are now adopted together, with coherent trigger selection.
Unchanged policies are no-ops and unrelated plans remain usable. Only an actual
standing-table flag/policy difference refuses, naming #1173. RLS partition
trees remain limitations; unreadable policy metadata still fails the batch.

<a id="dec-2072-1"></a>

**DEC-2072.1. A partition the read cannot take all of its own in leaves its
whole tree out of a pull, named.** (#2072; extends #1170 and DEC-1577.1)

The partition-tree predicate admits a partition's own foreign keys and
indexes before the object readers decide whether they can hold them. A
`DEFERRABLE` key, a `MATCH FULL` one, or a hash index then reaches its
reader, which names a limitation on the partition and leaves the object out.
A plain table is carried that way: the limitation refuses the later
commands by name. In a partition, it would also leave the parent written
with a member every later command refuses, where a tree is read whole or not
at all. So `pull` and `init --from` now leave out the parent of any
partition that holds a limitation, in the same pass that already leaves out
a tree whose partition `validate` refuses. Its partitions follow, and the
warning names the partition and the limitation.

The rule keys on the limitation, not the kind of object, so a partition's
own indexes and own foreign keys are treated alike in one place. The other
route, narrowing the predicate to what the readers can hold, was not taken.
It would duplicate every reader's rule in SQL, and a referenced uniqueness
left out is only known after the read.

Pinned by `a_partition_with_a_limitation_takes_its_tree_out` (unit, with a
limited plain table carried as the negative) and, live on 16 and 18, by
`a_partition_the_read_cannot_hold_all_of_takes_its_tree_out_of_a_pull`.

*Amended by [DEC-3285.1](#dec-3285-1): a limitation on a partition no longer
takes its tree out. A partition `validate` refuses still does.*


<a id="dec-2179-1"></a>

**DEC-2179.1. Matching cluster and database evidence narrows the pending-drop
parent refusal to the held partition, never supplies identity (#2179).**
A′ + F, specified in [ADR-0018](../ADR-0018-catalog-identity-evidence.md).
Measured on PostgreSQL 16.15 and 18.6 in scratch databases: both the test
login and an unprivileged LOGIN role can read `pg_control_system()` without
a grant; a timed read took 0.418 ms and 0.316 ms respectively. Rename and
rebind preserve relation oids, moving to another parent changes the parent
oid, and drop/recreate leaves the old oid absent. Dump/restore and template
copies on the same cluster change database oid, so the cluster identifier
alone is insufficient. `pg_upgrade` was not attempted and is unmeasured;
retained relation oids with a new cluster identifier are expected to fall back.

State version 31 records an opaque sidecar for every managed table, parents
included, at each PostgreSQL apply and baseline, reusing the closing catalog
read after a separate EXECUTE privilege query. Versions 6–30 remain readable
without evidence. DEC-1852.1 still matches drop intent and held tables by uid.
An unreadable cluster identity supplies no evidence and keeps the parent
refusal, because an administrator can revoke `pg_control_system()`'s EXECUTE
privilege from PUBLIC.
The catalog SQL uses `NULL::text` when the privilege query returns false;
CASE still fails on both measured versions, and a revoke after the privilege
query remains an engine error.
When cluster and database identities both match, a recorded oid still under
the recorded parent names only that live partition, whatever its name and
bound; an absent oid permits baseline without reverting intent. A present
oid outside that parent, missing evidence or either identity mismatch keeps
DEC-1852.1's parent refusal. Catalog numbers have private fields and no raw
getter: only the baseline check can turn them into a refusal/drop result;
Schema, rename detection, diff and plan never read them. Oid reuse can only
hold back an extra partition: a live held relation's oid cannot be reused,
and a replacement is accepted as evidence of presence only under that parent.
The refusal keeps its original explanation and names both remedies:
`pbps plan` then `pbps apply --plan <plan>` to finish the pending drop, or
`git revert <drop-intent-commit>` when a manual drop needs its intent undone.

Tests: `only_matching_database_evidence_narrows_the_parent_refusal` (unit,
including no evidence, each identity mismatch, another/no parent, replacement
parent and absent oid); `versions_6_through_30_read_without_catalog_evidence`;
`baseline_catalog_evidence_names_only_the_rebound_held_partition`,
`baseline_catalog_evidence_allows_a_hand_dropped_partition_without_reverting_intent`,
and `baseline_catalog_evidence_keeps_the_parent_refusal_after_database_restore`
(live, PostgreSQL 16 and 18, the last also covers a template copy and both
remedy commands); `a_null_cluster_identifier_supplies_no_baseline_evidence`
and `missing_or_malformed_baseline_identity_is_never_absent_evidence` (unit);
`unreadable_cluster_identity_allows_deployment_but_keeps_the_parent_refusal`
(live, PostgreSQL 16 and 18, revoked EXECUTE and absent ledger evidence).
The existing DEC-1852.1 live fixture retains a snapshot
without evidence to pin the historical fallback and checks apply recording.

Superseded by DEC-3406.1 (#3406): versions 6 to 30 are no longer read.

<a id="dec-1681-1"></a>

**DEC-1681.1. Read a partition's identity from its parent's same-named column,
and refuse a partition's own identity sequence (#1681).** Measured on the
pinned PostgreSQL 16.15 and 18.6 engines: `PARTITION OF` and attaching a plain
table copy `attidentity` only on 18; neither gives the partition an identity
sequence dependency. Both use the parent's sequence for inserts through the
parent. The catalog therefore reads identity kind and sequence facts from
the parent, matching columns by name because a dropped column can leave
their attribute numbers different. The tree's column comparison omits the
local identity marker, but still refuses a different nonempty marker or an
identity sequence owned by the partition. PostgreSQL 16 allows an attached
table to retain that sequence, which the declared tree cannot express.

An identity owner without readable sequence facts remains a broken catalog
read; no missing value receives a default. The issue's declaration must
bootstrap, verify and plan no changes on both versions. A pull of a BY DEFAULT
identity with a DEFAULT partition must produce a tree that bootstraps and
pulls back identically. BY DEFAULT retains its existing warning and projection
to the declaration's ALWAYS identity.

<a id="dec-2445-1"></a>

**DEC-2445.1. Name unsupported table placement, column storage and compression,
and view column defaults through the existing managed-set limitation gate.**
A pull must name each property it cannot recreate; connected comparison and
recording refuse the same limitation on a managed relation or view. These
facts remain catalog metadata, outside Schema, the plan checksum and the
published schema set. A view's query is still pulled, with its column defaults
named separately, just as a table with TOAST reloptions retains its columns.

Storage is non-default only when `attstorage` differs from the column type's
`typstorage`. Compression is inherited only when `attcompression` is empty:
an explicit `pglz` or `lz4` remains a property even when it matches today's
`default_toast_compression`. A table's `reltablespace = 0` means the database
default, rather than a named placement. Nonzero placement requires a readable
tablespace name; missing or malformed fields and unreadable catalogs are
errors, never defaults. View defaults come from live, non-dropped attributes
and `pg_attrdef`, not from `pg_get_viewdef`, which omits them.

Measured on PostgreSQL 16.15 and 18.6 before the change: with the view already
pulled and baselined, adding `ALTER VIEW app.v ALTER COLUMN id SET DEFAULT 42`
still let `plan --db` report `No changes.`. All four omissions therefore use
the existing fatal limitation path; no new policy or support decision is made.
On both engines, a view `SET DEFAULT NULL` removes the catalog default, so it
is silent like `DROP DEFAULT`.

Live tests pin each named pull/refusal, each silent default, both server
compression defaults, and denied catalog columns on both PostgreSQL versions.

<a id="dec-2444-1"></a>

**DEC-2444.1. One report-only catalog census names objects that no model kind
owns, without admitting them into schema state.** PostgreSQL's catalog batch
includes the census in the same statement snapshot as the managed projection.
Object addresses feed `pg_identify_object`, so operators retain signatures and
global objects retain their actual identity instead of an invented namespace.
One classification and one message renderer serve every listed catalog.

System objects have OIDs below FirstNormalObjectId (16384). Namespace alone
is insufficient: an administrator can create user objects in `pg_catalog`.
Measured on PG16 and PG18, initdb's
collations, types, plpgsql extension and default tablespaces meet this rule.
Large objects are the exception: `lo_create` accepts an operator-supplied low
OID, and there are no built-in large objects. All large-object metadata rows
therefore remain candidates; their address class is `pg_largeobject`, not
`pg_largeobject_metadata`. Neither their contents nor subscription connection
strings are read. A non-superuser can read subscription identity columns on
both versions even though whole-table SELECT is restricted. Revoked access
remains the engine's named permission error, never a missing census part.

Extension membership follows `pg_depend`'s `e` entries and their internal or
automatic dependents. Name the extension and any comment on it, including its
installation comment, rather than listing its members. Column-owned sequences
and types reached from live columns through type dependencies are model-owned
for census purposes; implicit array companions stay unnamed too. Only the
element type's reverse `typarray` link identifies an implicit array; an
`ELEMENT` option alone does not. This does not introduce declarations for any
newly inventoried kind.

Pull and init show the census through their existing warning output. Connected
plan uses `plan.unheld-object`, a registered connected-only policy with default
warning severity and ordinary settings/suppressions. Its findings remain in
the command report, outside saved-plan changes, checksum, identities and
recorded state. Existing managed-object limitations retain their fatal rules.
The new policy changes the published config schema, so schema set 71 archives
all three generated documents; wire formats and older archives do not move.

<a id="dec-2558-1"></a>

**DEC-2558.1. A census identity lost after its scan is catalog movement.**
`pg_identify_object` can return a present NULL identity when concurrent DDL
removes the scanned address, including an implicit array type that the census
would otherwise exclude. Like the lost module deparse in decision 309, this
is unreadable evidence from a moving catalog, not a missing query column and
not an empty inventory. Refuse with the existing catalog-changed message
family, name the scanned kind and tell the operator to retry after the DDL.

Decode identity with the existing optional accessor and validate every other
field before classifying that NULL, even for system, extension-member or
model-owned rows. Missing keys and wrong JSON types keep their row-shape
errors; an empty rowset remains empty. Do not skip or coalesce a lost row, alter
the census query, or change the caller's READ COMMITTED scope (decision 423).
Held-statement scan/drop regressions pin the engine's NULL and the decoder's
refusal on PostgreSQL 16 and 18 without a timing sleep.

DEC-2681.1 amends the rule against altering the census query for objects that
belong to a session's temporary schema.

<a id="dec-2681-1"></a>

**DEC-2681.1. The census omits what a session's temporary schema owns.** This
amends DEC-2558.1 for one class. A TEMP table leaves implicit array types, a
serial leaves a sequence, and a temporary range type leaves a multirange and a
cast, in `pg_temp_N`. When the session ends, its backend deletes all of it
after the client has gone, so a pull running at that moment scanned rows whose
identity was gone before it resolved them. DEC-2558.1 read that NULL as
someone's DDL and refused: `d2b2_1165_pg16_replays_pins_and_keeps_the_candidate_seal`
failed that way in a merge group, because the test runner drops its fixture
connection (`CREATE TEMP TABLE helper`) and the next hop's pull overlaps the
backend's exit. The same refusal hits any pull while an application session
that holds temporary tables ends.

Those objects are state of one session and never of the database: no
declaration can hold them, and no plan can change them. The census query
therefore defines `session_owned` and omits its members. It is what
PostgreSQL itself deletes when it cleans a temporary schema
(`RemoveTempRelations` cascades from the schema through `pg_depend`): the
objects recorded in the reading session's temporary schema or another
session's (`pg_my_temp_schema()`, `pg_is_other_temp_schema()`), and their
dependents through `n`, `a` and `i` dependencies. Membership follows
dependencies and not a namespace column because a cast has no schema. The
test is made from the statement's own snapshot, so no row can be listed and
then found missing, and no sleep or retry is needed. Measured on 16.15 and
18.6, the set covers every census row a foreign temporary schema produces and
no row of a database without one.

DEC-2558.1 keeps governing every object the census still lists: a persistent
type, sequence or any other row that disappears between scan and identity is
still catalog movement and still refuses, whatever temporary objects exist
beside it. Tests pin the census as unchanged by another session's or its own
temporary objects of every listed kind, the persistent refusal with a
temporary table alive, and a bounded load of sessions ending during full pulls
on both versions. That last test is statistical, because the overlap cannot be
paused inside the production statement; the invariance test is the pin. The
runner's own session handling (`drop(conn)`) is unchanged.

<a id="dec-168-1"></a>

**DEC-168.1. The pull's coverage of the catalog is a closed set, decided per
column, and what it does not hold is named, not dropped.** #168 asked that
nothing the engine knows about an object be left behind silently. Comparing
deparsed definitions cannot prove that (a changed `fillfactor`, `attstorage` or
trigger enforcement leaves every `pg_get_*` text equal; there is no
`pg_get_tabledef`; a catalog read is read-only, DECISIONS 250 and 418; building
a probe index runs user code, ADR-0013). The reachable closed set is the
engine's own catalog structure: `pbps_pg::pull_coverage` gives every column of
every `pg_catalog` table one disposition, **held** (read into the model, or
kept whole in an engine rendering), **named** (a non-default value prints a
notice, or the object is refused by name) or **irrelevant** (with the reason).
A table the pull does not read takes one row for the whole table; a table it
reads takes a row per column, so no new column inherits a default. One live
test per supported major (16 and 18) lists the columns from `pg_attribute` and
fails on any table or column without a disposition, listed but absent (stale),
or `Named`/`Irrelevant` without a reason, so a property a new major adds must
be decided before that major is supported. A lint requires every held column
(or the `pg_get_*` function that renders it) to occur in the pull's sources.

It is not the resolver capture's classification
(`resolver/capture/properties.rs`): that one says what a sealed capture must
witness (its `attstattarget` is "physical"), this one what a column means to
the schema, and its `RULE` string is part of every sealed fingerprint. The two
share only `pbps_db::resolver::capture::rules::{Coverage, unclassified}`.

Deciding the columns found twelve properties pull said nothing about (measured
on 16.15 and 18.6, each created and pulled): a column's and an index column's
statistics target, the index `CLUSTER` follows, column options such as
`n_distinct`, a column-owned `UNLOGGED` sequence, `DEPENDS ON EXTENSION`, text
search configurations, dictionaries, parsers and templates, conversions,
foreign data wrappers, servers and user mappings, user-created procedural
languages, comments and security labels. Each now prints a notice through the
report-only `catalog_notices` of DEC-2444.1, and **none leaves its object out
and none is a managed-set limitation**: a tuned database commonly sets these,
`pbps` never resets them on an existing database, and refusing such a table
would block adoption for a property no plan would change. An unlogged sequence
states its consequence (its position is reset after a crash, and one created
from the declarations keeps it); a text search configuration or dictionary
states that a declaration naming it cannot be created until they are supported
(#2728, an expression index or generated column can name one); comments point
at #2729. Comments and security labels are counted per object type with a few
examples, because a documented database has thousands. Holding the properties
would change the declaration format for a planner or maintenance setting, so
they stay notices until a need appears.

Formats: none. The notices are report-only strings, not part of a plan, state,
schema set or evidence, and `plan.unheld-object` carries its message as text.

<a id="dec-2728-1"></a>

**DEC-2728.1. A text search configuration and dictionary are held and pulled, in a namespace of their own, and nothing plans them yet.**
An expression index, a generated column or a check names a configuration by a
string literal (`'app.docs'::regconfig`), so a pull that held the expression and
not the configuration wrote declarations that could not be created in an empty
database (#168 S7). This part holds and pulls them; creating, altering, renaming
and dropping arrive in the parts that follow (#2728).

- **A model of its own.** `Schema.search` is keyed by `SearchRef { kind, name }`,
  not folded into `ManagedType`: the engine keeps configurations, dictionaries and
  types in separate namespaces, and a configuration and a dictionary commonly share
  a name (measured: `app.russian` as both, and as a domain, coexist). A declaration
  is a file whose leading key is `text_search_config:` or `text_search_dictionary:`
  (the pull writes `<schema>.<name>.textsearch-config.yml`, the kind in the name).
- **What is held.** A configuration is its parser and, per token type, the
  dictionaries in order, by the token's **alias** (`asciiword`), never its number. A
  dictionary is its template and its options, verbatim as the catalog keeps the
  values. Not held are system objects (`oid < 16384`), a package's members, and
  anything over a parser or a template outside `pg_catalog`, which is built from C
  functions or comes with a package. A configuration that maps a dictionary left out
  is left out with it, never half held; a mapping to a system or a package dictionary
  is held as that reference. The census names what is left out; one SQL text decides
  "held" for the pull and the census, so an object is named exactly when it is not read.
- **A copied configuration** (`COPY = english`) is a creation shorthand the catalog
  does not keep; the pull holds the result, expanded.
- **Validation** (`pbps-pg`, offline): the built-in parser and templates only, every
  mapping alias a token type of the built-in parser, a dictionary at most once per
  mapping. A dictionary the project does not declare is the target's to resolve.
  SQL Server has no equivalent: the declaration is refused by name (`validate_search`
  beside `validate_type`), as an `exclude:` block is.
- **The differ refuses every difference by name**, as it did for exclusions: a
  declared object the target lacks, or holds differently, is refused as arriving with a
  later part. There is no `Change` and no plan bump. An object the target has and the
  declarations do not is left alone.
- **No identity yet, so no drift.** The objects have no identity until the part that creates
  them, so the scoped read keeps every one the database holds, and the **state checksum
  leaves them out**: one the recorded state does not hold would otherwise read as drift in
  `verify`, `status` and `plan --db`, on every database that had a text search object before
  they were held, until it was re-baselined. The plan still compares the declarations with the
  target (above), and the snapshot records the objects (state 42). The drift of these objects
  is therefore not reported until the identities arrive and the checksum takes them in.
- **Coverage (#168).** `pg_ts_config`, `pg_ts_config_map` and `pg_ts_dict` are held per
  column; the parser and template names are held and their functions stay named. The
  S7 notices for configurations and dictionaries, and their "cannot be created until
  they are supported" consequence, are removed with the two live cases that asserted
  them.

Formats: state moves (a snapshot may hold `search`; an older one truthfully holds
none), and the published declaration schema gains the two file kinds. The plan does
not move.

<a id="dec-2729-1"></a>

**DEC-2729.1. A declared `description` is the object's comment; one declared
nowhere is not this tool's.** On PostgreSQL a table's and a column's
`description` is applied as `COMMENT ON` (`Change::SetComment`, one variant for
every kind of object: `CommentTarget` has a `Table` and a `Column` arm, and the
later kinds add arms, not changes). A project that wrote free-text descriptions
before sees them become comments on its first plan on PostgreSQL, which is what
the field says; that is the one behaviour change for an existing project. SQL
Server does not hold descriptions yet (`Dialect::holds_descriptions` is false),
so its plans, goldens and pulls are as before.

The rules, each measured on 16.15 and 18.6 (`COMMENT ON` takes a
`ShareUpdateExclusiveLock` and blocks no read or write):

- **Managed only where declared.** No `description` key is a comment nothing
  compares, changes or removes; `description: ""` is managed as no comment (the
  engine stores an empty comment as none) and plans `IS NULL` only if a comment
  exists. A pull writes `description` for every commented table and column, so
  a pulled project starts in sync. No new risk class and no gate: removing a
  comment is what the declaration says, and the plan lists it.
- **One pass, after the others.** `diff_comments` compares the declared
  descriptions with the base by the object's uid, so a rename keeps its comment
  and a rename beside an edit plans one `SetComment` under the final name. An
  object the plan creates, and a column it adds (the drop and add of a column
  is one), has no comment to compare with, so its declared text is written
  after the create (a drop and a create lose a comment; a `RENAME` and an
  `ALTER COLUMN TYPE` do not). A drop plans nothing.
- **Ordering:** class 10, and the operation requires its object in its last
  incarnation (`Is(Final)`, not `Exists`, which a dropped and created table
  makes ambiguous), so it follows the create, the rebuild and the final rename.
- **Text:** the statement uses the escape-string literal of declared values
  (`E'…'`, backslash and quote doubled), so no session setting changes a byte;
  CRLF, tabs, edge spaces, Unicode and 100 KB round trip. A NUL is refused when
  the file is validated.
- **Not drift.** The state checksum of a drift check (`drift_checksum`) and the
  differ of `verify` leave comments out: an undeclared comment must not read as
  drift, and the plan compares the declared ones itself. A rebuild's approval
  still pins the declared description (`state_checksum`). The plan ends with
  one note, "N comments in the database are not declared; pbps leaves them as
  they are, except one on an object a plan drops and makes again, which is not
  kept: declare it as a `description` to keep it", which is
  `plan.undeclared-comments` in JSON.
- **The closing guard** holds a comment like every other observed field: kept
  between the reads unless this plan sets it, and where the plan sets it the
  close holds the text it set (a promise per `SetComment` on a column, an
  expectation on a table). Another session's edit of a comment during the
  apply is therefore refused, declared or not; the guard cannot tell, because
  the saved plan does not carry the declarations. A created table's comment is
  not read back separately.
- **Pull:** one `descriptions` batch part over the tables the pull reads
  (an extension member's comment is never read; a partition's is its own, and
  the columns of a partition are its parent's, so their comments are not read).
  A row that cannot be decoded is an error, not "no comment". The `pg_description`
  coverage row is held for these kinds, and the S11 notice excludes them, so it
  names only the kinds not yet held (indexes, constraints, types, modules).

Formats: plan 72 (a plan with a `SetComment` is unreadable to an older build,
which refuses it by version); a plan with no comment change serialises as
before. The state snapshot is unchanged (Table and Column already carry
`description`). Schema set 104 adds a partition entry's own `description:` to
the declaration schema: a partition takes no comment from its parent, so its
comment is written under its entry and read back as the partition's own. No
published document names a `Change`, so the plan version is the only other
format that moved.

<a id="dec-2717-1"></a>

**DEC-2717.1. What each engine does with each kind of object is one table in
code, and STATUS.md's kind tables are rendered from it (#2717).** Which kinds
are declared, which the PostgreSQL census names and which nothing reads was
written only as prose in `docs/STATUS.md`, for PostgreSQL only, and no test or
script read that file. The census names its kinds as string literals inside one
query, so a kind added there, or a declaration the loader started to accept,
changed what pbps does with no document forced to follow.

`pbps_dialect::support` holds one record per engine and kind, with a tier:
managed, partly held, named, silent, or not read. Tests in
`crates/pbps-pg/tests/support_table.rs` tie it three ways. The kinds read from
the census query's text equal the kinds the records name, in both directions.
The leading keys the loader lists equal the declared records, in order. The
STATUS.md tables between `generated` comments equal the rendering, and
`PBPS_REGENERATE_STATUS=1` rewrites them.

In code and not a data file, for `pull_coverage`'s reason (DEC-168.1): the
tests read it with no parser, and a record is checked by the compiler. The list
of named *properties* stays prose; `pull_coverage` already covers properties
column by column, and its rows are not object kinds.

The SQL Server rows are the first statement of what that pull does not read
(sequences, synonyms, table types, security policies, database-level DDL
triggers). They were read from its queries, not measured on an engine, and the
section says so; #2794 measures them and adds a census.

Rejected: reporting the tier in `doctor`. `doctor` runs the same validation as
`validate`, which already refuses a declaration the project's engine does not
hold, so the report would read "managed" for every project that loads, and
putting the table in `doctor`'s data would change the published envelope for
no reader. Also rejected: wording the census and limitation messages from the
table, which would change pinned output and add no information.

Not tied mechanically: that an engine marked `refused` for a declaration
really refuses it. Each dialect's validation tests pin that separately.

<a id="dec-2721-1"></a>

**DEC-2721.1. A standalone sequence is held, declared and pulled, its current value is never schema, and nothing plans one yet.**
A sequence no column owns was named by the census and left out of the pull, and a column
defaulting from one was refused as a limitation, so a pulled project could not be
bootstrapped: its table's default named an object the declarations did not hold (#2721).
This part reads and declares them; the limitation on a table default stays until a plan can
create the sequence before the table that calls it. Creating, dropping, altering and renaming
one arrive in the parts that follow, and SQL Server's sequences in the last.

- **A model kind of its own.** `Schema.sequences` is keyed by the sequence's name and holds
  `Sequence { ty, start, increment, options }`, with the `SequenceOptions` a column's sequence
  already has: a bound is `None` where it is the engine's for the type and direction. One
  file per sequence, `<schema>.<name>.sequence.yml`, leading key `sequence:`. A sequence and a
  table share PostgreSQL's relation namespace, so `validate` refuses a table or a view of the
  same name, and the file name cannot collide with a table's (a dot inside a name is encoded).
  There is no owner field: role ownership is not modelled anywhere.
- **The current value is not schema.** `last_value` and `is_called` change on every `nextval`;
  anything that read them into the model, an identity, a checksum or a comparison would make
  each insert a change. The pull reads `pg_sequence` only, never `pg_sequences`, and its query is
  tested to name neither column. `start` is where a restart would begin, which a later plan will
  state without a `RESTART`; no part of a plan moves a counter. A test advances the sequence and
  requires an empty plan.
- **What is held.** A permanent sequence in a project's schema, owned by no column and by no
  package, with no `.` in its schema or name. One a column owns (`OWNED BY`, an identity, a
  `serial`) is part of that column, as before. An `UNLOGGED` sequence and a package's are not
  held and stay named by the census; a temporary sequence belongs to one session and is already
  outside the census (DEC-2681.1). One SQL text decides "held" for the pull and the census, so
  a sequence is named exactly when it is not read.
- **What goes away, and what stays.** For a held sequence the census notice is gone, in the
  catalog read: the sequence is read and declared. It is not conditional on the declarations,
  because the catalog read is one function of the database that every connected command
  shares, and the declarations are known to none of them; a held sequence the project does not
  declare is, like a text search object (DEC-2728.1), not this project's. **The limitation on
  a table default stays.** "Defaults from the sequence ..., which it does not own" is still
  raised for a column whose default calls a standalone sequence, held or not, because nothing
  yet orders the sequence's creation before the table that calls it. A first cut lifted it for
  a held sequence, and a rehearsal then rebuilt the table on a scratch that lacked the
  sequence (which the differ cannot yet create) and refused a plan that was valid: behaviour
  must be as before wherever something is built from nothing. The part that creates a
  sequence lifts the limitation, with the ordering edge that makes it true. The table is
  carried with the limitation as before, and a managed table with it refuses plans by name.
- **Validation** (`pbps-pg`, offline): a smallint, integer or bigint, with the engine's own
  rules for the start, the increment and the options as a column's sequence has them (a bound
  spelled as its default is refused so each sequence has one spelling), and a name the engine
  would not truncate, in a schema the pull reads (the table's and the type's check, and
  nothing a dotted name could spell). **What the pull reads always validates**: held means
  held, and nothing between the read and the written files drops a sequence silently. The one
  rule the first cut had that the engine does not share, a step larger than the type's span
  (the engine accepts `smallint INCREMENT BY 40000`; it hands out its start and then
  refuses), is not made for a standalone sequence: refusing it would have made a pulled
  declaration fail `validate`. A
  declaration the dialect does refuse is still left out of a pull by name, with the consequence
  for the defaults that call it, as for any object. SQL Server refuses the file by name
  (`validate_sequence`), so it is never ignored.
- **The differ refuses every difference by name**, attribute by attribute, as it did for
  exclusions and text search: a declared sequence the target lacks, or holds with another type,
  start, increment, bound, cycle or cache. There is no `Change` and no plan bump. A sequence the
  target has and the declarations do not is left alone.
- **No identity record yet, so no drift.** A new `UidKind::Sequence` (`q_`) exists so that a
  rename can be recorded intent, but the section of the identity mapping and the tree file that
  hold it arrive with the part that creates a sequence: until something can mint one, an
  identity would be dead state. The scoped read therefore keeps every sequence the database
  holds, and the state checksum leaves them out, for the reason DEC-2728.1 gives: one the
  recorded state does not hold would otherwise read as drift on every database that had a
  sequence before they were held. The snapshot records the ones the declarations name (state 49).
- **What "managed" means for a sequence.** A sequence is a kind held by name only
  (DEC-2855.1), so the one rule in `pbps-model` (`name_only.rs`) decides every consumer: a
  held sequence that is neither declared nor recorded is not this project's. It is left out of
  the compared form (`Schema::compared_with`, `recorded_matches`), out of the recorded form
  (`as_recorded` for a recording from a read, `as_recorded_after_apply` for an apply, which
  carries the previous record forward because no plan can change one) and out of the buildable
  form (`buildable`, for a rehearsal, a resolver run and the differ from nothing), and a
  recorded one that is gone or changed is one sentence of the one drift report
  (`Schema::name_only_drift`: "sequence `app.x` was recorded and is no longer in the
  database", "... differs from the definition recorded for it"). The differ walks the new side
  only, which is why the report is not the differ's. A sequence names an integer type, which
  `NameOnly::spelled` puts in the dialect's spelling so a declaration's `int` and a catalog's
  `integer` are one compared form. **This replaces a first cut with its own projection**
  (`keep_only_named_unidentified`, `unidentified_drift`, `carry_unidentified_from`,
  `without_unplanned_kinds`), which review rounds on this issue showed to be the same
  mistake text search had made, at fourteen call sites. One difference followed from taking
  the common rule: a changed recorded sequence is reported as differing from its recorded
  definition and no longer attribute by attribute, since the one report carries no
  per-kind detail; `pbps plan` still says which attribute differs when the declarations and
  the target disagree.
- **One namespace.** A sequence shares its schema's relation namespace with tables, views,
  indexes and the indexes behind named keys, so its name is claimed in the one rule that
  compares those (`pbps_dialect::check_index_names`), not in a rule of its own. A sequence
  and an index or key of one name in one schema are refused with that rule's message; in two
  schemas they are not.
- **One predicate, with the namespace in it.** The exclusion of system and `pg_*` schemas is
  in the predicate the pull and the census share, and the pull's
  query carries no filter of its own, so neither can call a sequence model-owned that
  the pull does not declare. `validate` asks the same question of a declaration's schema in Rust
  (`schema_is_held`, the table's `a_projects_schema` and no dot), and a live test puts the two
  to the engine side by side on every schema the cluster has.
- **Coverage (#168).** `pg_sequence` was already held per column; the census row for a
  standalone sequence is now held by the same macro the pull uses.

Formats: state moves to 49 (a snapshot may hold `sequences`; an older one truthfully holds
none), and schema set 109 gains the `sequence:` file kind in the declaration schema. The plan
does not move, and neither does the identity file.

<a id="dec-2728-2"></a>

**DEC-2728.2. A text search configuration or dictionary is created and dropped by recorded identity; a change to a standing one is still refused by name.**
Part B of #2728. The model, loader and pull are DEC-2728.1's; this part plans
them, so a declaration of `app.docs` and the index that names it by a literal
reach an empty database in one plan.

- **Identity.** `UidKind::Search` (`s_`) and an ids section `search`, a compatible
  evolution under ids version 1 as `types` and `extensions` were. Resolution
  follows the packages' rule, not the types': no rename is inferred, and a
  vanished object needs `pbps drop-search "config app.docs" --reason ...`
  (`--drop-search` in an `intent` batch) or it is a `DropSearchNeedsReason`
  blocker. The argument is the canonical `SearchRef` spelling, which the ids
  files and the plan print. A connected plan names that blocker beside a table's
  or any other: the baseline's removals of packages and search objects are read
  even when the resolver is already blocked, so the remedies come in one answer.
- **Drift.** The identities arrive, so the state checksum takes the text search
  objects an identity names in and still leaves out the rest (DEC-2728.1 deferred
  this): a managed object that changed after a plan was approved fails apply's
  baseline guard, and one only the database holds is not drift. A state that
  recorded no search identity hashes as it did, so no recorded checksum moves and
  no format number is needed. A NUL in a dictionary option name or value, the only
  free text these objects emit, is refused at validation by name.
- **Held by name.** The kind stays in `NameOnly` (DEC-2855.1): no plan alters one,
  and the record, the compared form and the drift report are the ones the
  kind already has, so this change keeps no copy of them. What a plan does to one
  joins that path in two places only. An apply records an object exactly when
  its identity is held and the database holds it (`as_recorded_after_apply` takes
  the identities as the database holds them: the plan's for a finished apply, the
  statement loop's for a staged checkpoint), so a created object is recorded once
  its create ran, a dropped one is gone once its drop ran, and a declaration that
  adopts a matching object, which makes no change, records it with its new
  identity; an object the previous record holds keeps its recorded definition,
  except one the plan creates, which takes the read-back's (a resumed staged
  create has the checkpoint's half-made one as its previous record). The
  buildable form keeps the objects an identity names, where it left out every one
  before (`buildable` takes the identities). The kind leaves `NameOnly` when a
  plan can alter one, and `refuse_pinned_movement` gains its rule then.
- **Changes.** `CreateSearch` and `DropSearch` carry the whole definition, as
  `CreateType` does, in the `search` family of `change_family!`; they join
  `catalog_change!` (`CatalogObject::Search`). A create is none in risk class; a
  drop is `destructive`. A standing object that differs, or that moved name, is
  refused by name (parts C and D). A mapping to a dictionary that is neither
  declared, nor in `pg_catalog`, nor in the schema of a declared package is
  refused when the plan is made against the database and does not hold it, and
  offline, where the baseline only stands for the target, it is an advisory on
  the create's plan line (`unresolved`) that the plan against the database
  settles.
- **References.** A reference resolves only to a dictionary the plan keeps: one the
  plan drops is refused at plan by name, offline and connected alike, whether a new
  configuration or a standing one maps it (the create runs before the drop, and
  `RESTRICT` fails while anything maps it). The pull holds a parser and a template by
  the same name test `validate` applies, one definition (`builtin_parser!`,
  `builtin_templates!`) that the pull's SQL, the census and `validate` all read; a
  `pg_catalog` parser or template outside it is a limitation, left out and named.
  An object retired and declared again before its drop reached the target (the
  declarations carry a new identity for a name the base holds under another) is
  refused by name, as a package is: drop it in one plan, declare it in the next.
- **Order.** A search object's rank is its depth among the objects it uses, composed
  with the package floor: one that waits for a package starts at the floor, and what
  maps it sits one rank behind.
  A domain whose check or default names a configuration the plan creates by a literal
  (`'app.docs'::regconfig`) ranks behind every created search object, found by the
  literal scan the scratch order uses (`may_call`); a plan whose domains name none
  leaves them where they were.
- **Identities.** Every uid reservation (observed identities, the project-wide pool)
  holds the search uids, as it holds a type's.
- **Names.** A search object's name is a qualified name without a type's array-name
  rule, so a part may start with an underscore (`app._words`): it has no array type to
  be mistaken for. The scratch bootstrap of a target builds only the objects an
  identity names, as it builds only the types, packages and tables one names.
  An object is refused by name in a schema the pull never reads (`pg_catalog`,
  `information_schema`, `pg_*`: `catalog::a_projects_schema`, the test types, tables and
  modules share). A thesaurus's `dictionary` option must be `schema.name`: the engine
  resolves a bare name by the search path of whoever uses it, so the create order and the
  drop guard could not see the edge. The loader refuses it with that remedy, and the pull
  leaves such a thesaurus out with the configurations that map it, naming the fix.
- **Packages.** A configuration that maps a dictionary a package provides waits for
  the plan's create of that package (`package_input`, the rule that serves a type or
  an operator class a package provides), and ranks behind the packages in the draft as
  a domain does. A package's drop carries the configurations the plan retires with it
  (`DropExtension.search_releases`, beside `releases` and `index_releases`) and waits
  for them, where the target reports them as blockers; one the plan keeps is refused
  by name.
- **Emit.** A dictionary is one `CREATE TEXT SEARCH DICTIONARY` with its options
  as quoted values. A configuration is its `CREATE` and one `ADD MAPPING` per
  group of token types that share their dictionaries; the catalog's order is
  `(token type, position)` whatever the order of groups (measured). A drop is
  `DROP TEXT SEARCH ... RESTRICT`, with no `IF EXISTS`. Every name is qualified.
  The first statement carries the uid, so a staged apply records identity per
  statement. An option that reads a server file (`dictfile`, `afffile`,
  `stopwords`, `synonyms`) is an advisory on the plan line; there is no policy
  rule for it (a rule id would change the published policy schema).
- **Order.** Class 7, with the types and before tables, and class 18, with the
  type drops. A depth rank makes a dictionary precede the configuration that maps
  it (and a thesaurus's sub-dictionary named qualified in its `dictionary` option)
  and the reverse for drops; `Is(Search, Final)` and `Absent(Search)` state the same
  in the effects. The scratch rules add the literal edge: a created object precedes
  every change whose text names it, found by `may_call`, which reads string
  literals as OID-alias names (DEC-1364.1) and, since #2436, a delimited name as
  one whole name. The name slots are one namespace per kind and schema, apart from
  the types'.
- **Saved plans** are admitted only if a create's uid is recorded under its name
  and a drop's uid is not.
- **SQL Server** keeps A's refusal at validation; its emit also refuses.
- **Externals.** An externals file that creates a declared configuration or
  dictionary is refused by the existing "which is in the managed set" rule of
  `staged::compare`, now that `Managed` names the two catalogs.

Formats: plan 79 (an older build refuses the new changes); ids file: the
compatible `search` section, version unchanged; state: none, since A's state 42
already serialises `Schema.search`; schema set: none, since a plan's changes are not in
the published schemas (regenerated, only the version stamp differed).

<a id="dec-2950-6"></a>

**DEC-2950.6. The SQLite reader takes every fact a pragma reports from the pragma, tokenizes the stored `CREATE` text of a table only for what no pragma reports, checks the two against each other, and refuses text it does not fully recognise (#2950).** `sqlite_schema.sql` is the one place SQLite keeps a constraint's name, a CHECK expression, a default as it was written, and the markers of what the model cannot hold in a table. `crates/pbps-sqlite/src/catalog/text.rs` reads exactly that and nothing a pragma says: the reader (the next part of the item) takes columns, types, `NOT NULL`, key columns, index keys, foreign-key rows and the table flags from the pragmas.

- **The two-source rule.** Where a pragma and the text can both say a fact, they must agree, and a table on which they do not is **not read**: it is left out, a warning and a limitation name it, and the foreign keys of other tables that name it are left out with it. The comparisons: column names and order; the primary key's columns against the `pk` ordinals; each `UNIQUE` against a `u` or `pk` index (identical constraints, and one equal to the primary key, share one index, measured, so the text is the source of the constraint set and the pragma proves each exists); the foreign-key clauses in reverse text order against the rows grouped by `id` (ids descend in text order); a default with one outer parenthesis pair removed against `dflt_value`; `NOT NULL`; the generated flag against `hidden`. The tests run this comparison (`facts::agree`) on every corpus table and on every table the mutations make; the reader will run the same on every table.
- **The subset** is stated in the module's documentation and is total: a table in the shapes the engine stores, with a name in any of the four quote forms, layout and comments anywhere between tokens, and the shapes `ALTER TABLE` leaves (`ADD COLUMN` inserted after the last column, `ADD CONSTRAINT` appended, `RENAME` quoting names, `DROP COLUMN` removing a definition). A column's type is skipped, not read: it ends at the first word that starts a constraint, which rests on item 2's measurement that every reserved word and the eight words the grammar takes as names but never inside a type (`cross full indexed inner left natural outer right`) cannot be a word of a type. An expression is opaque but balanced: its extent is found over `lexis` (a comment ends at the first `*/`, only ASCII white space separates tokens, a parenthesis in a string, a name or a comment does not count) and its text is returned verbatim with only the white space at its ends removed. A default is held to the rule the dialect applies to a declared default.
- **Markers are data.** `STRICT`, `WITHOUT ROWID`, `AUTOINCREMENT`, a column's `COLLATE`, a key's `COLLATE` and direction, `ON CONFLICT`, `DEFERRABLE`, `INITIALLY`, `MATCH`, `GENERATED`/`AS (..)` are each reported, with exactly where (the table, a column, a constraint, a key position). The tokenizer never drops one, and never decides what it means: the reader reads around each with a warning and a limitation (the other engines' pattern).
- **An unnamed constraint has no name and none is invented here**, and a column with no type words has none; the reader decides both.
- **Everything else is `Unread`**, which names the object and what was not understood, with the object and the text near the cause escaped. Valid SQLite outside the subset is pinned as refused (a bare identifier or a double-quoted word as a default, a comment between a default's sign and its number, a dangling `CONSTRAINT name`, `NOT DEFERRABLE` after a type).

Rejected:
- **Guessing at text that is not understood**, or reading what remains of it: a read that shortens a table is silent.
- **Reading the type or the key columns from the text**: the pragmas have them, and a second reading is a second chance to differ.
- **Re-rendering an expression**: the engine compares what it stored.

Pinned by three oracles against the engine in both directions (the pragmas, `ALTER TABLE .. DROP CONSTRAINT` by name, and the rows the engine refuses), a corpus of about 290 tables, local edits of that corpus (a comment or layout at every token boundary, the case of every word, a feature added to a column or the table), every prefix and every single-character deletion of every table text fed in, random sequences of the `ALTER` forms with the stored text tokenized after every step, and a table of what is refused.

<a id="dec-2950-7"></a>

**DEC-2950.7. SQLite's index and view texts are read by the same tokenizer, and a view's body and an index's predicate run to the end of the stored text, comments included (#2950).** DEC-2950.6 states the rule for a table's text; this entry adds the two other objects whose `sqlite_schema.sql` holds a fact no pragma reports, a partial index's predicate and a view's body.

- **The subset.** An index is `CREATE [UNIQUE] INDEX name ON name ( entry, .. ) [WHERE expr]`; a view is `CREATE VIEW name [( name, .. )] AS body`. The tokenizer returns the index's name, table, uniqueness, the **number** of entries (an entry is a column, an expression, a collation and a direction, and the pragma says which, so it is counted at the top level of the parentheses and not read) and its predicate; and the view's name, its column list if it has one (the model has nowhere to put the names, so a view with one is the reader's to leave alone) and its body. A `TEMP` view and a table made `AS SELECT` are not stored in `main` that way and are refused. A `;`, an unclosed quote or comment, an empty entry, a `WHERE` or an `AS` with nothing after it are refused by name, as for a table.
- **The tail rule, measured.** Run on 3.54.1, the engine keeps a comment that follows the last token of a view or a partial index (`-- note`, `/* why */`, a comment on its own line), a comment right after the `AS` or the `WHERE`, and one before `WHERE`; it drops the `;` that ends the statement and whatever follows it, the white space after a view's last token, and nothing else (an index keeps a trailing newline). It drops a comment after a table's closing parenthesis, which is why a table's text has no such tail. So the predicate and the body are everything stored **after the end of the `WHERE` or `AS` token, to the end of the stored text**, with only the white space at the two ends removed: not from the first token to the last, which would cut a comment the engine kept and that the emitter writes whole. Counting parentheses is for a table's constraints; here nothing needs it, and a body or a predicate is never read inside.
- **Pinned both ways.** For ten shapes of view and nine of index (a line comment and a block comment at the end, a comment on its own line, a comment right after the token, comments at both ends, a terminating `;`, a comment after the `;`, white space at both ends) the text read equals the expected text and the stored text ends with it; the text written back as the emitter writes it (a newline after a trailing `--` comment) is stored again and reads to the same text, a fixed point; and every prefix and single-character deletion of every corpus text is answered, with the stored text agreeing with the pragmas wherever the engine takes it.

Rejected:
- **Taking the text from the first token to the last.** The engine's comments after the last token are lost, so a view that ends in one reads differently from the declaration that wrote it.
- **Reading inside the body or the predicate.** An expression is opaque in this tokenizer; a view's body is a whole statement.

<a id="dec-2950-9"></a>

**DEC-2950.9. A name the reader gives an unnamed constraint is reserved and changed only by the rebuild, a definition is compared by SQLite's own lexis, and a column's type words are cross-checked with its pragma type (#2950).** Three rules the SQLite reader rests on, each pinned on the engine; the reader that uses them comes in the next part of the item.
- **The prefix `__pbps_unnamed_` is reserved.** The model keys a check, a unique constraint and a foreign key by name, and SQLite lets a file leave them unnamed, so the reader gives each a stable name that starts with it. A declared constraint (a primary key's name included) may not start with it, in any ASCII case, as SQLite folds names: validation refuses it by name, as it does `__pbps_rename_`. Without the rule a declaration could name a constraint the file never had. The engine takes such a name (measured), so the rule is ours and not SQLite's.
- **A synthetic name is not one SQLite holds.** `ALTER TABLE .. DROP CONSTRAINT` by it finds nothing (measured, for a check and a foreign key), and `ADD CONSTRAINT` under it is refused by the same validation. The emitter answers `DROP CONSTRAINT` of such a name with the table rebuild (item 8), which names the constraint, and writes no statement.
- **A definition is compared by SQLite's lexis (`Sqlite::normalize_definition`).** The shared scanner ends a `--` comment at `\r` and nests block comments; SQLite ends it at `\n` only and ends a block comment at its first `*/` (measured: `SELECT 1 --c\r + 1` and `SELECT 1 --c\n + 1` answer differently, `SELECT 1 /* a /* b */ + 1` runs and `.. + 1 */` is refused). Two bodies the engine runs differently must never compare equal, so the dialect uses `lexis::layout`: white space between tokens collapses to one space and the edges lose theirs; strings and quoted names are data; a comment keeps its words and loses its layout; the line ending that stops a `--` comment is kept; case is kept. `lexis::canonical` is the comparison form of an expression (comments gone, code in ASCII lower case, strings and quoted names kept as written because SQLite reads a double-quoted run that names no column as a string, no space beside a parenthesis or a comma), the input to the digest of a synthetic name, and never what the reader returns.
- **A column's type words are checked against its pragma type.** `pragma_table_xinfo` reports the type `''` for a column with no type and for one declared with a quoted empty name (`a ""`, `a ''`, `` a `` ``, `a []`), and they differ: the first has BLOB affinity and the second NUMERIC (measured). The tokenizer reports, per column, whether the text has any type words, and `agree` refuses a column on which the two disagree in either direction; the table is then not read, as for any disagreement of DEC-2950.6. `agree` and the pragma readers now live in production (`catalog/facts.rs`) and read a NULL as absent and a value of another type as an error; a table that is not there is its own answer, never empty facts, and it is looked up as SQLite compares names.

Rejected:
- **Reading the pragma type alone.** It cannot tell no type from an empty name, and reading the second as the first would write it back as a different column.
- **Folding case in a definition.** A view's text is compared as stored; a name's case in a body is the name's, and a literal's is data.
- **Dropping a synthetic name with a statement.** SQLite would refuse it, or a later change of the file's own name would make it find another constraint.

<a id="dec-2950-10"></a>

**DEC-2950.10. The SQLite reader is a raw read, a pure assembly and one read transaction; what it cannot read whole it leaves out by name, and an unnamed constraint is read under a name made of what it is (#2950).** `catalog::read_raw` runs the queries and decides nothing, `catalog::assemble` is a pure function of what was read, and `introspect` runs both inside one deferred transaction (`READ`): a writer is refused while it is open (measured, `database is locked`), so every query sees one snapshot, and the read takes no write lock. `introspect_within_transaction` is the same read inside a transaction the caller holds, for the closing read of an apply. Everything is decided in the order below, and nothing is silent.
- **A table that cannot be read whole is not read.** Its text is not understood (DEC-2950.6), the text and the pragmas disagree (a quoted empty type name among them, DEC-2950.9), a column's type is refused by `read_back` (a column really declared `untyped`, a blank quoted name, a type the dialect does not read), two constraints share a name in ASCII case folding, a name is one no declaration can write (empty, or holding NUL), or a constraint is named with the reserved prefix. It is left out, a warning and a limitation name it and why, and every foreign key of another table that names it is left out with its own note. The decision is made before any map that names a table is built, so no map describes a table that was refused. A virtual table is named and refused the same way, and its shadow tables are not reported.
- **What the model cannot hold is a warning and a limitation, and the table is read around it.** A table's `STRICT` and `WITHOUT ROWID`, a column's `COLLATE` and generated expression, and `AUTOINCREMENT` (the key is kept) change nothing the model declares. A constraint whose meaning the feature changes (a collation or a direction on a key, `ON CONFLICT`, `DEFERRABLE`, `INITIALLY`, `MATCH`) is left out and says so. An index with an expression key or a collation other than `BINARY` is left out. A trigger and a view with a column list are inventoried as unmanaged modules, never read.
- **An unnamed constraint is read under `__pbps_unnamed_<kind>_<digest>`** (the prefix is DEC-2950.9) with one warning per table. The digest is the 64-bit FNV-1a, in 16 hex digits, of `<kind> NUL <content>`: a check's content is `lexis::canonical` of its expression, a unique constraint's its columns, a foreign key's its columns, parent table, parent columns and actions (`no action` for none), each as the table spells them and joined by a control character. It is a function of what the constraint is, never of its position, so adding, removing or reordering another constraint renames nothing, and a column or table constraint of the same text is one constraint. Identical ones are kept, each under the first one's name and `_2`, `_3` in the order written (measured: a repeated `CHECK` is stored and enforced twice, a repeated `UNIQUE` shares one index, a repeated foreign key is two pragma rows), so nothing is dropped and a later rebuild keeps what the file had. The digest is part of a name a declaration will carry and does not change; a test works it out independently and pins it.
- **Text is returned as stored.** A rename's added quotes are not undone. The one change is that an expression, a default or an index filter that ends in a `--` comment is closed with a line feed, as the emitter writes it, so what was read is a declaration the model's own validation accepts.
- **Outside `main` is named, not skipped.** The tables and views of an attached database and the objects of `temp` (indexes and triggers included) each get a warning that names them; `sqlite_*`, the ledger and the middle step of a case-only rename (a catalog notice) are not the file's schema.
- **A view's columns are never read.** The columns of a view that names what is gone are an error (measured), and a rollback after resolving one can leave the connection's schema unreliable, so a view is read from its text alone and an invalid one is still a module.
- **A table or view named like a pragma function is read like any other** (DEC-2994.1, which replaced the refusal this entry first made). `FROM pragma_table_list` resolves to a user table or view of that name first, in `main`, `temp` or an attached database, and answers its rows with no error (measured on SQLite 3.53.1; with an argument it fails with "is not a function"), so the reader asks the pragmas as statements, which no object takes the place of.
- **Absent, empty and unreadable are three answers.** An empty database is an empty result; a table the pragmas do not know is `None` and, for a table just listed in one snapshot, an error; text that is not UTF-8 is an error and never a missing object.
- **A key is read only as the key it is.** A primary key or a unique constraint over a column with a collation of its own compares by that collation (`a TEXT COLLATE NOCASE UNIQUE` holds `'a'` and `'A'` to be one value, measured), so it is left out with the note, as a key with a collation written on the key column is. Every part read is then held, alone on its table's columns, to the declaration's own rules (`validate::table`, and `validate::foreign_key_parents` for a foreign key, asked last of the keys still read), and a part they refuse is left out with their reason: a key or an index that names a column twice, a foreign key whose two sides differ in length or whose parent columns are not a key that is read. SQLite takes each of these, and a schema read is one a plan starts from, so what is read is a schema a declaration may say.

Rejected:
- **Names made of a position** (`unnamed_1`): another constraint added before it would rename it.
- **Dropping an identical constraint.** A rebuild would then write a table other than the file's.
- **Reading a table around a type it cannot hold.** A column read as another type is written back as another column.
- **Reading a view's columns for the model.** The model has nowhere to put them, and the read is unsafe on a broken view.

<a id="dec-2728-3"></a>

**DEC-2728.3. A standing text search configuration's mappings and dictionary's options are altered in place, and only when nothing stands on them that would keep the old behaviour.**
Part C of #2728. A declared object that the target holds with other mappings or options is
changed by `AlterSearchMapping` or `AlterSearchDictionary` under its recorded identity.
Both carry the whole `before` and `after` definition, so the emit finds the token types or
options that changed and the plan checksum pins what was compared.

- **Engine facts** (measured on 16.15 and 18.6, identical). `ALTER MAPPING FOR tok WITH
  d1, d2` replaces the list and keeps its order; on a token type that is not mapped it
  does nothing and says nothing, and `ADD MAPPING` on a mapped one fails on the unique
  key, so each token type gets the one verb that does what it says (`DROP`, `ALTER`,
  `ADD`). `ALTER TEXT SEARCH DICTIONARY d (opt = 'v')` merges, and `(opt)` with no value
  removes the option; a template that needs it (`snowball`'s `language`) refuses the
  removal. There is no `ALTER` form for a configuration's parser or a dictionary's
  template.
- **Refused by name:** a changed parser or template (the remedy is a new name and moving
  what uses it); a rename, which is part D.
- **Stale dependents.** Changing a mapping or an option does not rebuild an expression
  index, a stored generated column or a materialized view over the configuration, and a
  check over it keeps its validated rows: they keep answering with the old behaviour
  (measured: the index still holds `'dog':3 'run':1` after the mapping that produced
  `dogs`/`running` changed). So a change whose object has such a dependent is refused by
  name with the dependents listed and the remedy "declare the new behaviour under a new
  name and move the dependents, in two plans". A view, a plain default and a function are
  evaluated on use and are not dependents here. Planning the `REINDEX` and the recompute
  is a separate decision (question 5 of the design, no new risk class).
- **The census** is read from the target's catalog (`pbps_pg::search::stale_dependents`, the
  catalog walk of DEC-2728.4): an index, a constraint, a stored generated column's default and
  a materialized view's rule, over the object, and for a dictionary also over each
  configuration that maps it (`pg_depend`, and `pg_ts_config_map` for the mapping). The walk
  is recursive through what only reads at run time (a view, a function the catalog links): the
  catalog records a materialized view over a view as an edge to the view alone, so a direct
  read of the object's dependents missed it. A path is stale if it reaches a stored dependent,
  a read-only chain lists nothing, and the walk stops at a stored dependent (refreshing it
  recomputes what stands on it). A repeated node ends the walk, so a cycle among views and
  functions ends too (measured on 16 and 18). A thesaurus's sub-dictionary has no catalog edge
  (measured), so a dictionary also answers for the held dictionaries that name it in their
  options, which the model holds. The census is a hint of the connected plan, one entry per
  object the plan would alter, empty when nothing stands on it; an entry that is missing was
  not read, and an offline plan is refused for it, because the baseline cannot say what stands
  on the target now. Dependents the same plan drops still count: drop them in one plan and
  alter in the next. What the catalog cannot see into is DEC-2728.4's.
- **Order.** Class 7 beside `CreateSearch`, at the same depth rank, so it precedes every
  table, index and check created over it; the effects state `Exists` of the object and
  `Is(Final)` of each dictionary it now maps. A dictionary the plan drops is dropped in class
  18 after the configuration stopped mapping it; the drop waits (`Absent`) only for the
  configurations that go away or still map it.
- **A package's removal.** A configuration the plan keeps and alters so that it stops mapping
  a dictionary of a package the same plan drops frees the package, as one the plan drops does
  (`DropExtension.search_releases`). Measured on 16.15 and 18.6: `ALTER` or `DROP MAPPING` away
  from the dictionary, then `DROP EXTENSION` without `CASCADE`, succeeds; in the other order, or
  while any token type still maps it, the engine refuses. The alteration is class 7 and the
  drop class 18, so the order holds, and only a configuration the plan drops is waited for
  (`Absent`). The differ takes the dictionaries of the package to be the ones neither the
  project nor the target model holds, outside `pg_catalog`, in the package's schema: a "may"
  that errs toward refusing.
- **Risk.** An alteration is listed and gated like a create, and what the catalog proves
  stale is refused instead. What stands behind a node the catalog cannot see into carries
  `stale-results` (DEC-2728.4).
- **Recording.** The state keeps the object as the database holds it after the apply,
  as it does for a create; a previous record is not carried over a plan's own alteration.
  What is recorded is therefore held to the plan first (SPEC §7.6): the guard pins the
  object as a package an update changes is pinned, to the chain of definitions the plan
  passes through (DEC-2728.4). A change another session makes to the object while the
  statements run, to a token type or an option the plan does not touch as much as to one it
  does, is on no step of the chain, so the close refuses and rolls back (a staged run stops on
  the checkpoint), and the read-back is never taken as the alteration's result unchecked. A
  change between the plan and the apply is the baseline checksum's, which holds the objects an
  identity names.
- **Saved plans** are admitted only if the uid is recorded under the name, the object keeps its
  kind and its parser or template, and the new definition passes the dialect's checks.
- **SQL Server** refuses both at emit, as the create.

Formats: none moves. The changes are new `op` values of the plan, and under #2412 no change
before the first release writes a number (DEC-2412.2); the risk class `stale-results` and the
`opaque` field are named in DEC-2728.4.

<a id="dec-2728-4"></a>

**DEC-2728.4. The census reads the catalog and nothing else; what it cannot see into is a gated risk class, and the staged pin is the chain.**
Part C of #2728, after seven review rounds on #2922 (maintainer decision on #2926, option E).
The rounds found two classes. Each finding of the first was a new path from a stored
dependent to the object that the census had not followed (a view over a view, a string body that
names the object, a string wrapper of such a body, a view a body reads, a dictionary pbps does
not hold that names the object); each fix rebuilt one more kind of edge by matching names in
text, and the set of kinds is not finite (dictionary options, thesaurus files, `EXECUTE`,
`format`, other procedural languages, casts). "No edge seen" was read as "no edge", which is
absent read as empty. The second class was the staged pin comparing whole definitions while a
mapping change of several statements passes through intermediate ones.

- **The walk is the catalog's.** `pg_depend` through views, view rules, `BEGIN ATOMIC`
  bodies and user-defined operators (a stored dependent that uses an operator records the
  operator and not the function behind it, for a materialized view, an index expression and a
  generated column alike, so the operator's own edge to its function is followed; measured on
  16.15 and 18.6, and a cast records its function directly, so it needs no arm), plus
  `pg_ts_config_map` for a dictionary's configurations, and the held model's
  dictionaries that name a dictionary in their options. Nothing reads a function's text: the
  name matching (`may_call` over bodies, the call and view closure, the name sets) is gone.
- **A stored dependent the catalog proves** (an expression index, a stored generated column,
  a validated check, a materialized view that reaches the object through catalog edges) is
  refused by name, with DEC-2728.3's remedy: its stored values are certainly computed under the
  old behaviour.
- **Opaque nodes are a gated class, not a refusal.** A node the catalog cannot see into is one
  of: a function with a text body (a `LANGUAGE sql` string body, or a procedural language;
  `prosqlbody IS NULL` and not `internal` or `c`, outside `pg_catalog` and
  `information_schema`), which a stored dependent reaches through the catalog's edges; and a
  dictionary the model does not hold (a template, an owner or an option text it does not read)
  whose options cannot be read, or name the object or another such dictionary, which the
  engine records no edge for. A stored dependent behind such a node is listed with the node and
  the reason, and the alteration carries `stale-results`, which `apply` needs in `--allow`.
  The class is an approval-policy boundary: the operator has read which stored results may be
  stale. It is not a claim that they are not. The list is on the change (`opaque`), so the
  plan's checksum pins it, a saved plan's risks are derived from it, and a plan edited to drop
  a line changes its checksum. An opaque node with no stored dependent behind it carries
  nothing. A stored dependent the catalog already proves is listed once, as refused.
  Without the text read, the function lines are the same for every object altered in the
  database: any stored dependent that calls a text-bodied function gates every alteration. This
  is the price of not guessing, and the two-plan remedy of DEC-2728.3 is the way to avoid it.
  A function in `c` or `internal` outside `pg_catalog` is not listed: it has no text to read,
  and the maintainer's list does not name it.
- **The pin is the chain** (SPEC §7.6), as for a package an update changes. The definitions
  an alteration passes through come from the steps the emit runs (`mapping_steps`: drop the
  token types given up, alter the changed ones, add the new ones, one statement per group
  that shares its dictionaries; a dictionary's options are one statement), so a checkpoint is
  judged against exactly what the statements do. Before its statement and at every checkpoint
  the object stands on the chain (the approved definition, the one after each statement, the
  one the plan writes); at the close it stands at the last.
- **Later, not here.** Recomputing what the catalog proves stale (`REINDEX`, `REFRESH`, option
  C of #2926) can be added for catalog-proven dependents without reopening the census.

Formats: none moves. The new class and field add values to the plan, and under #2412 a change
before the first release writes no number (DEC-2412.2).

<a id="dec-2994-1"></a>

**DEC-2994.1. The SQLite catalog pragmas are asked as statements, in one module, and no database is refused for a name (#2994).** A name in `FROM` is an ordinary table or view first, so `FROM pragma_table_list` beside an object of that name in `main`, `temp` or an attached database answers the object's rows with no error, and with an argument fails with "is not a function" (measured again on the bundled 3.54.1). DEC-2950.10 refused such a database, which is a valid one. `PRAGMA main.table_list` is not a name in `FROM`: with a namesake of every catalog function in each of the three places, and in another case, every statement answered what it answers without them (measured). `pragma.rs` therefore asks every catalog pragma in that form, for the reader, for the rehearsal's resolution pass (DEC-2950.16) and for the ledger's foreign-key check, the refusal is gone, and a namesake is read as the table or view it is.
- **The schema is always written.** Unqualified, `PRAGMA table_xinfo("t")` answers for a `TEMP` table `t` before the file's (measured). Only the listing of what is outside `main` is asked unqualified, because `PRAGMA table_list` then lists every schema.
- **The name is written into the statement, quoted as an identifier.** A pragma takes no bound parameter. Measured with 26 names (each kind of quote, keywords, digits, a line feed, comment openers, a parenthesis, the empty name): each reads its own table. The empty name is written `""`, a name holding NUL is an error and never a question about another object, and the pragma compares names as SQLite does, in ASCII case folding.
- **Filter and order are the caller's.** A statement takes no `WHERE` and no `ORDER BY`, and its own order is not the one the queries asked for (measured: `table_list` in no order of names, `index_list` by `seq`, `foreign_key_list` by `id` ascending). Each caller filters in Rust and sorts with `pragma::sorted` by the key its query ordered by, a name in byte order, which is `BINARY`, so what is read and the order it is reported in do not move.
- **Columns are read by position**, each named by a constant. A row with fewer columns or a value of another type is the row accessor's error, never a default.
- **No row from a pragma asked with no argument is an error.** A library that does not know a pragma answers no row and no error (measured with a name no library has). `table_list` always holds `sqlite_schema` and `database_list` always holds `main`, so no row from either is never an empty database. The version floor (3.37, DEC-2950.4) is still asked before the first of them.

Rejected:
- **Keeping the refusal.** It refuses a database every statement reads correctly, for the name of one of its objects.
- **A statement at each place that reads.** Three readers would each repeat the schema, the quoting and the empty answer, and the rule that failed here (one of them asked the function form) is one a single module cannot break in part.
- **Ordering inside the module.** Each pragma's callers order by another key (`cid`, `seqno`, `id` descending then `seq`, the name), and the rehearsal reports in the reader's order.

Formats: none moves.

<a id="dec-2728-5"></a>

**DEC-2728.5. A text search configuration or dictionary is renamed by recorded identity, within its schema, as one `ALTER ... RENAME TO`, and text that names the old name is not followed (#2728 PR D).**
`renamed_from:` in the file (or `pbps intent --rename-search`, never a prompt: search identity
is never inferred, DEC-2728.2) moves the recorded identity to the new name. The change is
`RenameSearch`, class 1 like a type's, gated as `rename`; it carries the definition that
stands, so the plan's checksum pins what was compared.

- **Engine facts** (measured on 16.15 and 18.6, identical; kept as assertions in
  `text_search2728_rename`). The rename keeps the object's oid, needs ownership and `CREATE`
  on the schema, and holds an `AccessExclusiveLock` on the object only (no lock on a table
  that uses it; a concurrent `to_tsvector` and an `INSERT` are not blocked). A name is
  occupied only by an object of the same kind in the schema (42710): the same name of the
  other kind, or of a type, is free. A direct swap is refused and a swap through a third
  name works; a rename into a dropped object's name works only after the drop. There is no
  `RENAME TO other.name`: a move is `SET SCHEMA`, which is not planned.
- **What follows by oid, and what does not.** A mapping, an expression index, a stored
  generated column, a check, a column default, a view, a materialized view and a `BEGIN
  ATOMIC` body keep working and are read back with the new name. A function whose body is
  text (`to_tsvector('app.docs', $1)`) fails at its first call, a thesaurus's `dictionary`
  option keeps the old name (no catalog edge, DEC-2728.3) and fails when used, and a
  `default_text_search_config` set on a database or role keeps it (a session then starts with a
  warning and the engine's default). The plan line says so: `text that names app.docs is not
  followed: a function body, a default_text_search_config setting, an application`. No new
  risk class and no refusal: `stale-results` means stored results may be stale (DEC-2728.4),
  which a rename never causes, and the catalog cannot see text.
- **A dependent's own text is the user's to update, and the plan holds the table to it.** A
  dependent declared with the new spelling is, to the differ, a changed expression: it plans
  the generated column's `SET EXPRESSION` (a rewrite, `narrowing`, and PostgreSQL 17 or later; 16
  refuses it by name), a check's drop and add and an index rebuild, each under its own class.
  This is correct and wasteful, and normalising a literal name through the plan's renames
  is a general facility that is its own issue. A rename that leaves the dependents' text
  alone is rolled back at the end of the apply ("moved while this plan was running"): the
  table reads the new name where the plan was approved over the old. Nothing is silently
  broken.
- **Refused by name, with the remedy:** a rename that also changes the object (rename in one
  plan, change in the next: the census, the staged pin chain and the saved plan's admission
  each key an object on one name); a rename into another schema; a held thesaurus that
  names the dictionary in its option (declare the new one and move the thesaurus, in two plans;
  a thesaurus the plan drops is no obstacle); a rename cycle in an ids file; a chain or swap
  through the declarations (the target is still declared, `RenameTargetExists`); a
  configuration that still maps the old name of a dictionary the plan renames.
- **A configuration over a renamed dictionary is the same configuration.** The baseline is read
  with the dictionary names the plan renames spelled the new way, so the dictionary's
  rename plans no mapping change, and a real mapping change beside it is an alteration whose
  `before` carries the new spelling. The recorded definition of such a configuration is
  respelled the same way when the rename has run (otherwise the record reads as drift),
  and the pin on an alteration reads the object respelled, since before the rename runs the
  database still holds the old spelling.
- **A vacated name is free.** The "retired and declared again" refusal looks past a name its
  base object leaves by a rename, so a new object may take it; the rename runs first (class
  1 against 7 and its slot release). A chain recorded in the ids runs the rename out of a
  name before the one into it.
- **Identity.** A third resolver of the shape `resolve_types` and `resolve_roles` share, built
  from the same claim helpers and written beside them; folding the three into one is #3005, not
  this change. A pending rename is not a removal in the drop inventory.
- **Recording.** `after_applying` carries the previous record's definition from the old name to the
  new, including at a staged checkpoint where the identities may still hold the old name.

Rejected:
- **A refusal for a text dependent.** It would refuse the common safe case, and the catalog cannot see a body.
- **`SET SCHEMA` and an intermediate name.** It is plumbed through the dialect trait for types only; a move between schemas stays a drop and create.
- **Allowing a rename with a change in one plan.** It needs a second name per alteration in four places.

Formats: none moves. `rename_search` is a new `op` of the `search` family and `renamed_from` a new
declaration key; under #2412 a change before the first release writes no number (DEC-2412.2).

<a id="dec-2729-2"></a>

**DEC-2729.2. An index's `description` is held beside its definition, and
written again whenever the index is made again.** DEC-2729.1's rules apply to a
table's indexes on PostgreSQL: an ordinary table's, a partitioned parent's and a
partition's own.

- **Beside the definition, not in it.** The text is in
  `Table::part_descriptions`, keyed by the part's kind and name. Definition
  equality decides a rebuild, and the guard, the probes and an attach rehearsal
  compare definitions: a comment inside `Index` would make a comment edit a
  rebuild. A kind of part that holds no comment has no map, so a later kind adds
  a map, a `CommentTarget` arm and a catalog query arm.
- **Not held.** A partition's clone of its parent's index (the engine's own: a
  clone re-created by the parent's `ALTER COLUMN TYPE` takes the parent's
  comment on 16 and none on 18); the index behind a primary key, unique or
  exclusion constraint, whose comment is separate from the constraint's; a
  view's or materialized view's index, where the loader refuses `description`
  rather than drop it.
- **Made again means written again.** Measured on 16.15 and 18.6, a drop and a
  create lose an index's comment. A rename, a schema move, `REINDEX`, an
  in-place `ALTER COLUMN TYPE` (a rewriting one too, on a partitioned parent and
  on a partition's own index), `ALTER INDEX … SET`, detach and attach keep it.
  The differ writes the declared text for each index it adds, and a table
  rebuild writes it on the replacements. A later pass that drops and adds an
  index the differ never changed (a module's rebuild, a resolver's rebinding)
  is covered by one expansion rule, `order::part_comments`, rather than by each
  of those passes.
- **Ordering:** class 13, after that class's additions, and the operation
  requires its index in its last incarnation.
- **Statement:** `COMMENT ON INDEX "schema"."name"`, an index living in its
  table's schema. `CommentTarget::Index` carries the table's uid, an index
  having none.
- **Pull:** an `object_descriptions` batch part, each row tagged with the sort
  of part it is on. A row for a part the pull does not hold (a clone, a key's
  index) is given to nothing, and the S11 notice names it.
- **Closing guard:** as DEC-2729.1. A part's comment is kept between the reads
  unless the plan sets it; a part the plan makes again is not compared with the
  comment its predecessor had.
- **Never decides admissibility.** No comment makes an attach, a detach or a
  rebuild approval inadmissible (except one the declarations ask for outside a
  rebuilt tree, which that plan cannot write), and the close still holds the
  table's and each own index's comment across an attach or a detach.

No format number moves: no release exists (DEC-2412.3), and a state or plan with
no index comment serialises as before. The published declaration schema gains
`description` on an index.

<a id="dec-2729-3"></a>

**DEC-2729.3. A constraint's `description` is its comment on PostgreSQL, held
and written again as an index's is.** DEC-2729.2's rules apply to the primary
key, unique, foreign key, check and exclusion constraints of an ordinary table,
a partitioned parent, and a partition's own where the model holds the kind.

- **Beside the definition.** `Table::part_descriptions`, one map per kind. The
  primary key is keyed by its kind alone: a table has one, and a declaration may
  leave its name to the database.
- **Declaration.** `description:` in the mapping form of `primary_key`, a unique
  constraint, a foreign key and an exclusion constraint. A check is its
  expression, or `{expression:, description:}`. In both forms the expression is
  read by its YAML shape, so a plain scalar that YAML reads as a boolean or a
  number (`true`, `y`, `on`, `1`) arrives with its spelling gone and is refused;
  quoted, it is the expression's text. `pbps fmt` and `pull` write such text quoted.
- **Not held.** What a partition takes from its parent (a key's or foreign key's
  clone, an inherited check); the clone on a referencing table of a foreign key
  that references a partitioned table; a `NOT NULL` constraint, which
  PostgreSQL 18 holds with a comment of its own and 16 does not have; a domain's
  constraints. The S11 notice names them, and every other table constraint's
  comment the pull does not write: the assembly decides, so a constraint or a
  table it leaves out for any reason keeps its comment named (#3305).
- **Measured on 16.15 and 18.6.** A rewriting `ALTER COLUMN TYPE` (of the
  referenced key too), `SET LOGGED`/`UNLOGGED`, `VALIDATE CONSTRAINT`, `RENAME
  CONSTRAINT` and a column or table rename keep the comment. A drop and an add
  lose it, and `ADD CONSTRAINT … USING INDEX` does not take the index's. A
  partitioned parent's retype of a key's column makes the partitions' clones
  again without their comments, and keeps the parent's and a partition's own.
  `DETACH` keeps a former clone's comment, and `ATTACH` keeps that of a
  constraint it adopts. Partitioned exclusion constraints do not exist on 16.
- **Unread at a detach.** A partition's read holds neither its clones' comments
  nor its columns', so the plan that detaches it writes every comment the table
  declares on a column or on what was a clone, `""` as `IS NULL`; a text
  compared with nothing would leave the kept comment behind a successful apply
  (#3284). Indexes follow the same rule, and `--staged` has no room for those
  statements beside the `DETACH`.
- **Written again.** The differ writes the declared text after each add, a
  rename of a constraint being a drop and an add, and `order::part_comments` and
  the table rebuild cover the passes that add later (DEC-2729.2). The backing
  index's comment is separate and stays unheld.
- **Statement:** `COMMENT ON CONSTRAINT "name" ON "schema"."table"`. A primary
  key declared without a name has the name the database chose, so the statement
  is a `DO` block that reads it from `pg_constraint` and formats the command, as
  dropping such a key does. A table with no key makes the engine refuse it.

No format number moves: no release exists (DEC-2412.3). The published
declaration schema gains `description` on these constraints and the mapping form
of a check.

<a id="dec-3285-1"></a>

**DEC-3285.1. A part the read cannot hold is left out by name, and the table
stays, whether it is a plain table or a partition of a tree (#3285).**
Amends [DEC-2072.1](#dec-2072-1).

A managed tree that gained a hash index on a partition natively lost its
declarations on the next `pull --force`: the pass of DEC-2072.1 left out the
parent of any partition holding a limitation, the pull exited 2, and it asked
for `pbps drop-table` of tables the database still had. A plain table with the
same index was kept. One part the model cannot hold must not decide whether the
table is declared, so the rule is the plain table's for every table.

- **Measured on 16.15 and 18.6, at `origin/master` `49add0e9f`.** A plain table
  holding a hash, GIN-expression, `text_pattern_ops`, `NULLS NOT DISTINCT`,
  collated-expression or SP-GiST index is kept; the reader names the part,
  leaves it out and records a limitation. An exclusion or index under a class
  from a package is a different case: with the package managed
  (`--extension`) it is held, and `plan --db` says `No changes.`; unmanaged, it
  is left out with a warning by `leave_out_unmanaged_providers`
  (DEC-2447.14), which records no limitation. A partition's hash index took
  the tree out, as a managed tree and as a fresh pull.
- **Mechanism.** The reader names the part and records a limitation on the
  relation. `pull` writes the table and every part it holds. The limitation is
  inside the managed set once the identity file names the table, so `plan`,
  `baseline` and `snapshot` refuse by name and plan nothing, the index is never
  planned away, and the fresh pull's `baseline` does not record a schema that
  hides it. This is the existing mechanism for every plain table; the pass
  that left a tree out for a limitation is removed, and nothing else changes.
- **Not changed.** A partition whose own checks, indexes, exclusions or foreign
  keys `validate` refuses still takes its tree out (DEC-1577.1): the refusal
  names no single part to leave out. One reachable shape is a partition's own
  exclusion that the engine takes for its parent's clone (PostgreSQL 18).
- **Pinned by** `a_partition_with_a_limitation_keeps_its_tree` (unit) and, live
  on 16 and 18, `a_part_the_read_cannot_hold_leaves_the_part_out_and_keeps_the_table`:
  a managed tree and plain table gain a hash index and keep their files, the
  ordinary index stays declared, `plan --db` refuses by name with both indexes
  still in the database, a fresh pull keeps both and `baseline` refuses by
  name, and a table with nothing to leave out is written unchanged.

<a id="dec-2729-4"></a>

**DEC-2729.4. An enum's, a domain's and a domain check's `description` is its
comment on PostgreSQL.** DEC-2729.1's rules apply: managed only where declared,
`""` is no comment, never drift, and held by the closing guard.

- **Beside the definition.** `Schema::type_descriptions`, keyed by the type's
  name: the type's own text and one per domain check. A definition's equality
  decides a rebuild, so a text inside it would rebuild a type to edit a comment.
- **Declaration.** `description:` on an `enum:` or a `domain:` file. A domain's
  check is its expression, or `{expression:, description:}`, as a table's
  (DEC-2729.3). An enum's label has no comment.
- **Not held.** A domain's `NOT NULL` constraint, which PostgreSQL 18 holds with
  a comment of its own and 16 does not have; composite, range and other types
  the model does not hold; the types the pull leaves out. The assembly names
  every one it does not write (#3305), with the comments on kinds the model
  holds none of, in one line per object type.
- **Measured on 16.15 and 18.6.** `COMMENT ON TYPE` takes a domain, and
  `COMMENT ON DOMAIN` refuses an enum, so one spelling serves both. `ADD VALUE`,
  `RENAME VALUE`, a type's or domain's rename and schema move, a domain's
  default and `NOT NULL` changes, `RENAME CONSTRAINT` and `VALIDATE CONSTRAINT`
  keep the comments; dropping and adding a domain check loses its comment; the
  empty string clears one.
- **Written again.** A rebuild (DEC-1635.7, DEC-1635.9) renames a new object
  over the old one. Its swap carries the old type's comment as the connected
  plan read it, and no domain check's. So the plan writes the declared text
  after it even where the base holds the same one: an offline script has not
  read what the swap carries. A comment nothing declares is therefore kept on a
  rebuilt type and lost on its checks, and the plan's note about undeclared
  comments, which does not say which objects are made again, stays as it is.
- **One logical change.** Those statements are part of their rebuild for
  `--staged` and its admission; without that, describing a type would make its
  rebuild unstageable.
- **Statement:** `COMMENT ON TYPE "schema"."name"` and
  `COMMENT ON CONSTRAINT "check" ON DOMAIN "schema"."name"`. A type's is class
  10; a domain check's is class 13, after the step that adds the check
  (`order::part_comments`).
- **Saved plans:** no admission of their own. A saved plan carries no declared
  description as evidence, so a missing comment statement on a rebuilt type is
  covered as one on a re-added index is: by the checksum a person approves.
- **Closing guard:** a comment is kept between the reads unless the plan sets it
  or a rebuild's swap carries it. One rule says which reads an object is
  compared across: an object is compared between two reads when both hold that
  object. Each read finds a type by uid under the addresses of its own moment,
  never by name: in a rename chain one name is two types', and a rebuilt domain
  stands at its temporary name until the swap renames it. Those addresses are
  the plan's base before a transactional apply, the checkpoint's map
  (DEC-3377.1) at a checkpoint, and the final ones at a staged close; a
  `--resume` holds a fresh read to the persisted checkpoint under that map,
  the whole read and exactly, comments included (no statement ran between, so not even
  the text the plan is still to write is taken), before any statement runs and before it
  takes the checkpoint as the earlier read. What the plan makes
  anew (a created type, a rebuilt domain and its checks, a check a step adds) is
  no object of a read taken before the statement that makes it, so it has no
  predecessor to be compared with; it is held to what the plan leaves. That
  holds only for a transactional apply, whose reads lie across the whole plan: at
  a checkpoint the replacement's checks are new where its creation moved the
  type onto its temporary name and compared after, and at the staged close
  nothing is new. An address the map says a statement touched and the earlier
  read does not hold is an unread type, and refuses the checkpoint: it is not an
  absent one to skip. At the close the expected text is the last one the plan
  sets, and else what the swap carries: a staged apply's read before may already
  lack a comment the swap was still to write. Intermediate texts are taken only
  at a checkpoint.
- **A rebuild's approval** holds a type's comment as a table's (DEC-2729.2): a
  description of a type or domain check outside the tree that the declarations
  ask for and the database does not hold is an unrelated edit, since the
  rebuild's plan writes none; one nothing declares is not.
- **The note's count** matches a live type with its declaration by identity, so
  a renamed type's undeclared comments are counted.

No format number moves: no release exists (DEC-2412.3), and a state or plan with
no type comment serialises as before. The published declaration schema gains
`description` on a type and the mapping form of a domain check.

<a id="dec-3286-1"></a>

**DEC-3286.1. What `pull` leaves out for an unmanaged package, every read of a
managed database leaves out too (#3286).**

With `pg_trgm` installed and not declared, `pull` left a GiST index and an
exclusion out by name. `baseline` recorded both, and the next `plan --db` asked
for a `drop-exclusion` and would have dropped an index nobody declared (measured
on 16.15 and 18.6). `baseline` reads the database, not the declarations; the
leave-out was `pull`'s alone, and the managed set is cut by table identity, so a
held table brought every index with it.

- **Mechanism.** The one function `pull` uses (DEC-2447.14) also runs on the
  catalog read behind `baseline`, `snapshot`, `verify`, `plan --db`, `apply`
  (staged too) and `bootstrap`, and in `status`. `baseline` alone would not do:
  the next command reads the database again and would call the state drifted.
  The part's comment leaves with it. `status` reports each one as a
  `state.left-out` warning and keeps the state it would have had.
- **Which.** The package is managed when the identity file in use names it (the
  recorded one where the comparison is with the record). Only a table that file
  holds is read this way, so what an external partition holds of its own is
  still refused (#1533).
- **What it means.** Such an index or exclusion is outside the managed set: not
  recorded, not compared, never the subject of a change. One made by hand later
  is not drift. Every read names it with the command that manages the package;
  after that `pull` and a new `baseline` record it. The warning and the refusal
  name both steps: `pull --extension` alone leaves the recorded identities
  without the package, so the next `plan --db` still leaves the part out of its
  read, and the declaration `pull` wrote reads as an added one, which the name
  check refuses. A declaration that takes its
  name is refused at `plan --db` by the relation-name check.
- **An exclusion's name is a relation name.** That check read the names of added
  indexes, unique constraints and primary keys, and not of exclusions, so
  `plan --db` offered an exclusion under a held name and only the apply failed
  (measured on 16.15 and 18.6, with an unmanaged index as the holder). It now
  reads an exclusion's too: adding one claims the name and dropping one frees
  it, so a replacement at one name is still planned.
- **So is its name among the table's constraints.** A `CHECK` or foreign key
  under a standing exclusion's name on its table passed `plan --db` and failed
  at apply. A `CHECK` added to a partitioned table fails the same way for a
  partition's exclusion below it, while a foreign key's copy takes a free name
  (all measured on 16.15 and 18.6). The same occupant check reads which indexes
  are behind a constraint, and above which tables, and refuses at `plan --db`.
  Another table takes the name. The tree is followed through the plan's detaches
  and attaches; today a plan that does either and changes that parent is refused
  before this check (#2296). A table the plan renames is asked of the catalog
  under the name it starts the plan with, through the plan's own history of the
  table (`PlanNames`), however many renames or swaps lead to its name. The names asked about travel as one JSON parameter
  per list, since one parameter per value passed the engine's 65,535.
- **A constraint trigger claims a constraint name too.** It has a
  `pg_constraint` row under its own name on its table, and on each partition
  below it (it fires for each row), and the engine refuses it at a name an
  exclusion holds there; an ordinary trigger of that name is taken (measured on
  16.15 and 18.6). The same check reads a created or re-stated trigger through
  the dialect's `declares_a_constraint` and `clones_to_partitions` (DEC-2100.1).
- **A partitioned parent's drop frees its clones.** Dropping a partitioned
  exclusion takes the clones on its partitions, whose names are their own
  (measured on 18.6). The occupant read names each clone's parent constraint,
  and the replay frees the clone with that constraint, not the leaf's own
  exclusion of the same name, and not a clone detached first. A table rename
  does not rename `<table>_pkey` nor a clone's own key (measured on 16.15 and
  18.6), so a parent's unnamed key is matched against the table's name as the
  catalog read it, and the clone it takes along is freed under a renamed parent.
- **One replay of a step.** The ordering of renames, the clash check and the
  read of the names a cross-schema rename carries each walked the plan over the
  occupants, and had drifted: a detach re-parented the clones in one of them
  only. `Occupant::replay` is the one place that says what a step does to the
  set (what it frees, a detach or attach, a column rename, a table rename and
  what it carries across schemas); the three call it.
- **A retype or a drop meets one, which the plan cannot state.** For a managed
  exclusion the hazard pass drops and adds it beside a retype (DEC-2448.4) and
  refuses a column drop until the exclusion is retired (DEC-2448.3); a left-out
  one has no definition, so `plan --db` refuses a drop, a generation-expression
  change or a retype that rebuilds its index, of a column it holds and of its
  partitions' (the catalog's
  dependency rows, on the constraint for a key or `INCLUDE` column and on its
  index for an expression or a predicate, measured on 16.15 and 18.6). A
  left-out **index** is refused on a drop only: a retype rebuilds an index
  silently, a managed one too (DEC-2448.4), and its cost is in the estimate. A
  retype of the column of an exclusion that keeps the stored bytes and the
  operator class is not refused: `varchar(10)` to `varchar(40)`, to `varchar` and
  to `text` and back, `numeric(10,2)` to `numeric` and to `numeric(12,2)` and
  `timestamp(3)` to `timestamp(6)` left the exclusion's index file alone, on a
  `btree_gist` and a `pg_trgm` exclusion alike, while `integer` to `bigint`, a
  narrower `varchar`, and `cidr` to `inet` (which rewrites no table but changes
  `btree_gist`'s class) rebuilt it (the index's `relfilenode`, measured on 16.15
  and 18.6). That holds for a plain key only: an exclusion with a predicate
  (`WHERE`) or an expression key was rebuilt by `varchar(10)` to `varchar(40)` of
  any column it holds, the predicate's included, because the engine reuses an
  index across a retype only when `CheckIndexCompatible` allows it, and it never
  does for those (the same on 16.15 and 18.6). The catalog read reports each
  part's predicate or expression, and a retype of any column it holds counts as a
  rebuild. `pbps_pg::estimate::change_rebuilds_index` is the rule for a plain key,
  built on the estimate's own measured table of rewriting retypes; a collation, a
  `USING` expression or a type it cannot judge counts as a rebuild. A
  drop takes the index with the column, and before this read left it out the
  plan carried a `DropIndex` for it, so the drop is refused, naming each index
  and exclusion. Only a part the managed read leaves out is refused: on a table
  the recorded identities hold, under a class or operator of a package they do
  not name. The read reports each part's providing packages, and the refusal
  names them. An index of a `partitions: external` partition is no part of this
  project and the engine drops it with its column (the managed read refuses such a
  partition before this check, #1533, so the rule is pinned in the unit test and
  in the catalog read). One catalog read asks for both kinds, each held by a plain
  column, an expression or a predicate; a key's or unique constraint's index
  and a partition's clone of its parent's are not read. Each change is looked up
  under the column's name when it runs, so a column renamed before or after it
  is the one the catalog has.
- **Said once, as what it is.** A command reads the catalog more than once (an
  apply reads for its baseline, after its statements and to settle; a staged one
  at each checkpoint). A left-out part's finding of one id and message is said
  once per command, which keeps the state of what it said: one line on a terminal
  and one finding in `--json`. Every other catalog warning is stated by each
  read, as before (the deployment contract, `deployment_services1165_command_contracts_on_pg18`).
  An exclusion constraint is named as an exclusion constraint, not as an index.
- **Replica identity.** `pull` leaves the whole table out when its identity
  names a left-out index. On a table already managed, setting such an identity
  by hand is drift, and the next plan proposes the declared one (measured).
- **Not kept by name.** Keeping one whose name the declarations or the record
  hold would pass that list through every read. Without it, a held index
  replaced by hand with one of these reads as removed, which is still drift, and
  creating over it is refused by name.
- **Not a limitation.** A part the model cannot hold refuses `baseline` and
  `plan` (DEC-3285.1). This one the model can hold; the project does not manage
  its package.
- **Not changed.** A grant `pull` leaves out because `validate` refuses it is
  still recorded: what a permission the declarations cannot hold does to a
  managed role is a rule of its own (DECISIONS 95, 176).
- **Pinned by**
  `a_managed_read_leaves_out_unmanaged_classes_only_on_tables_it_holds`,
  `an_exclusion_claims_its_index_name_and_its_drop_frees_it`,
  `a_constraint_name_a_standing_index_holds_is_refused_where_the_engine_refuses_it`,
  `a_constraint_trigger_claims_the_constraint_name_a_standing_index_holds`,
  `a_dropped_partitioned_constraint_releases_its_clones_and_no_independent_one`,
  `a_drop_or_retype_under_a_part_the_recorded_state_does_not_hold_is_refused`
  (its columns, looked up at the change),
  `a_left_out_part_is_named_in_both_views_and_is_not_drift`,
  `every_replay_of_a_plan_frees_and_carries_a_partition_clone_alike`,
  `a_left_out_part_read_twice_in_one_command_is_said_once_and_no_other_warning_is`,
  `a_retype_rebuilds_an_index_unless_it_keeps_the_bytes_and_the_operator_class` and
  `the_occupant_read_binds_one_parameter_per_list_however_long` (unit), the
  live `relation_name_occupants_name_each_kind_and_its_owner`,
  `parts_over_columns_find_what_a_drop_takes_and_a_retype_rebuilds` and, live on
  16 and 18, `a_renamed_parents_unnamed_key_frees_its_clones_as_the_engine_does`,
  `a_left_out_part_is_refused_by_what_the_engine_rebuilds_not_by_its_type_pair` and
  `what_pull_leaves_out_for_a_package_no_later_read_holds`, and the live
  `parts_over_columns_name_the_packages_that_provide_what_they_use`. A chain or a
  swap of renames is pinned in
  `a_constraint_name_a_standing_index_holds_is_refused_where_the_engine_refuses_it`.

<a id="dec-3530-1"></a>

**DEC-3530.1. An index in a non-default tablespace is named on its table, as
the table's own placement is (#3530).**

DEC-2445.1 named a table's `reltablespace` and read no index's. Measured on
PostgreSQL 16 and 18 before the change, with a plain index, the two behind a
primary key and a unique constraint, and a partitioned index with its
partition's clone, all in a tablespace and their tables in the default: `pull`
said only that the cluster holds a tablespace the model does not, `plan --db`
reported `No changes.` and `verify` no drift. A plan that dropped and created
any one of them put it in the default tablespace and applied with no word of
it. A rebuild the engine does itself, under a column retype, kept the
placement.

- **One reading and one note.** The table and index queries select the same two
  columns through one fragment, and `introspect` notes the table and every
  index on it in one place, so each is refused by the gate DEC-2445.1 uses.
  Zero is the database's default, said by no clause or by name, and a nonzero
  placement with no readable name is an error.
- **Every index on the table**, whether or not the declarations hold it: the
  one behind a constraint, and a partition's clone, which no declaration writes
  and which its parent's rebuild moves.
- **An index left out for an unmanaged package** (DEC-3286.1) is named too.
  The note is taken at the catalog read, before that cut, as any other fact
  about such an index is. Refusing only the plans that would move a placement
  is the design of #3529, not this.

Pinned by `an_index_placement_is_read_as_a_tables_is` and
`every_index_in_a_tablespace_is_named_on_its_table` (unit), and live on 16 and
18 by `an_index_moved_to_a_tablespace_is_named_by_pull_plan_and_verify`,
`a_plan_that_would_rebuild_an_index_in_a_tablespace_is_refused_by_name`,
`an_index_built_in_a_tablespace_refuses_the_baseline` and
`an_index_in_the_default_tablespace_stays_silent`.

<a id="dec-3498-1"></a>

**DEC-3498.1. A type `validate` refuses is left out of a pull and named, with what
needs it (#3498).** `pull` of a database with a domain over `bit(3)` among ten
others wrote nothing: "type `app.d_bit`: postgres has no type `bit(3)`". Tables,
modules and roles were already left out one by one (DEC-902.1); a type was not, so
one type refused the whole adoption (measured on PostgreSQL 18 with the issue's
database, and with the type under a table, under a domain chain and under a function
taking it).

- **Rule.** Each enum and domain the dialect's `validate_type` refuses is taken out
  and named: "type `app.d_bit` was left out: `pbps validate` refuses its
  declaration — <reason>". Its comment goes with it. Whole-schema checks stay in
  the staged check (DEC-902.1), unchanged.
- **What needs it goes with it, and says so.** A domain whose base is a type that
  was left out, and a table with a column whose type (an array's element too) is
  one, are left out in turn, so a chain of domains is followed. Each is named with the type it needed: "table
  `app.direct` was left out: column `b` is of the type `app.d_bit`, which was left
  out". No rule of dependents is shared with the other kinds: each kind of
  leave-out has its own loop (a trigger goes with its table, a partition with its
  parent), and this is one more beside them, not a general mechanism. The domains
  are followed from the types left out through an index from each base type to the
  domains over it, built in one pass, so each domain is visited once whatever the
  length or order of its chain (round 2 of review of #3511 found the first form
  rescanned every type once per level); the tables are scanned once after.
- **What is not followed.** A view or routine that merely mentions a left-out type
  in its text or arguments is written, as one that mentions a left-out table is:
  the reader does not parse SQL, and `validate` does not refuse it. Before this the
  whole pull failed, so it is no regression.
- **The count.** `adopt::pulled_line` counts after the leaving out, so a left-out
  type is not in "Pulled ... type(s)".
- **What hangs off a left-out table (rounds 6 and 7 of #3511).** A table is left out whole;
  the tables that stay are not edited. See DEC-3498.3 for the rule and for the foreign keys
  that point at it. (Round 6 removed those keys here and round 7 showed the removal wrong:
  the baseline and the next plan read the catalog again.)

- **Pinned by** the unit
  `a_refused_type_is_left_out_with_what_needs_it_and_the_rest_stays` and the live
  (`flow_pg`, PostgreSQL 18)
  `a_type_validate_refuses_is_left_out_and_named_and_the_other_ten_are_pulled` and
  `what_needs_a_left_out_type_is_left_out_with_it_and_a_table_that_does_not_is_written`:
  the project written passes `validate`, and pulling it again mints no identity and
  plans empty after a baseline.

<a id="dec-3498-2"></a>

**DEC-3498.2. A left-out object that has a recorded identity refuses the pull; it is
never read as absent (#3498, review of #3511).** A table or type the pull leaves out
exists in the database: hidden, not absent. Before this, a managed table left out
(a column of a type the dialect cannot spell, a declaration `validate` refuses, a
parent whose partition is refused, or a column of a type left out by DEC-3498.1) was
removed from the pulled schema, `pull --force` deleted its declaration file, and only
then asked for `drop-table`, because `DropTableNeedsReason` permits publication.
Measured on PostgreSQL 18 on master for the kinds that already existed, so the hole
was not this PR's alone.

- **One path.** Every place that leaves a table out records it in `TakenOut::gone`, with why
  and whether the user NAMED its parent (`TakenOut::leave_out`, called by
  `adopt::note_left_out_table` and by the loop that hands partitions over), and also a
  `LimitationTarget::Relation` limitation for the warnings and the limitation list; a type
  left out is a `LimitationTarget::Type` one, with each transitively omitted domain. A
  reader's own omission has only the limitation. `adopt::left_out_of_recorded` answers for
  tables from `gone` (every entry not named by the user) and from the limitations of the
  tables not in `gone`, so a pass cannot forget one of two sources (round 10 of #3511: a
  partition of a parent pg_partman STARTED to maintain was in `gone` only, and `pull
  --force` wrote the parent without it and asked for a drop reason; measured identical on
  the merge base, so not introduced here). It collects the ones whose name has a recorded identity into
  `pbps_diff::LeftOut`, and `resolve_pulled` returns `MissingType` or `MissingTable`
  for a recorded name that is absent from the pulled schema and has a reason, before
  anything is published (the same bail as an unrepresentable type, DEC-1635.2). A
  table with no reason is gone and goes the `DropTableNeedsReason` way, unchanged; a
  fresh adoption has no identity to retire and still skips and names the object.
- **A view of the table's name is not the table (review of #3511, round 2).** Relations
  share one namespace, so a `Relation` limitation speaks of a left-out TABLE exactly
  when no module of that name is known to the pull: held (`schema.modules`, as a
  `Named` module) or unmanaged (`unmanaged_modules`); `adopt::left_out_of_recorded` asks
  that of sets built once. A recorded table dropped and replaced by a view is then a drop to
  be decided, not a table that was left out. This is exact because of how each engine
  reads: PostgreSQL mirrors every module limitation in `unmanaged_modules` (`catalog.rs`,
  `note_module`) except a view it holds that has a column default (`introspect.rs`, the
  held view), which the held side of the rule covers; SQLite's `unmanaged()` pushes both,
  and a held view carries no limitation; SQL Server emits `SharedModule` for its modules
  and never `Relation`, so a `Relation` limitation there is a table's, and its single
  object namespace means the table and a module cannot both hold the name. A routine or
  trigger is in no relation namespace and hides nothing.
- **The words: the cause, and no way to retry (round 13 of #3511).** The blocker says the
  object exists in the database and was left out because of the reason each pass already
  records, and that its identity remains recorded so pull will not publish its absence. It
  says nothing of how to retry: no flag to add, no command, no "then run the same pull
  again", no mention of `--force`. Rounds 3, 4, 5, 8, 9, 11 and 13 each found a retry
  sentence false on one path (the database fix, the extension flags, `--force`, a
  hand-over of partitions, a recorded type "removed" and so dropped); the right retry
  depends on the reason AND on the command the user ran AND on what is recorded, and a
  sentence that cannot be right on every path is worse than none. How to retry is not said
  here (design issue #3522). The pull-time WARNING
  "To manage it: pbps pull --extension x" is the base's text (DEC-2447.12) and is
  unchanged. The blocker speaks of no drop and offers no drop command.
  Measured on PostgreSQL 18, and still pinned as behaviour (not as a sentence): the same pull
  succeeds once the condition is gone from the database, and a managed provider (by flag or by
  declaration) takes a table left out for it back.
- **What hangs off it.** The pull refuses whole, so a trigger, partition or grant of a
  left-out managed table is not published as a deletion either; the live test has a
  trigger on the table. For the same reason no foreign key dangles here: nothing is
  published (DEC-3498.3 settles the keys of a table that has no recorded identity).
- **The other kinds.** Sequences and modules have no recorded identity, so there is
  nothing for `resolve_pulled` to retire; a refused module is already named in
  `unmanaged_modules` and left untouched. A role `validate` refuses is a reserved
  name (`PUBLIC`, `pg_`) that cannot hold a recorded identity.
- **The exception: a partition handed to an external manager.** `pull --partitions-external
  <parent>` takes the parent's partitions out of the declarations because the user asked,
  in the open, for another tool to own them. A partition the project holds is then a drop
  decision by design (DEC-1533.1: handing partitions over is made by dropping or detaching
  them in a plan of their own first), not a hidden table: `hand_over_external_partitions`
  records those partitions as `requested`, which `left_out_of_recorded` does not refuse, and
  the pull asks for `drop-table` with its reason. A parent found only in pg_partman's
  catalog is NOT requested: its recorded partitions are refused whole, since nobody said
  they leave the project. Writers of `gone`, each unrequested
  but the named loop: providers, pg_partman's template, the types' tables, tables `validate`
  refuses, the tree of a refused partition, orphan partitions, and the partitions of an
  external parent (requested iff the parent was named).
- **Pinned by** the unit `a_recorded_table_left_out_is_hidden_and_one_that_is_gone_is_dropped`,
  `a_left_out_table_is_said_to_exist_and_is_not_offered_a_drop` and, for the chain
  ordered child-before-parent and the limitations,
  `a_relation_limitation_is_a_tables_only_where_no_module_has_the_name`, `a_refused_type_is_left_out_with_what_needs_it_and_the_rest_stays` and
  `a_long_domain_chain_over_a_refused_type_is_left_out_whole_in_any_order`; and the live
  `a_recorded_partition_handed_to_an_external_manager_still_asks_for_its_drop_reason`
  (the exception's negative), the live
  `a_recorded_table_left_out_for_an_unmanaged_extension_is_restored_by_managing_it` (the
  retry by flag and by declaration), the unit `each_left_out_table_carries_the_reason_its_pass_recorded`, the live
  `a_recorded_table_replaced_by_a_view_of_its_name_is_dropped_and_not_read_as_left_out`
  (a materialized view, and a held view with a column default) and the live
  `a_recorded_table_or_type_that_is_left_out_is_refused_whole_and_not_read_as_absent`
  (the three causes, declarations and identity files byte-equal, the fresh adoption
  that skips, the table that really disappeared).

<a id="dec-3498-3"></a>

**DEC-3498.3. An adoption pass leaves whole tables and types out; it never edits a table
that stays (#3511, rounds 6 and 7).** An adoption pass is a decision of the pull alone:
`baseline`, `plan` and every other command read the catalog again and know nothing of it.
Leaving a TABLE out is safe for all of them, since an undeclared, unrecorded table is
simply unmanaged. Changing a table that STAYS is not, since that table is managed and the
other reads still see what the pass took out. Round 6 removed the foreign key of a child
to a table the pull left out (the declarations then could not name an absent table);
round 7 measured the consequence on PostgreSQL 18: `baseline` recorded the key and the next
`plan --db` proposed `- foreign key c_pid_fkey` on a live constraint nobody asked to drop.
The reader's own omission is consistent because the reader drops the key in every read.
So the rule: **a foreign key from a table that stays to a table an adoption pass left out is
KEPT as the database holds it, and the pull says so**, one notice and one limitation on the
table that stays, naming the key and the left-out table and saying the declarations cannot
be built on an empty database until that table can be declared. The warning says why the
table was left out itself, from the reason recorded where it was taken out (`TakenOut::gone`
maps each table to it), since not every table has a warning of its own (a pg_partman
template or a partition handed over by request has a notice at most). Measured: a key to a
partition handed over by `--partitions-external` never reaches this pass, as the reader drops
it first in its own words. Nothing re-states the key, so the sentence cannot print it wrongly (its
referential actions, say). `name_keys_to_left_out_tables` is the one place, after the last
pass that takes a table out, beside the triggers and grants of the same kind.
A kept key is a NOTICE (`onboarding_notices`), not a warning, so the summary of a pull, which
counts the warnings as what "could not be expressed and was left out", does not count it
(round 13 of #3511): a table left out with two incoming keys is one omission and two notices.
- **Only the tables the passes took out.** They are recorded where a table is taken out
  (`TakenOut::gone`, filled by `TakenOut::leave_out`, which every pass must call and which
  is also the record the refusal of a recorded identity answers from (DEC-3498.2)); a snapshot of the names on entry would miss the passes that run before the
  function holding the call. A key the reader kept to a table it never handed over is none
  of this pass's: measured, the readers keep none (PostgreSQL reads every non-system schema
  and drops a key to an extension's table in its own words; SQL Server, by reading
  `pbps-mssql`'s introspection, drops a key to a table outside the declarations in its own
  words, its containers not started).
- **Measured with the key kept** (PostgreSQL 18, a refused domain and an unmanaged
  extension's type): `validate` passes; `baseline` and `plan --db` plan no change at all (no
  drop, no add); a second `pull` mints 0 identities and writes byte-equal files. On the
  pushed head with the key removed, the same sequence's plan proposes the drop.
- **What each adoption pass touches** (the sweep): the type, provider and `validate` passes
  and the partition tree take whole tables, types, sequences, modules and roles out and edit
  no table that stays. `leave_out_unmanaged_classes` takes an unmanaged operator class's
  index or exclusion constraint out of a table that stays, which is consistent because the
  managed reads make the same omission (DEC-3286.1, `pull_wanting`). The external-partition
  hand-over sets the parent's `external` flag by request (DEC-1533.1, a pre-existing
  decision this PR does not touch; not re-measured here). Grants on a left-out table
  (`narrow_role`) and a trigger on it are left out of the declarations; measured, a baseline
  then a plan proposes nothing for either (the managed reads treat both as unmanaged). A view
  over it is written as it is: pull never writes `depends_on` for a table.
- **Pinned by** the unit `a_foreign_key_to_a_table_an_adoption_pass_leaves_out_is_kept_and_named`
  (each way a table is taken out; the key to a table that stays and one to a table no pass
  took out are not mentioned), `a_kept_key_is_a_notice_and_never_an_omission` (the count) and
  the live `a_foreign_key_to_a_table_that_is_left_out_is_kept_and_named` (through `validate`,
  `baseline`, `plan --db` and a second `pull`, for both sites, and the summary's count).

<a id="dec-3624-1"></a>

**DEC-3624.1. A reader of a table column's options leaves out the key the engine writes by
itself, and that key is a measured name (#3624).** The unheld-properties finding for column
options (S3) and the resolver's draft read a column's `attoptions` through one SQL expression
(`own_column_options!` in `catalog.rs`), which drops `pg_attver` and keeps the rest in the
stored order. A column left with nothing is not reported, and its draft writes no `SET`.

- **Measured** on throwaway containers of the official images, engine alone:

  | server | image created | a new table's `attoptions` | `SET (pg_attver = 1)` |
  |---|---|---|---|
  | 16.15 (pinned for 16) | 2026-08-25 | NULL | refused: `unrecognized parameter` |
  | 16.16 | 2026-11-24 | `{pg_attver=...}` | accepted, changes nothing |
  | 17.11 | 2026-10-21 | NULL | not measured |
  | 17.12 | 2026-12-19 | `{pg_attver=...}` | accepted, changes nothing |
  | 18.6 (pinned for 18) | 2026-10-21 | NULL | refused: `unrecognized parameter` |
  | 18.7 | 2026-12-19 | `{pg_attver=...}` | accepted, changes nothing |

  On 16.16 the key sits on every column of a relation made by a statement (tables,
  partitioned parents and partitions, views, composite types, temporary tables,
  `CREATE TABLE AS`) and on a column added later, with a value that differs from one
  relation to the next; not on index columns or in `reloptions`. A user option is stored
  after it (`{pg_attver=...,n_distinct=5}`), `RESET (n_distinct)` leaves the key, and
  `pg_dump -s` does not write it. So on no measured server can the key be something a user
  set: where it is stored, `SET` cannot change it; where `SET` could name it, it is refused.
- **Why a name and not a question to the server.** A rule that asks the server was built
  first: a key every column of every system view carries is the engine's, since no statement
  sets a column option on a view (measured on 16.16 and 18.6). It holds on a cluster the
  running minor initialised (762 of 762 system view columns on 16.16) and fails on the common
  one: a cluster made by 16.15 and then run by 16.16 has the key on **no** system view column
  (0 of 762, also in a database created after the upgrade), while a new table, a new view and
  a column added to an old table carry it. `VACUUM FULL` and `CREATE OR REPLACE VIEW` do not
  add it to older columns. A database where the only thing made since the upgrade is a column
  added to an old table holds no object that could witness the key, and a census may not make
  one (`CREATE TEMP VIEW` is refused in a read-only transaction, and a check does not write).
  The columns of `pg_catalog.pg_class` do not carry it either (0 of 33 on 16.16).
- **What the name costs.** Another key an engine starts writing would be reported again, once
  per column, until it is measured and named here. That is noise with the right plan, the
  state before this entry; a name can be added only with the measurement that `SET` cannot
  make it the user's.
- **Pinned by** the live `every_unheld_property_is_named_and_its_object_still_pulled_on_pg16` /
  `_pg18`, which write the stored shape into `pg_attribute` as the newer servers store it (the
  pinned servers refuse the word in `SET`; a superuser's catalog write was measured on 16.15
  and 18.6 to leave reads, `ANALYZE` and `DROP TABLE` working): the column holding only the
  key draws no notice and the one holding `n_distinct` beside it is named with `n_distinct`
  alone. Without the expression both servers report `pg_attver=22107464` on each column. The
  draft's read is pinned by `the_column_read_leaves_the_engines_own_option_key_out`. On 16.16,
  17.12 and 18.7 themselves it was checked by hand with a release build: `plan --db` and `pull`
  name `n_distinct` alone.
- **The resolver's capture** fingerprints a column's options through the same name
  (`without_engine_option` in `resolver/capture/properties.rs`, which calls
  `engine_column_option_key!()`): the key is dropped from the value, and a column left with
  none fingerprints as one whose `attoptions` is NULL. It is done on the value in
  `normalize` and not in the read, because the read hands every field over as the catalog's
  own `to_jsonb` of the layout's kind and `qualify_layout` compares those kinds. The capture
  rule stays `postgres-catalog-inputs-v3`: a fingerprint taken where no key is written is
  unchanged, and one taken on 16.16 or 18.7 before this never equalled its own recreation.
  Measured on throwaway containers: before this, the 145 `#[ignore]` tests of the `pbps-pg`
  library passed on 16.15 and 18.6, and on 16.16 and 18.7 one failed,
  `coherent_inputs_pin_properties_membership_and_actual_bindings`, at "logical capture must
  ignore fresh physical OIDs" with `Properties` differences on the columns
  `app.historical.id` and `app.t.id`: a recreated object did not equal itself. With this the
  test passes on 16.16 and 18.7, and with the call removed it fails again at the same
  assertion on 16.16 (the run stops there, so 18.7 without it was not reached).
  Pinned by the unit test
  `a_columns_options_are_fingerprinted_without_the_engines_own_key` and, live, by the
  extended `coherent_inputs_pin_properties_membership_and_actual_bindings`, which writes the
  stored shape with different numbers and expects no change, and a user's `n_distinct` beside
  it a `Properties` change.
- **Not changed:** the index columns' operator class parameters read in `catalog.rs`
  (`attoptions` is NULL on index columns on 16.16).

<a id="dec-2794-1"></a>

**DEC-2794.1. SQL Server names the objects of five kinds the model does not hold, and says
when its login cannot see them all.** Issue #2794, on the model of DEC-2444.1. The census
is report-only: its notices travel in `catalog_notices`, which the pull prints and a
connected plan reports as `plan.unheld-object`, outside schema state, and they are worded by
the one function both engines use (`pbps_db::catalog::unheld_notice`).

- **What is named.** Sequences (`sys.sequences`), synonyms (`sys.synonyms`), user-defined
  table types (`sys.table_types`), security policies (`sys.security_policies`) and
  database-level DDL triggers (`sys.triggers` with `parent_class = 0`). One list
  (`census::KINDS`) serves the query, the decoder, the hidden-objects notice and the support
  table, and a test pins the table's SQL Server rows to it. SQL Server holds none of them, so
  a sequence a column default uses is named too.
- **Shipped objects.** Every row is read with its `is_ms_shipped` flag (a table type's
  `is_user_defined`, inverted), and the exclusion is made in one place, after every field of
  every row was decoded: a row that cannot be read is an error and not a missing line.
  Pinned by the live test `a_database_with_none_of_the_kinds_reports_no_census_object` (a database with
  one table names nothing, and says nothing of a grant).
- **Hidden is not none.** A catalog view lists only what the login may see, with no error
  (measured for `sys.sql_expression_dependencies`, DEC-1644.1), so a read cannot tell
  "none" from "hidden". The read asks the grant the dependency read asks
  (`HAS_PERMS_BY_NAME(DB_NAME(), 'DATABASE', 'VIEW DEFINITION')`, anything but 1 is "not
  granted"). Without it the census names what the login sees and adds one notice that
  objects of these kinds "may exist unseen". The pull is not refused: a pull that works
  without the grant keeps working. `census::hidden_notice` is the one place that decides
  this, so making it a refusal changes that function and one test. Pinned by the live test
  `a_login_without_view_definition_names_what_it_sees_and_says_it_cannot_see_the_rest`.
- **A statement that fails** is an error, never an empty census.
- **The limit.** The notice follows the database grant alone. Whether a `DENY` of
  `VIEW DEFINITION` on one object or one schema hides it from a login that holds the
  database grant is not measured here; if it does, the census does not name that object
  and gives no notice.
- **Order.** The census's sentences follow the pull's other notices, which keep the order
  they had.
- **Servers.** `sys.sequences` is read where the server is 2012 or later and
  `sys.security_policies` where it is 2016 or later or Azure, as the pull gates the temporal
  columns (`has_temporal`); the older paths are not measured (the live tests run on the
  newest servers).
- **Not changed:** SQLite's notices have their own wording and keep it.
