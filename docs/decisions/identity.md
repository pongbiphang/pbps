# Identity and naming

How objects are identified across revisions: uids, the identity files, rename
intents, and the rules a declared name must meet. Part of the [decision
record](../DECISIONS.md), which says how to add an entry here.

<a id="decision-1"></a>

1. **Comparison matches by uid via two-sided identity files**, not "name + this
   revision's intent" — the latter breaks on jump-version deploys.

<a id="decision-2"></a>

2. **Drops require a reason**: the tombstone must answer an audit's "why".

<a id="decision-3"></a>

3. **Intents are idempotent**: a stale `renamed_from` is a no-op, not an error.

<a id="decision-8"></a>

8. **`validate` rejects one name mapping to multiple uids** — same-name adds
   on two branches auto-merge silently in the ids file.

<a id="decision-16"></a>

16. **`strategy:` is persistent, unlike `renamed_from`** — it lives beside the
    model (`Loaded.hints`, never in `Schema`, or constraint 1 breaks) and `fmt`
    preserves it. Unknown keys are rejected: a typo that became a no-op would
    leave the user believing a large table is altered online when it is not
    (ADR-0003).

<a id="decision-81"></a>

81. **`validate --since` compares the declarations at the revision, not only
    the identities.** Identity alone saw renames and new objects; a table
    that gained an index, changed a type or grew its `data:` block kept its
    uid and its name and was skipped — the one object the revision touched.
    The declarations at the revision are checked out of git into a scratch
    directory and loaded with the ordinary loader, and a table or role whose
    declaration differs (matched by uid, so a rename does not hide a change
    behind it) is evaluated too. Modules stay always-evaluated (ADR-0008
    implementation item 4).

<a id="decision-113"></a>

113. **A revision `--since` or `--base` cannot resolve is refused, not read
    as an empty history.** One case is not an error: `HEAD` in a repository
    with no commits, which genuinely has no previous version. Every other
    unresolvable revision is a name somebody got wrong, and the empty
    baseline is the loudest possible wrong answer to it — `plan` proposes
    creating the entire schema, and `--since` marks every object changed, so
    a gradual-adoption policy fails declarations nobody has touched. Both
    `load_from_git` and `schema_at` swallowed every `rev-parse` failure
    alike; `schema_at`'s own comment already described the distinction the
    code did not make.

<a id="decision-135"></a>

135. **Two declarations whose files differ only in case are refused before
    either is written.** A case-sensitive database holds `Reader` beside
    `reader`, and their encoded filenames differ only in case; on a
    case-insensitive filesystem `pull` wrote the second over the first, with
    the identity file still naming both — declarations that cannot round-trip
    to the database, and nothing said. Encoding the case away would fix the
    write and lose the readable name that makes these files reviewable, so
    the collision is detected instead, over every declaration a `pull` or an
    `init` is about to write, before the first one is.

    The refusal is unconditional rather than a property of the filesystem
    underneath: a declaration is written into git and has to resolve to the
    same file on every platform that checks the repository out. This is the
    file-level half of the shape 123 records at the database level.

<a id="decision-141"></a>

141. **Every command that reads declarations asks the same questions of them.**
    `validate` checked the dialect, the name collisions, the grant targets and
    the rows; `init` checked the first two of those against the project it had
    just staged; and the two commands that hand statements to a database that
    is not a rehearsal — `plan --db` and `bootstrap` — checked none of them. A
    role granting `execute` on a table therefore reached an applyable staged
    plan, and its `GRANT`, which the ordering puts after every table, row and
    module statement, would fail on a database those statements had already
    changed. Three enumerations of one list is a shape where the shortest of
    them is always the one nobody notices, so there is now one:
    `declaration_problems` returns `(finding id, message)` pairs, `validate`
    renders them as findings, and the other three refuse. What each command
    varies is what it does with the answer, never which questions it asks.
    Offline `plan` is deliberately not among them: its output is a
    `PlanOrigin::Preview` that `apply` refuses outright, and its companion for
    "are these valid" is `validate`.

<a id="decision-201"></a>

201. **Namespace sharing and overloading are dialect questions, asked of the
    dialect.** `check_names` refused two modules with one name and a module
    sharing a table's name, as one rule for every engine. Both halves are
    engine-specific — on PostgreSQL views share the table namespace and
    routines do not, and routines overload — and `pbps-model` may not know
    which engine it is describing. So the rule moves to
    `pbps_dialect::check_module_names`, over `shares_namespace_with_tables`
    and `overloads`; `check_names` keeps only what is true of every engine.
    MSSQL answers as before, so no declaration that was valid becomes invalid.

<a id="decision-230"></a>

230. **Identifier rules are the engine's, measured, and neither is inherited
    from the SQL Server side.** Two of them, both silent when wrong, both
    pinned by the live suite against PostgreSQL 18.6:

    - **Case folding is ASCII-only.** `CREATE TABLE AÄ` makes the relation
      `aÄ`, not `aä` — the server downcases byte by byte and leaves the high
      bit alone. Rust's `to_lowercase` is Unicode-aware and folded one
      character too many, so a declaration would have been keyed as a name
      introspection never returns: drift no apply can settle, and a `CREATE`
      that makes an object under a name nobody asked for.
    - **The length limit is 63 *bytes*, and it is enforced here because the
      server does not enforce it.** It truncates and says so in a `NOTICE`
      nothing reads. Measured: a longer name records itself at one length and
      reads back at another, and two names differing only after byte 63 collide
      — the second `CREATE TABLE` fails with `relation … already exists`,
      naming a table the declarations do not contain. The SQL Server
      counterpart counts **characters** (128), so copying its shape would have
      been wrong in both directions: 32 `ä` is 32 characters and 64 bytes.
      been wrong in both directions: 32 `ä` is 32 characters and 64 bytes.

    **Amended: the limit holds for the names a routine argument spells.** The
    module gate refused a routine's own name over 63 bytes and let a type
    name in its argument list through. Measured, with a type `dq.t…t` of 63
    bytes, `CREATE FUNCTION dq.f(a dq.t…tx)` spelling one byte more is
    accepted with a `NOTICE`, the routine is identified as `dq.f(dq.t…t)`,
    and the same statement run again is refused as already existing. The
    declared key is the untruncated spelling, so `module_oid` finds nothing
    under it, the routine is planned as absent on every plan, and the
    `CREATE` it emits is the one the engine refuses — a plan applied once and
    refused ever after. `validate_module` refuses an argument holding a name
    over the limit, quoted or bare, before anything connects.

<a id="decision-246"></a>

246. **Two rename intents claiming one name are refused, before anything else
    is judged.** The three matching loops in `identity.rs` consume from
    `disappeared` and `appeared`, and nothing checked that two intents named
    one column, table or role. The first to be reached took it; the rest fell
    through.

    The source case was **silent**. Measured: with `renamed_from: old` on both
    `aaa` and `zzz`, `resolve` returned `Ok`, the column holding the data was
    renamed to `aaa`, and `zzz` was created as a new empty column beside it —
    so the data answered to a name the author did not choose and the name they
    expected held nothing. The second intent went unreported because its target
    had by then been minted into the ids file, which is what the absorbed check
    reads. Which of the two won was declaration order.

    The target case did reach `Err`, but as `UnusedIntent` — "matches nothing
    in either the declarations or the identity file, likely a typo" — about an
    intent whose every name exists. A message that sends the reader looking for
    a misspelling there is none of is worse than the count of blockers
    suggests.

    **One guard for all three kinds, not one per resolver.** The loops are the
    same code over three types, and a rule with three homes is three chances to
    be fixed once (`docs/PITFALLS.md`, "One rule, spelled in three places").
    The key carries the kind, and a column's carries its table, so a table and
    a role that share a name — or one column name in two tables — stay two
    claims rather than becoming one.

    **Only claims that could match here.** The guard sees the rename intents
    whose source is in `disappeared` and whose target is in `appeared`, and
    that filter is the whole difference between a conflict and a leftover. Its
    first form grouped every raw intent and was measured wrong on this: a
    `renamed_from` lives on until `pbps fmt` strips it — which is what
    `intent_is_absorbed` exists for — so an annotation recording a rename that
    already happened is *expected* to be in the file, and once its vacated
    source name has been reused by a new object that this revision renames, the
    two share a source and nothing else. The stale one cannot match, because
    its target is on both sides of the declarations. Grouping them refused a
    valid plan for an annotation nobody had got around to deleting, which is
    the failure this repo weighs heaviest.

    It runs before its scope's matching loop, raises what it finds, and the
    loop then runs anyway. Skipping it — the shape `AmbiguousColumns` uses —
    was the obvious move and the wrong one twice over: the loop's
    order-dependent decision goes nowhere in any case, because `resolve`
    discards the whole `Resolution` when it returns `Err`, while skipping it
    leaves every *other* intent of that kind unmatched, so an unrelated and
    perfectly matchable rename or drop beside the contest was reported as
    "matches nothing … likely a typo".

    **The contenders are excluded from that sweep by equality, not by
    bookkeeping.** Marking their indexes used was the first answer and it was
    defeated twice — once by the early return that stranded their neighbours,
    once by the repeat-collapsing that dropped an index before it was recorded.
    Three rounds, three ways for an index to go missing, one shape: an intent
    can be reported as contested *and* as a likely typo. The sweep now skips
    every intent a `ConflictingRenameIntents` names, so the two are mutually
    exclusive by construction and there is no fourth way. A property held by a
    check beats one held by four call sites remembering to record something.

    **Identical intents are not a conflict.** The same rename reaches `resolve`
    twice whenever a `renamed_from` annotation is also answered at the
    interactive prompt, and refusing that would refuse a valid plan for saying
    one true thing twice. Only distinct intents contending for a name are
    ambiguous.

    **And it offers no choice.** The prompt's candidates would be exactly the
    intents the user has already written down, so it would ask them to pick one
    of their own contradictory statements and then record it — turning a caught
    mistake into a committed one. The file is where the contradiction lives and
    where it has to be resolved.

    A chain (`a -> b` beside `b -> c`) claims no name twice on either side and
    is not this guard's business; it is already refused, because `b` is in both
    the declarations and the ids file and so is in neither `appeared` nor
    `disappeared`. A test pins that, so nobody widens the guard onto a case
    that is covered.

<a id="decision-273"></a>

273. **A table declared in a schema the pull never reads is refused offline.**
    The reader skips `pg_catalog`, `information_schema` and every schema whose
    name begins with `pg_` (`catalog.rs`), so a table declared in one is
    created and then invisible: absent from the pulled schema, planned again as
    a `CREATE` the engine refuses for already existing. The rule is derived
    from the reader's own list rather than written beside it, which is why it
    lives in this dialect and not in the loader — the excluded set is this
    engine's.

    **`pg_temp` is why the rule is not only about visibility**, and it is what
    makes this the class DECISIONS 266 wrote an offline rule for rather than
    one to leave to the engine. Measured, `pg_temp` is the parser's alias for
    the session's temporary schema:

    ```text
    CREATE TABLE "pg_temp"."t" (id integer);       accepted
    the relation afterwards:  pg_temp_58.t, relpersistence = 't'
    ```

    A session-local table, under a name the declaration never wrote, gone when
    the connection closes. An engine that refuses by name can be left to refuse
    — that is the line #175 and #179 are answered on — and one that hands back
    something else cannot.

    The negative half is in the test and is the reason the check is `starts_with
    ("pg_")` and not a looser match: the reader compares the first three
    characters, so a project's schema called `pga` is a project's schema, and a
    validation that refused it would refuse a declaration the pull reads
    perfectly well (the same trap `catalog.rs` avoids by not writing the filter
    as a `LIKE` pattern, DECISIONS 254).

    **Amended: modules are refused by the same rule.** The module gate checked
    only that the names could be quoted. Measured, `CREATE FUNCTION
    information_schema.f()` is accepted and identified as
    `information_schema.f()`, and `CREATE VIEW pg_temp.v` leaves `pg_temp_4.v`
    with `relpersistence = 't'` — the same two failures one namespace over, and
    `validate_module` now says so offline. A trigger is keyed by the table it
    is on, so the table's schema is the one the rule reads. (`pg_catalog`
    itself the engine refuses — "system catalog modifications are currently
    disallowed" — and the gate refuses it a statement earlier, which is where
    the offline command exists to speak.)

<a id="decision-274"></a>

274. **The two table names this tool owns are refused in every schema.** The
    reader hides `__pbps_state` and `__pbps_lock` wherever they appear
    (`catalog.rs`), so a declaration using one is created and then invisible:
    the pull reports it absent, the next plan creates it again, and the engine
    refuses that for already existing. The apply reported success and the
    recording says the table is as declared — the shape DECISIONS 273 refused a
    schema for, now for a name.

    **By name and never by prefix**, which is the reader's own hard-won
    narrowing; its comment records the bug, that `NOT LIKE '\_\_pbps\_%'` also hid
    a project's `app.__pbps_customers` and nothing refused *that* declaration
    either. So the validation is derived from the same list, `catalog::OURS`,
    and `the_filter_hides_exactly_the_names_the_validation_refuses` ties them
    together in both directions: a name the validation refuses that the filter
    does not hide is a false refusal, and a name the filter hides that the
    validation does not refuse is this bug again.

    SPEC §8.1 defines the two, and a step that adds a third adds it to `OURS`,
    where the filter and the validation both read it.

    *Narrowed by [DEC-507.1](#dec-507-1): since #185 the two names are
    reserved only at the ledger's own qualified spelling, not in every schema.*

<a id="decision-444"></a>

444. **A name containing pbps's own `.` separator is refused where it enters,
    not escaped in the serialized form.**
    `TableName`, `ColumnRef` and `ModuleId` join their parts with `.` and
    parse back by splitting on it, so a schema, table, column, or module
    (view/routine/trigger) part that itself contains a `.` cannot round-trip:
    a column literally named `a.b` on `dbo.customer` serializes as
    `dbo.customer.a.b`, indistinguishable from a mistyped five-part name once
    written, and a view literally named `a.b` serializes as `schema.a.b` —
    three dotted parts, which `ModuleId::from_str`'s own shape rule reads back
    as a *trigger*, not a refused view (#108). Escaping the separator in the
    serialized form was considered and rejected: the `.`-joined spelling is
    already an on-disk format ledger rows hold, so introducing an escape would
    change what every existing row means, for the sake of a name nobody
    actually wants to keep.

    The check (`pbps_model::check_segment`) lives at the places a part is
    built from something that never passed through this crate's own
    `FromStr`: `pbps-load::convert`'s column loop for a declared column, and
    `pbps-diff::identity::resolve` for a table, a column, or a module —
    tables and columns at fresh-identity minting, modules in a dedicated
    `resolve_modules` pass that re-validates every declared module on every
    call, since a module carries no persisted identity to mint or compare
    against (ADR-0002, DECISIONS 200). The choke point is a departure from the
    issue's own suggestion, which named each dialect's introspection as the
    seam for `pull`. `resolve` is instead the single point both `pbps pull`
    and `pbps init --from` pass through to mint an identity — or, for a
    module, simply accept the name — for whatever a dialect's introspection
    handed back, so the check lives there: it catches every name family
    `pull` can hand back without adding a line to either dialect's
    introspection module. A routine's own argument *types* are deliberately
    excluded from the module check: `RoutineArg` legitimately holds a `.` for
    a schema-qualified type (`dl.money_type`), stores it as opaque text, and
    never splits it apart the way a name is split — checking it would refuse
    a routine that already round-trips correctly, the false-refusal direction
    this decision exists to avoid, not produce.

    This does not rescue a project whose `ids.yaml` already holds a dotted
    table or column name: such a string already fails `TableName`/`ColumnRef`'s
    `FromStr` on the very next read (the wrong segment count), so that
    project's identity file is already unloadable today, independent of this
    change, and repairing existing corruption is out of scope. What does
    change: a not-yet-planned declaration with a dotted column key now fails
    at load instead of loading silently and bricking `ids.yaml` the first
    time `plan` minted its identity — a deliberate fail-fast.

<a id="decision-453"></a>

453. **An index — and the index behind a named primary key or unique
    constraint — is a third case of 201's rule, not a new one.** `check_names`
    already moved namespace-sharing questions to the dialect because both
    halves are engine-specific; an index is the same shape a third time.
    Measured on PostgreSQL 18.6 (issue #176): `CREATE INDEX ix_n` on two
    tables in one schema, an index named after a table, a named unique
    constraint sharing a name with an index, and a unique constraint named
    after a table are all refused with `relation "..." already exists` — an
    index lives in `pg_class` beside tables and views, and a named primary key
    or unique constraint is backed by an index of that name. On SQL Server an
    index name only has to be unique per table, so the same declarations are
    valid there, which is why `Dialect::indexes_share_namespace_with_tables`
    defaults to `false` and only PostgreSQL overrides it. A check or
    foreign-key constraint has no backing index and stays out of the
    question — measured beside the collisions above, `ALTER TABLE ... ADD
    CONSTRAINT t2 CHECK (n > 0)` is accepted where the table is named `t2` —
    those are per-table and are issue #179's subject.

    This is not in tension with 452's server-dependent limits: a name
    collision in `pg_class` is deterministic and knowable from the
    declaration alone, the same way 452's own structural checks are, while
    index width and key-type eligibility depend on the server's build and
    installed operator classes, which is exactly why 452 leaves those to the
    engine instead of guessing them offline.

    `pbps_dialect::check_index_names` seeds the namespace with every table and
    every module kind `shares_namespace_with_tables` already says belongs
    there (a view, on PostgreSQL), then folds in each table's declared index,
    primary-key and unique-constraint names, checking each against everything
    already claimed. It is called from `declaration_problems` beside
    `check_module_names`, so `validate`, `init`, `plan --db` and `bootstrap`
    all ask it (141).

<a id="decision-459"></a>

459. **Declared constraint kinds share a table-local name check (issue #179).**
     Primary-key, unique, foreign-key and check declarations occupy separate
     model fields, so their maps cannot refuse the same explicit name used by
     two kinds. `Table::constraint_name_conflicts` compares those names once;
     both dialect validators consume it through the existing declaration
     gate. It reports every later claimant against the first, naming both
     kinds. An unnamed primary key contributes no guessed generated name.
     This changes no model serialization, identity, diff or emission behavior.

     Measured on PostgreSQL 18.6 and SQL Server 2025, CHECK and FK sharing a
     name on one table are refused, while a CHECK and an ordinary index of
     that name are accepted. Indexes therefore remain outside this check;
     PostgreSQL's schema relation/index check from decision 453 still handles
     index and named key-backing-index collisions. Generated PostgreSQL names
     remain the separate issue #465.

<a id="decision-506"></a>

506. **A foreign key's two column lists are two different rules, and its width
     is neither of them (issues #475, #476).** 452 settled the shape: a rule of
     this engine is refused offline; a limit of this *build* is left to the
     server. Two reviews then asked for the two halves of one foreign key, and
     the answers differ.

     **The referenced list is refused.** Measured on PostgreSQL 18.6,
     `FOREIGN KEY (a, b) REFERENCES p (x, x)` is `42830: foreign key
     referenced-columns list must not contain duplicates`, and it is refused
     even where a unique index really does repeat that key — `CREATE UNIQUE
     INDEX … (x, x)` is itself legal here — so this is an analysis rule of the
     engine rather than a missing-key error. It is reported once per repeated
     name rather than once per repetition: `(x, x, x)` is one mistake and one
     remedy, while two different repeated names are two mistakes and are each
     named.

     **The local list is not**, and that is the same measurement 452 already
     recorded: `FOREIGN KEY (a, a) REFERENCES p (x, y)` against a composite
     unique key is **accepted**. Refusing it would reject a valid declaration —
     the one direction these checks may not fail in. Two lists, two rules, and
     the tests hold the pair side by side so neither can be "tidied" into the
     other.

     **The width is the server's.** #475 read the validator as checking index
     widths but not foreign-key widths, and the premise is wrong: neither is
     checked here, deliberately (452). Measured on 18.6, `SHOW max_index_keys`
     = 32, a 33-column index is `54011: cannot use more than 32 columns in an
     index` and a 33-column foreign key is `54011: cannot have more than 32 keys
     in a foreign key` — the same number, the same SQLSTATE, and the same
     compile-time constant behind both. An offline refusal at 33 would reject a
     valid declaration on a server built with a larger `INDEX_MAX_KEYS`, which
     is exactly what 452 wrote the rule to avoid. SQL Server's validator carries
     a width rule because there 32 is a product invariant, not a build setting;
     the asymmetry the review read as a gap is the decision. #475 is closed as
     wrong rather than deferred, because a `deferred-review` issue would record
     a fix that must not be made.

     One thing the width measurement adds, and the live test now holds: the
     refusal comes **before** the referenced-key lookup. A 33-column foreign key
     against a parent with no matching unique constraint at all — and on this
     build there cannot be one — is still the width error rather than a missing
     -key one, so the boundary can be measured without the referenced side
     confounding it.

     SQL Server refuses duplicates on **both** lists with one message
     (`Msg 8136`, measured on 17.0.4075.5), and its validator already catches
     the local half. The referenced half is issue #667, not scope here.

<a id="decision-507"></a>

507. **A named primary key and a unique constraint of one table sharing a name
     is the table-local rule's to report, not the relation namespace's
     (issue #498).** Two checks saw the same defect. `Table::constraint_name_conflicts`
     compares a table's primary key, unique, foreign-key and check names against
     each other; `check_index_names` folds every declared index, named primary
     key and unique constraint into the schema's relation namespace, because
     PostgreSQL keeps tables, views and indexes in one (453). Where both a
     primary key and a unique constraint are named `shared`, both fired: one
     `dialect.rejected` and one `schema.name-collision`, on `validate` and again
     on the connected planning and bootstrap gates that run the same list (141).
     The declaration was correctly refused and the operator was handed the same
     mistake twice.

     **The table-local rule keeps it**, on two grounds. It is the narrower
     statement — "constraint names must be distinct within a table" — and it is
     engine-independent: it holds on SQL Server, where `check_index_names`
     returns nothing at all because indexes there have no shared namespace. A
     deduplication in the CLI gate would have had to match prose to find the
     pair; skipping it where the namespace check can see that both claims are
     named key constraints *of the same table* is the same decision made where
     the facts are.

     Nothing else moves, and the tests pin each boundary rather than the
     implementation: an index against a key constraint on one table, a key
     constraint against a table or a view, and the same two key constraints on
     two *different* tables are all still the namespace check's — the last
     because no table-local rule can see across tables — while a check or
     foreign key sharing a name was never in that namespace and stays the
     table-local rule's alone (ADR-0009 §1, 459).

<a id="dec-403-1"></a>

**DEC-403.1. An intent's provenance is either a declaration's annotation or a
current decision, and `resolve` hands every intent in as a current decision
(#403).** `resolve_with_provenance` answers several questions by provenance:
the absorption sweep, and the occupied-target guards for tables and columns. An
annotation of a rename that already happened is expected to sit in a file until
`fmt` removes it, so it may be quiet. A command or a prompt answer this run is
a decision, so one that changed nothing is an `UnusedIntent`, and one that names
an occupied target is refused. `resolve` passed `annotation_count: None`, an
unknown provenance. Every gate read `None` as "not a current decision" and "not
a stale annotation", which is the lenient answer twice. So a library caller
that handed `resolve` an explicit `RenameColumn { from: a, to: b }`, with both
names still declared and identified, got `Ok` and nothing recorded. Before #350
it had got `UnusedIntent`.

The convention is settled in one place, not gate by gate (DECISIONS 246, and
PITFALLS' "one rule, spelled in three places"). `resolve` is
`resolve_with_provenance(…, 0)`: no annotations, so every intent is a current
decision. `annotation_count` is a plain `usize`, so no gate can be handed an
unknown provenance to read its own way. Callers whose intents are annotations
say how many through `resolve_with_annotations`, as `plan`, `validate` and
`deploy` already do.

No command changes behaviour. `pull`, `init` and the dialect helpers pass no
intents at all, so no gate has anything to judge. The tests that described
annotation cases through `resolve` now say so through
`resolve_with_annotations`, so they pin the provenance they mean, not the
lenient default. Pinned by
`a_rename_handed_to_resolve_is_a_current_decision_and_an_annotation_is_not`.

The unused-intent sweep still excused a current rename by absorption, and
absorption reads a source that is absent from the ids file as already vacated
(#973). A `pbps rename` from a name the declarations had only just added,
onto one already identified, therefore reported success. The new name was
minted as an addition, and the rename did nothing. A rename decided in the
current run that the run did not perform is now always an `UnusedIntent`.
Absorption excuses only an annotation, which is a rename recorded on an earlier
run. A current drop still asks the ids file. Pinned by
`a_current_rename_from_a_new_name_onto_an_identified_one_is_unused` and
`a_rename_from_a_newly_declared_name_onto_an_identified_one_writes_nothing`.

<a id="dec-496-1"></a>

**DEC-496.1. On SQL Server a declared constraint name must be free in its
schema, not only in its table (#496; the fourth case of the namespace rule
DECISIONS 201 and 453 moved to the dialect).** Every primary key, unique,
check, foreign-key and default constraint is a row in `sys.objects`, whose
names are unique per schema together with tables, views, routines and triggers.
Measured on 17.0.4075.5: two tables in one schema declaring a check `c`, a
foreign key named like another table's check, and a constraint named like a
table, view, procedure, function or trigger are each refused (Msg 2714, then
1750). An index of that name, or the same check in another schema, is
accepted. PostgreSQL 18.6 keeps a check or foreign-key name per table, and puts
only the index behind a key in its relation namespace (453).

So `Dialect::constraints_share_namespace_with_tables`, `true` by default as
SQL Server's answer and `false` on PostgreSQL, gates
`check_constraint_names`, which runs beside `check_index_names` in the one list
every command asks (DECISIONS 141). Two constraints of one table are left to
`Table::constraint_name_conflicts`, so one defect is reported once (#498).
Names are compared exactly, because validation is offline and cannot know the
collation. A pair differing only in case is refused by a case-insensitive
engine loudly, before anything else of the statement runs, and is a legal pair
on a case-sensitive one, both pinned live.

The same namespace orders a plan. A table renamed onto a name that another
table's dropped check, foreign key, unique or primary key releases has to wait
for that drop, as it waits for a freed index on PostgreSQL (DECISIONS 496).
Measured on 17.0.4075.5: `sp_rename 'dbo.old', 'c'` is refused (Msg 15335)
while a check `c` exists, and succeeds after it is dropped. `rename_order` now
takes the dialect's two answers: an index releases a name only where indexes
share the namespace, and a check or foreign key only where constraints do.
A table moved to another schema carries its constraints (SQL Server's
`TRANSFER`) or indexes (PostgreSQL's `SET SCHEMA`) into it, and a name held
there refuses the move (Msg 15530, measured). So each one the plan drops anyway
goes before the move, addressed by the source name. The ones it keeps are claims
in the destination, and a same-named constraint or index the plan drops there,
on another table, goes before the move too.

The default constraints the emitter names itself are in that namespace too
(#969), and `DF_{table}_{column}` did not say where the table ended:
`dbo.a_b.c` and `dbo.a.b_c` both spelled `DF_a_b_c`, and the second
`CREATE TABLE` was refused. The emitter sees one change at a time, so it cannot
keep a short name only where nothing collides. So the name is now
`DF_pbps_{table}_{column}` when the table's name has no underscore, which makes
the first `_` after the prefix the boundary. Otherwise it is
`DF_pbps_{table}_{column}_{digest}`, with the digest of the qualified column
that a name too long to fit already carried. `pbps_` marks the name as this
tool's, apart from the `DF_<table>_<column>` many teams write by hand. No
environment had been deployed under the old shape, and nothing reads a
generated name back: a drop looks the name up in the catalog. The generated
names are deliberately **not** folded into `check_constraint_names`.
Validation is offline, and cannot tell a column whose default `pbps` will
create from an adopted one whose default already has another name. Claiming
the would-be name for every defaulted column refused a valid database that
held a constraint of that spelling (review of #969). What is left is a declared
constraint spelled `DF_pbps_…` beside a default `pbps` does create, which the
engine refuses at apply; `pbps_` is what makes it unlikely.
A short name never ends like a digested one (`_` and sixteen hex digits, in
either case, since a case-insensitive database folds them). A name that would
is digested as well, so that `dbo.a.b_c_<the digest of dbo.a_b.c>` cannot
spell the digested name of `dbo.a_b.c`.

<a id="dec-465-1"></a>

**DEC-465.1. A declared name that meets a name PostgreSQL generates for an
unnamed primary key or an identity sequence is refused offline, not predicted
around.** The engine names those relations itself (`<table>_pkey`,
`<table>_<column>_seq`, cut to 63 bytes by shortening the longer part first)
and puts them in the schema's one relation namespace, so a declared index or
table under the same name collides with them. Which claimant wins depends on
creation order: created after the table, the declared index fails with
`42P07`; created before it, the engine silently suffixes its own name
(`taken_pkey1`), and the same declaration succeeds or fails by order alone.
Predicting the suffix would make the result depend on apply order and
on objects outside the declaration, so the check refuses the meeting. The
refusal names the remedy that fits the generated relation (#990). For the index
behind an unnamed primary key, name the key or rename the other object. For an
identity sequence, which is named after its table and column and not after the
key, rename the other object: renaming the column moves nothing once the
sequence exists, because `RENAME COLUMN` keeps the owned sequence's name (measured on 16 and
18). Two generated names that meet are
left alone: the engine suffixes one of them, neither is declared, and nothing
records it by name. The suffix is not left alone (#987). When `c` generated
names meet, the engine gives the later ones its fallbacks, 1 to `c - 1`. It
retries with the number on the label and cuts the table name again to fit, so
a 60-byte table's key falls back to a 57-byte cut plus `_pkey1` (measured on 16
and 18). A declared name equal to one of those fallbacks lands by creation
order: created after both tables it fails with `42P07`, and created between
them it pushes the second key to the next fallback. It is refused like a
declared name that meets a first choice. Fallbacks are shared across groups
(#1111): two groups with different first choices can cut to the same fallback,
and then the group that retries second takes the one after it. Four 60-byte
tables agreeing on 57 bytes put the fourth key at `_pkey2` though each group
has two members (measured on 16 and 18). So the check does not bound each group
by its own count. It grows each generated name's reach to a fixpoint: a
claimant can reach its `s`th fallback when its first choice and the fallbacks
before it can each be taken by a different other claimant that reaches them.
Each claimant is judged against the others' reach separately, not as one
creation order, so this may over-approximate. A primary key's index also yields
to constraint names (#1112). PostgreSQL names it with `ChooseRelationName(...,
isconstraint = true)`, so a check or foreign key already named `t_pkey`, in any
table of the schema, sends an unnamed key to `t_pkey1` with no other generated
name in play. Created after the key, the same check leaves the key its name
(measured on 16 and 18). A constraint trigger is a constraint under its own
name, in its table's schema, and does the same; an ordinary trigger does not
(measured on 16 and 18). So for a key, the schema's declared constraint names
and constraint-trigger names count as taken without a claimant to take them.
The engine says which modules are constraints (`declares_a_constraint`). An identity sequence's retry
looks at relations only, and they do not count for it. A declared name in any
reach is refused. Its remedy is a landing claimant's own when taking that claimant out
puts the name out of every reach. Each landing claimant is asked, since the
over-approximation can keep a name in reach without one claimant and not
without another. It is asked once per first choice, because claimants meeting
at one first choice are alike and each question reruns the fixpoint. With `c` names meeting at one first choice, that
is the last fallback, `c - 1`, since the `c - 1` left retry only up to
`c - 2`. Otherwise the refusal says to rename the other object alone. SQL
Server names these objects per table and reports no
generated relation names. Measured on PostgreSQL 16 and 18: short, 60-byte and
multibyte table names generate exactly the predicted names, the declared index
created afterwards fails with `42P07`, and a name taken first yields
`taken_pkey1`.

<a id="dec-975-1"></a>

**DEC-975.1. A generated SQL Server default is renamed with its table and its
column (#975; follows DEC-496.1's naming).** `sp_rename` renames a table or a
column and leaves its default constraints as they are, so a default keeps the
name built from the old table or column. A new table declared under the old
name, or a new column under the old column name, then generates that name again
and is refused (Msg 1750, measured on 17.0.4075.5). The name is `pbps`'s own,
so it follows:

- `RenameTable` carries the columns that have a default when it runs, by their
  names then (`defaults`). The emitter renames each default after the table's
  rename, to the name the new table would give it.
- `RenameColumn` renames its column's default in the same batch. When the
  plan also renamed the table, it carries the old table name (`table_was`) and
  looks for the default under both tables' names, since a table rename whose
  target was taken leaves it under the old one.

Each rename happens only if the constraint still has the name `pbps` generated
(compared past padding, DEC-954.1), so an adopted default under a name `pbps`
never chose keeps it. A target name another object in the schema already
holds is left alone as well, so the table or column rename it follows still
runs (review of #988); where the default goes instead is DEC-981.1's. Deriving the name from
a uid instead would have left
names that no longer say which table and column they belong to, which is the
reason `pbps` names defaults at all. Both fields are `#[serde(default)]`; per
DECISIONS 145 no plan format bump is needed before the first release.

<a id="dec-507-1"></a>

**DEC-507.1. The ledger names are reserved only as the two qualified tables
the ledger is: `public.__pbps_state` and `public.__pbps_lock` on PostgreSQL,
`dbo.__pbps_state` and `dbo.__pbps_lock` on SQL Server (#185, #507; narrows
DECISIONS 274).** DECISIONS 274 reserved the two names in every schema,
because the reader hid them wherever they appeared, and a declaration it hid
was created and then invisible. That was a statement about the filter, not
about the ledger. DECISIONS 284 then fixed where the PostgreSQL ledger lives,
the schema `LEDGER_SCHEMA`, `public`, and left the qualification of the pull's
filter to #185. With #185 done, the filter and the validation read the same
qualified names (`catalog::is_ours` on each engine, which compares schema and
name together). So `app.__pbps_state` is an ordinary project table again: the
pull shows it, and a declaration of it is valid.

DECISIONS 274's two rules still hold, now on the qualified names:
- **by name and never by prefix**, so `public.__pbps_customers` is visible and
  valid;
- **the filter and the validation are one list read two ways**, so neither
  can hide or refuse what the other does not.

The case is exact too. PostgreSQL's `Public.__pbps_state` is another
schema's table. On SQL Server the comparison is made exact against trailing
space padding (#954).

`the_filter_hides_exactly_the_qualified_names_the_validation_refuses`
(`crates/pbps-pg/src/catalog.rs`, the renamed form of the test DECISIONS 274
names) ties the two together. `the_pull_keeps_project_ledger_names_beside_the_real_ledger`
(PostgreSQL live suite) checks that only the two `public` ledger tables are
hidden, and that a project's same-named tables in another schema stay visible
and valid.

<a id="dec-981-1"></a>

**DEC-981.1. A generated default whose new name is taken moves to its digested
name, not its old one (#981, amending DEC-975.1).** DEC-975.1 left such a
default under its old name, so that the table or column rename it follows
would still run. But the old name is exactly the one a later change in the
same plan generates again: a new column under the old column name, or a new
table under the old table name. Measured on 17.0: renaming `dbo.t.c` to `d`
beside an object `dbo.DF_pbps_t_d`, then adding a defaulted `c`, was refused
by `ALTER TABLE ... ADD [c] ... CONSTRAINT [DF_pbps_t_c]`.

The fallback is the digested name for the same column,
`DF_pbps_<table>_<column>_<digest>`. The digest is over the qualified column
(DEC-496.1), so no other column generates that name. When the generated name
is itself the digested one, which happens for every table name with `_` and
for names too long to keep, the fallback is a digest seeded with one more part.
Otherwise the fallback would be the taken name again, and the default would
stay where it is (review of #1200). The fallback is used only when the target
is taken, and when the fallback is taken too, the default stays where it is.

A later rename looks for a default under both of the names `pbps` may have
left it under, the generated one and the digested one, so a default parked at
its fallback still follows its table and column. An adopted default under a
name `pbps` never chose is still left alone.

The connected plan's namespace walk (`refuse_occupied_objects` in
`pbps-cli`) moves a default by the same rules, using the same name functions,
and its read covers the fallback names too. Otherwise the walk would keep the
default under its old name and refuse a plan whose emitted SQL frees that
name (review of #1200).

Pinned by `a_default_whose_new_name_is_taken_frees_its_old_one` (SQL Server
live suite). `a_renamed_tables_and_columns_generated_defaults_follow_them` now
expects the fallback name where DEC-975.1 kept the old one.

<a id="dec-1600-1"></a>

**DEC-1600.1. A state records the uids of what the database holds, not every
uid the ids file names (#1600).** The differ creates a table only for a uid its
base side lacks, and a connected plan's base side is the recorded state's ids.
`bootstrap`, `snapshot` and `baseline` recorded the whole ids file beside a
schema read back from the database. So a table the ids file named but the
database did not hold was recorded as held. Two ways this happened: a table
whose declaration was not part of the bootstrap, or one dropped before a
`baseline` or a forced `snapshot`. The next `plan --db` neither created it nor
reported it, and its `apply` recorded it as built: a wrong recording with a
single deployer.

Each of the three now records `ids.without(missing)`: the ids file less the
tables `managed_state` reports missing and their columns. Tombstones stay,
since they record retired identities, not held objects.

Missing must mean absent, not hidden. On SQL Server `sys.tables` is filtered by
metadata visibility, so a table in a schema this login cannot view, or under an
object `DENY`, reads as missing. Before pruning, `prove_tables_absent` runs
DEC-1192.1's proof on the missing tables' schemas. Where it fails, the command
is refused by name rather than taking the table out of the managed set. A
PostgreSQL role reads every `pg_class` row, so nothing is hidden there.

Roles are not pruned. On PostgreSQL a missing role is refused, not created, so
pruning would change nothing. On SQL Server `sys.database_principals` is
filtered too, and no proof existed for it yet; DEC-1606.1 adds one and prunes
SQL Server's roles.

The pruning sits at those three callers, not inside `StateSnapshot::new`. They
are the paths that knowingly record ids beside objects the database lacks, and
`managed_state` names exactly which. The apply and staged paths record the
plan's ids beside the schema read back after it. Pruning there by schema
membership would turn any table a read leaves out into a `CREATE` of a table
that exists.

A differ guard, treating a base uid whose table the base schema lacks as absent,
was the alternative. It would also change what every other caller of the
differ sees, for a state no recording path now writes.

Pinned by:
- `a_state_keeps_only_the_uids_the_database_holds` (unit);
- `a_table_bootstrap_did_not_build_is_created_by_the_next_plan` (PostgreSQL
  live suite), which covers bootstrap, baseline and a forced snapshot, and
  fails at each when that path records the whole ids file again;
- `a_hidden_table_is_not_recorded_as_missing` (SQL Server live suite), which
  fails without the proof.

<a id="dec-1606-1"></a>

**DEC-1606.1. A SQL Server state records a role as missing only once the
database proves it lacks the name (#1606; completes DEC-1600.1).** `snapshot`,
`baseline` and `bootstrap` recorded every role uid the ids file names. A
managed role dropped by hand before a `baseline` or a forced `snapshot` was
recorded as held, so the next `plan --db` emitted no `CREATE ROLE` and its
`apply` recorded the role as present: a wrong recording with a single deployer.
Each of the three now records `without_roles(...)` beside DEC-1600.1's
`without(...)`, taking out the roles `managed_state` reports missing.

Missing must mean absent, not hidden. `sys.database_principals` is filtered by
metadata visibility, measured on the pinned 17.0 image: a login without
database `VIEW DEFINITION` sees only the roles it belongs to, and an effective
`DENY VIEW DEFINITION` or `DENY CONTROL` on a role, to the login or to a role
it is in, hides that role even from a login holding database `VIEW
DEFINITION`. Before pruning, `absent_roles` asks `DATABASE_PRINCIPAL_ID` for
each missing name. That function is not filtered: it resolves the role under
each of those `DENY`s and for a login holding only `CONNECT`, and answers NULL
only for a name the database lacks. A name it resolves refuses the command by
name, and the state keeps the uid.

A permission proof, as DEC-1192.1 gives for tables, was the obvious shape and
is wrong here. `ALTER ANY ROLE` alone shows every role while
`HAS_PERMS_BY_NAME(NULL, 'DATABASE', 'VIEW DEFINITION')` answers 0, so asking
for that grant would refuse a login that sees everything. Asking by name also
needs no scan of `sys.database_permissions` for a `DENY`, and refuses only for
the names being recorded. A name that resolves to a user, not a role, is
refused too: whatever it is, it is not absent.

PostgreSQL's roles are not pruned. They are the cluster's, a plan refuses a
missing one rather than creating it (`refuse_missing_cluster_roles`), so
taking its uid out would change no plan.

Pinned by:
- `a_state_keeps_only_the_role_uids_the_database_holds` (unit);
- `a_hidden_role_is_not_recorded_as_missing` (SQL Server live suite): a
  `baseline` and a forced `snapshot` by a login denied the role are refused by
  name and the state keeps it, which fails when pruning skips the proof; a role
  dropped by hand is created by the next plan and verifies clean, which fails
  when the role is not pruned.

<a id="dec-1796-1"></a>

**DEC-1796.1. New drop and baseline reasons are nonblank values; historical
reasons remain text.** `pbps_model::Reason` rejects a string whose `trim()` is
empty, including Unicode whitespace, and otherwise preserves it verbatim.
The three drop intents carry this type. Their CLI arguments and `baseline`'s
argument parse it before project discovery, so a blank reason is a usage error
(exit 2) and cannot change an identity file or ledger. The prompt constructs
the same type after its existing line trimming; Compose reaches it through
the ordinary CLI, without a second semantic validator in the UI.

Checking only dispatch or the prompt leaves another input channel able to
record unexplained intent. Conversely, changing `Tombstone.reason` or
`StateSnapshot.reason` to the new type would refuse old audit history already
written with a blank reason. Those persisted fields stay `String`; converting
a validated new reason back to text does not rewrite their format. This is no
reason-length policy and does not repair historical entries.

Pinned by construction/serde refusals and legacy-record read-back, both-dialect
CLI tests for unchanged identity bytes and verbatim nonblank reasons, prompt
and Compose refusals, and baseline ledger preservation on real PostgreSQL and
SQL Server. Missing-project and unreachable-target controls verify that the
CLI refusal precedes I/O.

Superseded by DEC-3406.4 (#3406): a tombstone with a blank reason is no longer read back; `IdsFile::validate` refuses it by name.

<a id="dec-1791-1"></a>

**DEC-1791.1. Several explicit identity decisions resolve as one batch, never
as persisted partial answers.** A normal edit can remove or rename several
objects. The single-intent commands resolve the complete declarations, so each
was refused by the other unanswered decisions and neither recorded anything.
`pbps intent` takes repeatable two-value rename/drop options, requires at least
one, and validates qualified name shapes and nonblank `Reason` values before discovery.
CLI keeps a nonempty `IntentBatch`; existing commands construct a singleton.
Loaded annotations precede the supplied decisions in one ordinary resolution,
and only a complete success writes the ids file. No differ, identity format,
SQL, or prompt semantics change. Persisting partial answers would contradict
SPEC §6.3 and create a second artifact capable of replaying stale decisions.

Human and JSON reports share one complete batch remedy. It keeps supplied
valid-but-unrecorded decisions, gives each drop its own reason placeholder,
and lists rename alternatives without selecting them. Provisional table-derived
choices remain conditional. Existing cross-shell quoting and safe placeholders
apply to names and reasons; the report never turns a value into shell syntax.
The JSON note is emitted once, not copied into every blocker. MoveRows and
Compose's batch UI remain separate surfaces.

Pinned by both-dialect CLI flows for multiple drops, renames and mixed choices,
table/role identities, repeated drops and stale explicit-rename refusals,
unchanged bytes on partial/conflicting/unused
answers, before-I/O malformed-input refusals, and shared human/JSON remedies.
Unit cases cover ambiguous and provisional choices and shell-sensitive values.
Real SQL Server and PostgreSQL forced-pull cases require the complete batch
remedy and verify both drop reasons while preserving the ledger history (#1821).

<a id="dec-1797-1"></a>

**DEC-1797.1. Every offline baseline carries validated identities; a file
snapshot also proves each live identity is held by its schema.** Parsing a
snapshot checked its outer version, not its nested ids. A corrupt nested
version or duplicate mapping was accepted, and an empty schema retaining live
uids could report a false no-op. `ValidIds` is constructed only through
`IdsFile::validated`, exposes no mutable access or deserializer, and is the
identity field of `Baseline`. The ordinary validation rules therefore govern
both file and Git sources. File admission additionally calls `check_held_by`:
each live table, column and role must exist under its mapped name. Tombstones
need no live object, and untracked schema objects need no uid.

The membership check stays file-only. A Git commit can retain identities
beside deleted declarations awaiting explicit intent. Git's internal mappings
must still be valid; repairing only the working file does not repair the
historical evidence, so the user commits that repair or selects another
revision. Git read failures being mistaken for absence remain #1814's scope.
`StateSnapshot` and connected recording retain their existing representation
and DEC-1600.1's boundary; no ledger format, differ or SQL semantics change.

Pinned by unit membership/validated-admission cases and both-dialect CLI
cases covering every supported snapshot version, no-op/addition/rename
previews without Git, corrupted mappings and schemas, unchanged pending ids
and existing outputs on refusal, and committed Git repair. A real PostgreSQL
ledger export with a grantless role remains a no-op; removing that role from
the exported schema is refused without changing the working ids or ledger.

<a id="dec-1851-1"></a>

**DEC-1851.1. Translate a plan address through its holder at an explicit
boundary, using one borrowed identity index.** `PlanNames` derives table,
column-owner and role histories from the ordered changes and the final ids
file. Untouched table owners come from that file; touched owners come from
UID-bearing changes. No catalog name or tombstone manufactures a UID.
Construction refuses contradictory sources, simultaneous holders and an end
state that disagrees with the supplied ids. A tracked holder, an unmanaged
address and a vacated managed address are distinct answers. Vacancy does not
prove that an engine's catalog namespace is free.

A whole-plan `to -> from` map loses intermediate moves and changes ownership
when another identity takes a vacated name. Final-name projections ask `End`;
removals and catalog dependency reads ask `Before(i)`. In particular, collecting
preflight removals must not call its final-name projection: in `drop a; rename
b to a`, that records the drop against `b` (DEC-1770.1). Column histories keep
the owning table UID, so table and column rename chains compose without a
second name walk. Attach retires ordinary column identities; detach introduces
the column identities supplied by its shape and the final mapping.

The index borrows its change slice. A pass cannot mutate that slice and keep
using the same index; a pass that changes order constructs another index for
the resulting order. This derived view has no serialized representation and
does not change saved-plan bytes, rename intent, engine SQL, namespace
allocation or the apply guard's observation policy. The remaining dedicated
step replays and apply-guard migration are separate slices of #1772.

Pinned by the index's boundary, handoff, owner, lifetime and generated-sequence
tests; a compile-fail example for stale use across mutation; consumer rename
chain tests; and both engines' existing live removal-handoff regression.

<a id="dec-1868-1"></a>

**DEC-1868.1. Cost and key consumers select an identity at the statement
boundary before asking for its catalog name.** Both cost estimators and SQL
Server's retyped-key reader use `Before(i)`. An identity removed earlier is
absent, not the new object that takes its address. Unmanaged catalog names
remain readable where the consumer previously read them; a table created by
the plan has no starting catalog instance. A new SQL Server column is excluded
from the old-column key probe, while a missing old column still refuses.

PostgreSQL estimates retain the column UID's first managed spelling, which
can begin after `Start`, instead of treating the start of managed scope as
physical creation. `column_first` reports spelling history; it does not give
a detached column a UID before detach or prove a stored catalog source. This
preserves the estimator's existing CHECK/statistics lookup after detach then
rename. Cost classification, per-statement strategy, prefix-sensitive removed
CHECK facts, emitted SQL and saved-plan encoding stay with their existing
owners. Cost-index failure is advisory unavailable output, as catalog-read
failure already is (ADR-0012 §3).

This index does not cover unscheduled logical changes or physical column
lineage across scope changes. Resolver's ordinary prefix can contain a logical
table-name swap before catalog allocation has made it executable; its
ownership migration remains #1871, coordinated with #1776. Attach/detach
retire/introduce managed column UIDs while keeping physical columns. The
PostgreSQL drop reader and dependent weaving retain their existing lookups
until #1875 supplies that projection. Weakening the index or treating a
missing UID as proof of physical absence would change existing behavior.

Pinned by real-engine cost-name handoffs, SQL Server new/old column controls,
and the detach/rename CHECK-cost case. Restoring each removed replay body
while retaining its new API wiring makes its boundary regression fail at
runtime. First-spelling tests also pin absent and unknown UID controls without
extending the managed lifetime.

<a id="dec-1875-1"></a>

**DEC-1875.1. Track physical sources separately from managed identity, and
select a dependent's owner at its insertion boundary.** Attach and detach
change the managed UID scope without creating or dropping a catalog column.
`PhysicalSources` owns the borrowed `PlanNames` view and adds sparse physical
histories over the same immutable order. Recorded schema and ids supply
inherited columns and ordinary identities retired by attach. Creation and
actual removal end continuity; a rename or ownership transition does not.
Stored, created, retired and unavailable are distinct results. There is no
fallback that binds an old dependent to the next holder of its name.

The PostgreSQL drop reader asks for the stored source before each removal;
the module-dependent planner and apply check follow that same source forward.
A synthesized or moved default uses its boundary's column UID or partition
UID and typed change, even when the declarations describe the other scope.
Standing-partition recursion and the existing two-plan refusals remain their
own policy. A splice discards its borrowed view; subsequent lookups rebuild
from the resulting order. SQL emission, catalog dependency enumeration and
namespace allocation remain outside this pure projection.

Measured on PostgreSQL 16 and 18: a detached column's drop releases its existing
FK; own defaults can be removed and restored around a function replacement on
either side of attach and detach. The connected planning and apply checks then
execute the exact emitted SQL. A partition default restored before its parent's
column rename must use the old spelling at that boundary; the later rename
carries it. Restoring the final spelling there fails execution. Managed UID
lifetimes remain unchanged, and inherited columns receive no invented UIDs.
A parent's release moved before its table rename keeps the parent's UID and
uses its earlier name, so the engine still removes the child's own default.
The standing relation is spelled at each lookup boundary as well; comparing
its final parent name with that earlier statement would refuse this plan.

Expression origin is separate from boundary ownership. Restoring a parent's
unqualified default before attach still needs the parent's schema, even
though the child then has a column UID. The projection exposes the physical
table UID alongside the current owner; synthesis retains the existing
`SetPartitionDefault` expression-origin fields for an inherited fallback on
either side of attach. Ordinary own defaults use the boundary's column UID.
There is no new serialized change or expression rewriting. On both engines,
calling the child's same-named function instead returns the wrong value;
with no such function, losing the parent's schema fails execution outright.

<a id="dec-2298-1"></a>

**DEC-2298.1. A partitioned-table rebuild requires recorded identity intent.**
`pbps rebuild-table <table> --reason <why> --max-rows <N>` records a pending
blocking rewrite in `schema.ids.json`, like `move-rows`: source identities,
reserved replacement identities, desired-schema fingerprint, positive row
cap, reason, date and the project repository's operator. Commit this file
with the declarations; the command never commits for the user. Repeating the
same approval preserves its audit fields and reserved identities. The git
HEAD supplies the source tree; unreadable history is an error. Inherited
partition columns retain their parent's ownership and receive no extra UIDs.
No risk word or non-interactive identity inference supplies this permission.

PR1 exposes a typed logical payload but refuses planning and saved-plan
admission of every pending rebuild. Source identities stay live; reservation
does not authorize an ordinary drop/create. Only the future order expansion
may install replacement identities, using effects and settle without another
pass or rank. Execution remains unavailable until the complete route ships.
That route must show observed rows and `pg_total_relation_size`, call the plan
a blocking rewrite, run ANALYZE after copying, and refuse publication trees
and unmanaged dependents by name. Unreadable catalog facts are refusals, not
empty sets. These connected requirements have no permissive offline default.

<a id="dec-2298-2"></a>

**DEC-2298.2. Pending rebuild source identities remain fixed until permission is withdrawn.**
Every identity intent targeting a covered table or column is refused by name,
including declaration annotations and batched decisions. Automatic identity
resolution may not discard or rename a covered UID either. The remedy names
the rebuild's source UID: remove its entry from `rebuilds` in the identity
file and commit the withdrawal before retrying. This follows `move-rows`,
whose recorded permission is withdrawn by removing its `moves` entry; no new
cancel command or allow word is introduced. Reapprove against the changed
source if a rebuild is still wanted. Identity files are validated before any
write, and the shared CLI ledger boundary validates every snapshot's IDs.
Before classifying appeared or disappeared names, resolution treats the union
of source and replacement membership as owned by the pending expansion.
Omitted source members keep their live UIDs; new replacement members retain
only their reserved UIDs. These member changes require no separate identity
intent and never become ordinary rename candidates or tombstones.
If a snapshot omits any source table or column, its pending rebuild is omitted
as a whole; retaining only the parent cannot describe a valid lineage. An
empty managed RANGE parent is still a rebuildable tree: PostgreSQL permits
it without children, and changing its key still requires replacement.

<a id="dec-2298-3"></a>

**DEC-2298.3. Rebuild approval and qualification fingerprint one canonical schema.**
The differ owns a shared canonical-schema constructor using the supplied
dialect's type normalization. Both the recorded target checksum and every
qualification use this form, including shape comparisons against catalog
reads. CLI spelling is not an approval boundary: `int` and `integer` must
agree offline and connected. A different type or modifier still invalidates
the approval. No alias table or separate CLI fingerprint is maintained.


<a id="dec-2298-4"></a>

**DEC-2298.4. Rebuild parts carry reserved identities without execution authority.**
The model owns the logical root, typed row-copy projection and ANALYZE-tree
payloads. PlanOwners accepts intermediate addresses only from a validated
recorded approval and preserves source/replacement UIDs independently of their
same final names. An address is naming metadata, not catalog occupancy proof;
shared slots still decide name claims and releases. Inherited columns receive
no new identity. Copy requires both trees, reads source rows/columns and writes
destination values; ANALYZE reads the replacement rows. Existing effects and
settle derive their order. Completion/swap/restoration obligations belong to
the later expansion, never fabricated schema keys or another rank/pass.
Until the complete route ships, a logical root has no physical effects and is
refused by name. Certification, saved-plan admission and both real emitters
also refuse roots and partial rebuild parts, even without a pending record.
Existing operation, SQL, saved wire and checksum behavior is unchanged.

<a id="dec-2298-5"></a>

**DEC-2298.5. Table-root dependency evidence is lossless and non-executable.**
Module/Table(UID) roots and catalog object/attribute identities preserve every
direct edge, binding and action owner across diamonds and clones. Each reverse
read distinguishes absent, unreadable and read-empty. Closure validates cycles
without ordering operations; external referenced keys are evidence, not teardown.
Observed PKs supply teardown; desired typed definitions supply restoration.
The module adapter preserves existing lists and byte oracles without claiming
catalog completeness. Collection and expansion remain later slices; no execution
authority is enabled.

<a id="dec-2298-6"></a>

**DEC-2298.6. PostgreSQL dependency collection preserves physical evidence.**
The engine routes Module/Table roots to a transaction-scoped collector, separate
from the unchanged module compatibility route. Catalog-local relation, attribute,
row/array type, exact routine and key bindings retain ownership and every direct
edge, including partition clones, inherited checks, TOAST and PG18 NOT NULL.
Unknown kinds remain named, unrepresentable evidence. Missing source members and
unreadable reads refuse; SQLSTATE 42501 is retained with its source error.
Publication membership reads all three raw modes and ancestors: the convenience
view omits empty partitioned parents. Evidence grants no execution authority;
PR4 must lock and recertify before execution. No ordering or admission changes.


<a id="dec-2298-7"></a>

**DEC-2298.7. Table retirement requires removal of its inbound bindings.**
An inbound FK surface can retain its declared name while its Final incarnation
binds a reserved replacement table UID. DropTable requires NotBoundTo the
retiring UID, rather than absence of that surface. Portable effects carry the
typed target of each FK incarnation; graph and independent replay use those
facts. Only a known different UID proves release. Omitted, unreadable or
contradictory binding evidence remains conservative. Retirement edges order
old-bound or unknown producers/removers, and ordinary plan byte oracles remain
unchanged. This grants no rebuild admission or lowering authority.


<a id="dec-2298-8"></a>

**DEC-2298.8. A replacement tree owns its parts before taking its final names.**
A partitioned-table rebuild copies into the temporary tree before building
its own indexes, PK/unique constraints, checks and independent leaf indexes.
ANALYZE follows the copy; effects order it with part construction. The own
parts and statistics must be complete before the name swap. External binding
restoration, including incoming FKs, views, routines, triggers and grants,
follows the swap, and the old tree is dropped last.

Partitioned indexes use an explicit parent-only build, explicitly named leaf
indexes and explicit ATTACH PARTITION operations. Constraint-backed keys also
need corresponding leaf constraints before attachment. PostgreSQL does not
support USING INDEX on a partitioned parent: its parent key uses ALTER TABLE
ONLY ADD CONSTRAINT; leaf keys can use their explicitly created indexes.
The typed recipe owns the clones through the parent index and claims their
slots. It never creates a recursive parent index and adopts a matching leaf
index. Independent leaf indexes remain unattached and follow the parent-owned
construction, preserving DEC-1688.1.

Clone allocation uses the engine's default derivation for the final leaf
name when typed slots prove it free at that boundary, otherwise a
deterministic suffix. Catalog names and typed definitions supply the facts;
object-description text is not a name parser. A name still held by the source
must be released through shared slots before a replacement claims it, by
moving its holder to a backup name or dropping it. Table renames alone do not
rename their indexes. Effects, shared slots and settle own every edge; there
is no additional pass, rank or tie-break. This decision does not enable
rebuild lowering, certification, admission or execution.

<a id="dec-2298-12"></a>

**DEC-2298.12. Approving a rebuild switches the identities; a lineage record keeps the history.**
This supersedes the pending-only rules of DEC-2298.1 and DEC-2298.2 (maintainer
decision, 2026-10-24). `pbps rebuild-table` writes, in one edit of
`schema.ids.json`, the replacement UIDs of the table and its owned columns as
live entries, the source UIDs as tombstones carrying the approval's reason,
operator and date, and one `rebuilds` record keyed by the source parent. The
record keeps `source -> replacement`, the target checksum, `max_rows`, reason,
operator and date, and stays after the rewrite runs: it is what lets an
environment that still holds the source learn what to rebuild. There is no
pending state, so the covered-UID freeze and the union of source and
replacement membership are gone and later identity intents on the table are
ordinary ones. The file is whole only while every source UID is a tombstone and
every replacement UID is live or retired; anything else (half a withdrawal, a
lost replacement) is refused by name and never read as "nothing to rebuild".
The two ends are related by identity and never by equal names: the record keeps
the replacement parent and, for each replacement column that carries a source
column on, the source UID it continues (`replacement_root`, `continues`, paired
by name at the approval, the one moment that is evidence of it). A rename of
either end afterwards leaves the pairing alone, a re-approval keeps it, and a
member the approval never paired is an addition. A current approval cannot yet
rebuild into another name, so a plan from an environment holding the source is
refused by name when the replacement parent was renamed since; a stale one is
refused with the re-approval command first.

A plan reads each record against what the environment's baseline holds of it:
the replacement parent means nothing to rebuild; the source parent means the
record supplies the rebuild, provided its target checksum still matches the
declarations, otherwise the plan is refused with the re-approval command
(re-approval keeps the source and rewrites the rest against the declarations,
and needs identity resolved first); neither means a new environment, which
creates the replacement directly. Parts of both, or a parent without its
members, are refused. A chain `B -> N -> M` is a record per link, and an
environment holding an older link is qualified for **one composed rebuild** to
the latest link against today's declarations, not for each link in turn: the
earlier links' declarations no longer exist to be applied, and walking an
environment through them would copy every row several times. Only the latest
link's checksum must match the declarations, and the endpoints are held to the
shape of one rewrite without a net key change (each link met that rule at its
approval, and `A -> B -> A` ends where it began). Every link's `max_rows` applies,
so the strictest is the cap of the one copy. Columns compose along the lineage
UIDs (inside a link along the pairing the approval recorded, between links by
UID, so a rename in between is followed), and their conversions compose as nested casts
through the types each approval kept in the record's `types`; ordinary edits
between two approvals fold into the next cast. A column born along the chain
has nothing to read in the environment. The plan presents the composed rebuild
for review, the qualified root carries the earlier links, and preparing it for
execution is refused until the composed copy is lowered. Stopping at an
intermediate link means deploying the revision that approved it. An
environment holding parts of two links, or a chain whose records the
identities around them contradict, is refused. A second key change against a
committed approval starts the next link; a repeated call is a re-approval.

`--withdraw` is the offline inverse: it restores the source UIDs and drops the
tombstones, the replacements and the record. It undoes the newest link of a
chain, since the live table is the newest link's replacement, and refuses when
a replacement was dropped since or when the sources' names are taken. An environment whose ledger holds the replacement while the
files no longer record the rewrite (withdrawn afterwards, or an older revision,
including a `revert` target) is refused by name: the baseline's own record
proves the rewrite was applied, and neither a drop and create nor a reverse
rebuild is planned. A deliberate drop of the replacement, which tombstones it,
is an ordinary drop. A saved plan carries the record like any identity entry
and is admitted only when it validates. The record's `types` and a root's
`earlier` are omitted when empty, so no existing byte changes and plan and
state versions stay; a file written under the pending rules fails validation
by name. Execution stays refused until the complete
route ships (DEC-2298.1).

A recorded conversion (#2331) is keyed by a column's UID, and approval retires
the source columns' UIDs. So an approval, including a chain's next link, is
refused by name while a conversion is recorded for a column it retires: apply
the conversion first, or delete its entry. The same file is unreadable by name
if a merge brings the two together, and `--withdraw` takes the conversions of
the replacement columns it removes, as it takes the replacements' moves.
Carrying a conversion into the replacement and applying it in the copy is
deferred to lowering the copy (PR4b).


<a id="dec-2414-1"></a>

**DEC-2414.1. Planning requires the recorded drop intent for every tracked
identity removed from its baseline, including one absent from the checkout.**
Measured on SQL Server 17.0.4075.5 and PostgreSQL 16.15/18.6, removing a table,
column, role or managed type refuses while its local UID remains, but plans
its removal when that UID is missing. Offline previews have the same gap.
Identity resolution therefore also reads the recorded baseline and requires
its disappearing UID's tombstone, using the existing reason blockers and
remedies (SPEC §7.1). It shares the removal inventory with checkout ancestry
(DEC-2397.1), including the same projection of pending explicit renames. It preserves reviewed UID bindings and writes no inferred
identity. PostgreSQL role removal still revokes and unmanages the role; it
never drops the cluster principal.

An absent-name drop command also measured as success with no recording. Only
a matching recorded retirement excuses a repeat; an unknown name uses the
existing unused-intent refusal. A redeclared name is not a prior retirement.

Non-UID objects keep their existing boundaries: modules use git history
(ADR-0002), reference rows use their declared keys (ADR-0005), SQL Server
computed columns remain table parts (DEC-1174.1), and constraints, indexes and
row policies retain their reviewed risk gates (SPEC §7.2). This adds no reason
requirement to those objects and changes no saved-plan or identity format.


<a id="dec-2298-13"></a>

**DEC-2298.13. Rebuild links preserve conversion history and copies pin typed conversion stages.**
Maintainer decision, 2026-10-28: each link keeps the conversions it carries,
paired with replacement column UIDs; the global conversion map remains
restricted to live columns. Approval carries the conversion to the replacement;
withdrawal restores its source ownership. A composed copy follows column UIDs
and applies each link's conversion over the preceding value, retaining the
intermediate type and collation. `CopyColumn` persists that ordered sequence,
including optional `USING` expressions, rather than inferring historical
expressions from the final live conversion or embedding SQL in type names.
Empty fields are omitted. The plan format advances to 57 and state to 35;
if published JSON schemas change, the coordinated schema set is 69.


The connected continuation completes the existing prepared expansion. Its final
observer retains the expansion's explicit addresses and complete typed catalog
facts in memory, so it does not reconstruct temporary ownership from endpoint
names. It adds no settlement or constraint union. Preflight creates only an
empty temporary replacement tree and asks PostgreSQL to evaluate its bounds
over the typed copy projection. Apply locks the recursive source tree before
re-reading its shape, dependency closure, row count and bounds, then executes
copy, statistics, swaps, restoration and retirement in the ordinary transaction.
Snapshot and baseline install the link identified by the environment's ledger;
a missing or partial link refuses rather than guessing from equal names or
shapes. The ordinary failure audit may record the unchanged source state;
replacement identities are installed only with a successful rebuild commit.

<a id="dec-2501-1"></a>

**DEC-2501.1. Database coordinates scope names and ownership, while UIDs stay project-global.**
A SQL Server instance project holds a nonempty map of database names to the
unchanged per-database Schema, Loaded data and identity files (#2280 A1).
An InDatabase value requires its database; no optional coordinate or invented
UID stands for a named module or grant. Identity files remain per database,
including tombstones. Read and validate every file before exposing the shared
UID reservation pool; reject cross-file UID collisions naming both databases.
New and observed identities reserve against that pool. Observations use the
existing deterministic salt walk, in database-map order, rather than embedding
a database into a UID. No ownership consumer receives a flattened IdsFile.
The A0 measurements (#2500) demonstrate why resource-index scoping alone loses
weave roots and makes PlanNames refuse legitimate equal addresses. Merged
ordering, origins, plan checksums and deployment remain A3 and later work.

<a id="dec-2501-2"></a>

**DEC-2501.2. Named-database layout uses an explicit loading API until consumers carry its coordinates.**
`databases:` is a nonempty unique list for SQL Server, with declarations under
the schema root's database directories and schema.ids.json in each. Database
names must be usable directory components; this is no claim about engine
identifier equality. Git metadata components (`.git` and `git~1`, ignoring
ASCII case and trailing dots/spaces) refuse because their declarations cannot
be tracked, even when git add reports success. Root-level identities, loose
declarations, undeclared folders, directory aliases and escapes refuse instead of silently disappearing.
A missing identity file means a new identity map; empty, invalid, nonregular or
unreadable files refuse. Config::parse_project, Project::load_project and the
per-database loader expose the A1 foundation. Legacy Config::parse and
Project::load continue to accept only the flat layout, so CLI and historical
readers cannot accidentally flatten a new instance project before A3 exists.
Absent databases retains existing configuration bytes and the existing loader.
Only the editor-schema set advances; Schema, ids, plan and ledger wire formats
do not change in this slice.

<a id="dec-1846-1"></a>

**DEC-1846.1. New move-row reasons use the shared nonblank value; historical moves keep text.**
`Intent::MoveRows.reason` carries `pbps_model::Reason`, as the drop intents do
(DEC-1796.1). The CLI already parses this type before project discovery; it
now passes the value through dispatch rather than turning it back into text.
Checking only CLI input leaves JSON deserialization able to supply a blank
new intent, which the resolver measured as recording unchanged. The shared
type refuses empty and whitespace-only values, including Unicode whitespace,
without another validator, and preserves meaningful text verbatim. Convert
to text only when writing the historical `Move` record.

`Move.reason` stays `String`: existing blank reasons in `schema.ids.json`
remain readable and are not repaired or reinterpreted. Missing and non-string
historical reasons still refuse. Serialized valid intents and stored moves
retain their shape, so no identity, plan, state or published-schema format
version changes. Valid bounds and idempotent repeated intent are unchanged.

Pinned by JSON intent refusal (the revert witness), historical identity
loading with damaged-record controls, and an offline CLI regression for
unchanged identity bytes on refusal, verbatim recording and repeated intent.

Superseded by DEC-3406.4 (#3406): a move with a blank reason is no longer read back; `IdsFile::validate` refuses it by name.

<a id="dec-2600-1"></a>

**DEC-2600.1. The identity tree layers on `IdsFile`; the code settles four points the design left open.**
`pbps-model::ids_tree` converts between the unchanged `IdsFile` and one file
per declaration file (design-2600). `format` is the layout version of a file;
`IdsFile.version` stays the meaning of the mapping, so no plan or state
format moves. The loader checks structure, not spacing: blank lines carry no
meaning and a merge may leave one more or fewer, so only the canonical-bytes
check will flag them. Where the design was silent: (1) a retired partition
child is a tombstone record in its parent's `partitions` section, because it
no longer has a file of its own; a dropped file refuses live partitions and
columns but may hold such tombstones, as dropping a parent retires its
children. (2) A column tombstone is placed by its `was` table name, and the
caller names the owner (`Placement::owners`) when that name no longer finds
exactly one table, as after a rename; the writer asks rather than guesses.
(3) A file that holds `rebuilds` must be the replacement root's, so the
record is always found beside the table it produced. (4) Records the caller
gave no order for follow the ordered ones in uid order, and `next_order`
carries the design's rule for new, retired and reordered columns.

<a id="dec-2600-6"></a>

**DEC-2600.6. The identity-tree validator reports every finding under a stable `ids.*` code.**
`pbps-model::ids_check` takes the tree's text and the declarations it mirrors
and returns all findings, sorted by path and code, not the first: a merge
usually leaves several at once. It adds no second reader. Per-file refusals of
`ids_tree::parse` map onto codes (`ids.conflict-markers`, `ids.malformed`,
`ids.sentinel-missing`, `ids.format`, `ids.live-column-in-dropped`, and
`ids.duplicate-uid` for a uid listed twice in one file); the checks that need
two files or a declaration are new (`ids.duplicate-uid` across files,
`ids.yaml-without-ids`, `ids.orphan`, `ids.name-mismatch`,
`ids.dropped-but-declared`, `ids.path-collision`, `ids.case-collision`,
`ids.not-canonical`, `ids.legacy-layout`, `ids.legacy-beside-tree`). The
unchanged `IdsFile::validate` runs on the assembled mapping only when every
file parsed and no uid repeats, since assembly would stop at the first fault
otherwise; its `DuplicateName` becomes `ids.duplicate-name` naming both files,
and any other refusal becomes `ids.invalid-mapping` (a code the design did not
list, so a refusal never reads as clean). A declaration whose file moved is
reported once, as the old file's `ids.orphan`, when exactly one unpaired live
file of its kind carries its name or `renamed_from` (design 3.4 step 2);
with several candidates it stays `ids.yaml-without-ids`. An orphan is reported
by `validate` as well as `plan --check` (design question 6, recommendation
taken). `ids.not-regular` needs the file system and belongs to the caller. A
code's text never changes. The sync half (`plan` writing and relocating files)
follows in a later change and is not decided here.

Pinned by one positive and one negative test per code and by a test that
splits generated models and checks them without a finding.

<a id="dec-2600-7"></a>

**DEC-2600.7. `ids_dir` names the identity tree; until the switch it lives beside `ids_file`, never with it.**
`pbps.yml` gains `ids_dir`, relative to the project root like `schema_dir`,
default `.pbps/ids` (design-2600 §3.2, §6.2; open question 2 taken as
recommended). The design says it replaces `ids_file`, but every reader and
writer still uses the file until the switch (PR 5), and a config that stopped
accepting `ids_file` would change what users see before then. So until the
switch both keys exist: `ids_file` alone is the legacy project and keeps its
meaning, `ids_dir` alone is a project that has moved, and naming both is
refused, because the pair has no meaning and nothing could say which is
authoritative. "Naming `ids_file`" means a value other than the default: a typed
config always carries the default, and one written out and read back must stay
valid. `ids_dir` is held as given
and written out only when named, so a config that does not name it serializes
as before. Like `schema_dir` it must not be the project root or above it, and
it must not be `schema_dir` or a directory holding it: spelling is judged in
the parse and the disk (symlinks, `..`, absolute paths) when the project
loads. Inside `schema_dir` is allowed; only the declarations' own directory is
not. With `databases:` the project's `ids_dir` is the base and each database's
tree is `<ids_dir>/<database>`, which is the path rule applied to YAML paths
that already begin with the database name; the project-level `ids_file`
override stays refused. The key is also the fail-closed switch: an older pbps
rejects it as an unknown field instead of reading "no identity file" and
minting fresh uids. The published schema set moves to 92 for the new key.

The loader hands the tree its paths: `Loaded::declared_paths` is the view of
the sources the successful load already holds (path relative to the schema
directory with `/` separators, a table's columns in YAML order, a partition
child naming its parent), so the tree is never mirrored from a second walk. The
multi-database loader reads a database's tree when its directory holds files
and otherwise `schema.ids.json`; both together are refused, and a tree entry
that is not a directory or a regular `.json` file is refused rather than
skipped. The legacy reader for history and the switch itself follow in PR 5.

Superseded by DEC-3406.4 (#3406): `ids_file` is no longer a key, the multi-database loader reads only a database's tree, and no write names `ids_dir` in `pbps.yml` to stop an older build.

<a id="dec-2600-8"></a>

**DEC-2600.8. `pbps ids resolve` merges by uid and never picks a side; `migrate` finishes what it started.**
`resolve` runs after the YAML conflicts are settled and refuses while any
declaration file still holds conflict markers, because the resolved YAML is what
decides a clash. For each identity path git left unmerged it reads base, ours
and theirs from the index and merges the file by uid (`pbps-model::ids_merge`,
no I/O): a record one side changed takes that side, an identical change is
taken once, a record one side deleted and the other left alone is gone, and a
file one side deleted is deleted only if the other left it alone. Two different
changes to one record are decided by the name the resolved YAML declares (a
column's local name, a table's header) and otherwise refused with the uid, both
sides and the remedy (state the intent with `renamed_from`, `pbps rename` or
`pbps drop`). Everything is decided before anything is written, so a refusal
leaves the tree as git left it. There is no `--take ours|theirs`: choosing a
side by hand is how a duplicate name gets in. The result is written as
canonical bytes with the columns back in YAML order, nothing is staged, and the
validator then runs over the tree and the declarations and its findings fail
the command. The sync that creates, relocates and drops files is `plan`'s and
arrives with the switch; until then a file `plan` would write shows up as a
finding with `pbps plan` as the remedy.

`migrate` places each object at its mirrored path, columns in YAML order, a
dropped object at `<name>.<uid>.json` under the root because no YAML names its
place, and writes nothing unless the tree reads back to the very mapping it came
from. It refuses an identity with no declaration and no tombstone, and a tree
that holds a file it would not write or would write differently. A tree whose
every file is one it would write, byte for byte, is accepted, so an interrupted
run (a subset of the tree, or the tree written and the file or config not yet
changed) is finished by running it again, writing only what is missing; with no old file and a tree standing it only completes the
config, and when that is done it says so and does nothing. The order is tree,
old file, config, so the config still tells where a custom `ids_file` was until
that file is gone. `pbps.yml` is edited as text to keep its comments and then
read back; a spelling the edit does not understand is refused, not half applied.
`fmt` rewrites parseable files to canonical bytes and rewrites none when any
file cannot be read.

Until the switch, a migrated project failed closed: `migrate` deletes
`schema.ids.json`, and a reader that took "no legacy file" for "no identities"
would have minted fresh uids for every object, so wherever the legacy file was
found absent a tree beside it was a refusal. DEC-2600.9 retires that guard
where the tree is now read.

`resolve` reads the index with `./`-relative paths and `ls-tree` with
`--full-tree`: git runs in the project directory, and a bare path in a
`:<stage>:<path>` lookup is relative to the repository root, so in a project
below the root it reads another project's file or none. (A leftover `.tmp` file
from a write cut off inside the rename is refused by name, like any entry that
is not an identity file; delete it and run migrate again.)

Superseded by DEC-3406.4 (#3406): `pbps ids migrate` is removed; what is said here of `resolve` and `fmt` stands.

<a id="dec-2600-9"></a>

**DEC-2600.9. The tree is read everywhere; the write side is the sync of §3.4, which decides every file it writes, moves, sends aside or removes before it writes any.**
Every reader of identities goes through `ids_store::read_opt`. A project with
neither a tree nor `schema.ids.json` is fresh (`None`); one with only the legacy
file is refused with "run `pbps ids migrate`", never read silently; one with
both is an unfinished migration and refused. The legacy file is read in exactly
one place: history (`baseline::ids_from` and the `pbps test` revision reader),
which takes a revision's tree if it has one and its legacy blob otherwise, and
refuses a revision with both. It stays until 1.0 (design §12 question 3). A
listing or read that fails is an error, not "no identities". `validate` runs
the validator over the tree and the declarations and reports its findings,
including `ids.orphan`; a declaration that has no file yet (`ids.yaml-without-ids`)
is what `plan` mints, and non-canonical bytes are `ids fmt --check`'s, so those
two are not `validate`'s. `doctor`'s JSON field `identity_file` is `identity_dir`
(schema set 105).

The write is `ids_store::plan`, then `TreeWrite::apply`. `plan` decides the whole
new tree and every refusal before anything is written, and proves the result
reads back to the mapping it was made from. An identity stays in the file it
already has, and a new declaration's file goes at the path its YAML mirrors;
tables, columns (a new one after its YAML predecessor, a tombstone where it
was), roles, types and extensions are added, renamed and retired in place, and a
table drop marks its file dropped where it stands. `apply` writes every file
beside its final name and renames them into place, `pbps.yml` last. The first
write into a project that never named `ids_dir` names it, so an older pbps stops
at the config (design §6.2). `init` and `pull` write through the same path, and
`init` claims the root by creating `.pbps/ids`, which replaces the old
`schema.ids.json` claim.

A write places each identity in the file it already has, and moves it when its
declaration moved. A declaration whose YAML moved or was renamed has its file
written at the path the declaration now mirrors and the old one removed (§3.4
step 2); the pairing is by uid, which `resolve` has already matched by name or
`renamed_from`, so `ids.ambiguous-move` cannot arise here. A dropped object keeps
its file (step 4), and a dropped file whose path a live declaration now wants is
sent aside to `<name>.<uid>.json` (step 5), as is the dropped file of an object the
tree never held. A table that becomes, stops being, or changes parent as a
partition has its record moved between files, its own file removed or created
(step 6). All of it is decided before `apply` writes: new files are renamed into
place first and the removals follow, so a crash leaves both copies and never
neither; the next read names the duplicate uid and the remedy is to delete the
old file. A move empties no directory that holds something else.
An identity the new mapping no longer has (a withdrawn rebuild takes its
replacement's away) has its file removed: the mapping is the resolver's to decide,
and the proof that the tree reads back to it is what keeps the store honest. Still
refused, with nothing written: a live declaration with an identity and no file to
put it in.

`plan --check` and `deploy`'s `identity.stale` ask whether the tree is what the
mapping and the declarations say it should be (design §3.5): a changed mapping,
but also a declaration that moved, or bytes that are not canonical, when the
mapping is unchanged. A plan that cannot be made is stale too, and `plan`
reports why. `validate` keeps the tree validator's findings (including
`ids.orphan`); `plan --check` does not repeat them.

Superseded by DEC-3406.4 (#3406): no command reads `schema.ids.json` or refuses over it, history included, and the first write no longer names `ids_dir` in `pbps.yml`.

<a id="dec-2600-10"></a>

**DEC-2600.10. Where names fold, a file is written under the spelling the disk has, and a change of spelling is one last step: a rename through a free name. Git is the user's to tell, and pbps says how.**
A declaration renamed only in case (`customer.yml` to `Customer.yml`) asks its
identity file to follow. On a filesystem that ignores case the two names are one
file, and the ordinary write (new file into place, old one removed) cannot make
the change. Measured on a Linux casefold tmpfs: a rename onto another spelling
of the same name reports success and changes nothing, for a file and for a
directory; a replacing rename keeps the name that was there; `mkdir -p` of
another spelling is a no-op. Only a rename through a third name changes the
spelling. NTFS and APFS were not measured here; a rename through a free name
works wherever a rename does, so it is the one way taken on every filesystem.

- **The plan.** `PathKey` says which paths are one file. A file whose text
  changes is written under the spelling the disk has for it and for the
  directories it is in, so the plan is the same write on every filesystem and
  the spelling is left to one step. `respell` lists the wanted paths, parents
  first. A spelling on disk that any declaration asks for stays (two
  declarations can spell one directory two ways where case is significant);
  otherwise the smallest asked spelling is taken, so the answer does not depend
  on which declaration is read first.
- **The write.** Spellings change last, after `pbps.yml`: nothing waits on a
  spelling, so a failure there leaves a write that is whole and the next plan is
  that step alone. The name in the middle ends in `.json`, which the reader
  takes for a file and for a directory alike, so a crash between the two renames
  leaves a tree that reads back to the same mapping. The second rename never
  lands on an entry that is already there; the entry is put back and the write
  says which rename it could not make.
- **Git.** Measured with git 2.53 and `core.ignorecase` as `git init` sets it
  where names fold: `git status` and `git add -A` see no change after a
  case-only rename, and `git mv` refuses a directory. `git rm -r -q --cached
  <dir>` followed by `git add <dir>` records every rename. A respelling prints
  that remedy. `plan --check` on a checkout where case is significant names a
  pair that differs only in case and prints the same remedy, because `pbps plan`
  where the rename was made finds nothing left to do.
- **Windows names.** A path's key reads `\` as `/` on Windows, and an aside
  name that Windows keeps for a device (`aux.<uid>.json`) gets a leading `_`.

Two other designs were weighed. Comparing paths without regard to case on every
platform needs no rename, but it gives up "an identity file's path is its
declaration's path", and it would refuse two declarations that differ only in
case where the filesystem holds both. Refusing a change of case and asking for
the rename to be undone is enough for a rename made by hand, since a file's name
carries no meaning (SPEC §4.2); but `pull` names each file after its object, so
a table renamed only in case in the database changes the file's name with
nobody to undo it, and a refusal there has no remedy on that machine. The
maintainer chose the respelling.

Not covered: two names that differ only in Unicode normalisation, which the key
does not model, and macOS, which CI does not run.

Amended by DEC-3448.1 (#3448): two names that differ only in Unicode normalisation are refused as `ids.normalization-collision`, and macOS is a limit stated in SPEC §5.6.

<a id="dec-2817-1"></a>

**DEC-2817.1. Names the identity write makes for itself are a fixed stem, a counter and a digest of the entry's name, a long dropped object's aside is hashed, only "not found" means absent, and a write that fails before its first placed file undoes everything.**
Four rules, one per cause (#2806, #2816, #2817).

- **Transient names are not derived from the destination.** A staging file, a
  set-aside and the middle name of a respelling are
  `.pbps-tmp<n>-<digest>`, `.pbps-aside<n>-<digest>` and
  `.pbps-respell<n>-<digest>.json`, in the destination's directory. A name built
  by adding to a declaration's mirror (`.<name>.respell.json`) passes 255 bytes
  for a declaration of 246 bytes or more, and the write stops with "File name
  too long". These names only have to be unused, in that directory, and, for
  the respelling, still read as an identity file; a stem and a counter has a
  constant length and does all three. The counter always shows. The digest is
  the first 16 hex characters of the SHA-256 of the kind and the raw file name
  of the entry the name is made for (the destination, the entry set aside, the
  source of a respelling). Without it every destination in a directory would
  get `.pbps-tmp0`, and two writes of different files at the same time would
  both see it absent, write it, and one would rename the other's bytes into its
  own file; on `master` the name carried the destination's own, so only two
  writes of the same file could share one. The digest keeps that, at a constant
  length, and `<n>` still tells apart names taken on disk or in the write. Two
  writes of the same file are still not told apart; that was so before and is
  not closed here (DEC-2820.1 gives each write its own names). The reader's
  rule is unchanged (`*.json` is an identity file), so the first two are still
  refused or skipped as before and the third is still read.
- **A dropped object's aside is bounded like `pull`'s names.** When
  `<object name>.<uid>.json` would pass 240 bytes (the budget of
  `declaration_file`), the name is `~pbps-<hash>.<uid>.json`, with the hash of
  the object's last name and a tag, from the helper `declaration_file` uses.
  `~` is outside the characters an aside keeps (it becomes `_`), so no readable
  name can take a hashed one. Files are paired with their object by the uid
  inside, never by name (SPEC §4.2), so the readable name is a courtesy, not a
  key. Ordinary names keep today's aside names, so no existing tree is renamed.
- **Only "not found" means absent.** `ids_store::entry` is the one look at an
  entry: `NotFound` is `None`, any other error is returned naming the path.
  `unused_sibling` and the sites of the write that ask whether an entry is a
  file or a directory use it. Reading an entry that could not be looked at as
  "nothing there" sends the write on to a create or rename over something
  nobody saw. A symlink is followed only where it was (the directories the
  write has to create).
- **A write has one owner for what it staged.** `Staged` undoes the temp files,
  the directories the write created, the asides and, for `init`, the claim when
  it is dropped unless the write was committed, so an early return cannot skip
  the undo. The rule it enforces: until the first file is placed everything is
  undone, including the asides and the created directories; after it, the
  placed files stay (both copies of what moved, as after a crash) and only what
  is still pending is undone. The first part is a change: a failure of the
  first rename used to leave the asides and the created directories made
  before it, and now puts the tree back as it was.

A `.yml` declaration whose own name is at the limit has no mirror of the same
stem (`<stem>.json` is one byte longer than `<stem>.yml`); DEC-2817.2 decides it.

<a id="dec-2817-2"></a>

**DEC-2817.2. A declaration whose identity file name would not fit is refused, with the file and the limit named; the mirror is never hashed.**
`<stem>.yml` mirrors to `<stem>.json`, one unit longer, so a `.yml` declaration
whose own name is at the limit (a 251-byte ASCII stem, a 255-byte name) has a
256-byte mirror. `.yaml` is as long as `.json` and is never affected. Only the
last path component counts; a long directory path is not a long file name.

- **Refused, not renamed.** `ids_check::mirrored` is the one derivation and
  returns three outcomes apart: not a declaration, a mirror that fits, a mirror
  that does not (`NameTooLong`). `validate` reports the last as
  `ids.name-too-long` on the declaration, and `Dirs::mirrored` returns the same
  words as an error, so `plan` and every other command that places an identity file
  stop before they write anything. Both say how long the identity file's name would be, the
  limit and how much shorter the declaration's file name has to be.
- **Why not a hashed mirror name.** The rule "the identity file mirrors the
  declaration" stays literal: a reader, a reviewer and a merge find a file by
  its declaration's name. The user gets a named remedy instead of the operating
  system's "File name too long". And a refusal can be relaxed later without
  breaking a project, while a project that has been given a hashed name cannot
  have it taken back.
- **Counted as the file system counts.** The limit is 255 (`NAME_LIMIT`, the
  common file systems), in bytes, except on Windows, where it is UTF-16 code
  units: NTFS stores names that way, so counting bytes there would refuse a
  non-ASCII name it accepts, which is a valid project. The file system is not
  probed.
- **`validate` runs the tree check with no tree yet.** The checks that need only
  the declarations (this one, a path two declarations share) used to wait for
  `plan` to write the first identity file, so `validate` called a project valid
  that `plan` then refused.
- **Not covered.** A file system with a lower limit (eCryptfs, 143 bytes) still
  answers with its own error; this rule does not know of it.

Pinned by the 251, 250 and `.yaml` cases in `pbps-model`, the unit-counting test
under each platform, and the CLI test that plans a 250-byte stem and refuses a
251-byte one.

Amended by DEC-3448.1 (#3448): a file system with a lower name limit is a limit stated in SPEC §5.6; the budget is not lowered for it.

<a id="dec-2804-1"></a>

**DEC-2804.1. The identity tree is not written through a symbolic link that lies in the project; `init`, the plan of every tree write and `ids migrate`, `ids fmt` and `ids resolve` refuse it, and a link outside the project is followed.**
`create_dir_all` follows links. With `.pbps` linked to a directory elsewhere,
`init` put `ids/x.json` into that directory: git records the link and nothing
else, so the identities were not versioned with the project. Measured on
Linux with the unedited tree (`commit` of a staged project, `.pbps` linked to an
empty directory outside it).

- **One function.** `ids_store::refuse_linked_ids_dir(root, ids_dir)` looks at
  each component of `ids_dir`, from its first, without following links. `init`
  calls it in `refuse_existing`, which runs before staging and again before the
  claim. `ids_store::plan` calls it first, before the case probe, which can
  create a file in the directory it finds; `pull`, `plan`, the intent commands,
  `rebuild-table`, `withdraw-rebuild` and `convert` reach `plan`. `ids migrate`,
  `ids fmt` and `ids resolve` write the tree without `plan`, so each calls it
  before its first change on disk, `migrate` before its interrupted-run path
  too. `ids fmt --check` writes nothing and is not refused.
- **One rule, by real location.** A component that is a link is refused when
  the real location of the directory it sits in (`canonicalize` of its parent)
  is the project root's real location or below it, compared component by
  component. A link whose parent is outside the project is followed and the walk
  goes on. The rule never reads how the path is spelled, so a relative root, a
  root reached through a link, an absolute `ids_dir` and `a/../.pbps/ids` all
  give the same answer. `..` and `.` are never links; the parent of the next
  component is resolved by `canonicalize`. A `.pbps` that links back to the root
  is refused: its parent is the root.
- **Four results.** A link in the project is a refusal that names it, as the
  user spelled the path. A directory is passed. A component that is not there
  is a directory the write will create. One that cannot be inspected, or whose
  parent or the root cannot be resolved when a link needs them, is an error that
  names it, never "no link". A component that is a file ends the walk; the write
  that follows refuses it.
- **A missing part is counted, not trusted.** The walk does not stop at the
  first component that is not there: `ids_dir: a/../.pbps/ids` with no `a`
  makes `create_dir_all` create `a`, and `a/..` is then the directory the walk
  had reached, with `.pbps` a link in it. So a missing component starts a count
  of directories the write will create; while it is above zero nothing is
  inspected, a normal component adds one, `..` removes one and `.` changes
  nothing. At zero the walk inspects again from the directory it had reached
  before the missing part, by the rule above. More `..` than the count is
  inspected as an ordinary `..`. A walk that ends with the count above zero found
  no link: nothing below exists. A dangling link is a link, so it is judged by
  the rule and is not a missing part. Reasoned and measured by unit tests; no
  case for a particular spelling.
- **Why a link outside the project is followed.** A checkout may live behind a
  link, and `ids_dir: ../shared/ids` may reach a shared directory through one;
  `master` accepts both. Only a link in the project can take the files out of
  what the project's git records. The rule that tests the spelling of the path
  (lexical prefix, then identity for an absolute path) refused the second
  layout; a rule on the real location needs no case for `..`.
- **Why `plan` and not `apply`.** `pull` must make every refusal of the tree
  before it publishes a declaration (DEC-2600.9). The cost is that a project that
  already keeps `.pbps` as a link is refused by `pull` even when the write would
  change nothing, and so is `ids resolve` with nothing unmerged. Such a tree is
  not versioned with the project, which is the case this entry refuses.
- **Not covered.** A link placed between the check and the write is not caught.
  On Windows the check uses `FileType::is_symlink`. Read in the `std` source
  (1.85 and 1.99): it is true for a reparse point whose tag has the name-surrogate
  bit (`0x20000000`). Symbolic links (`0xA000000C`) and junctions (`0xA0000003`)
  both have it, so both are refused. No link is created on Windows: the tests
  that make one are Unix-only.
- **A drive prefix and the root are not inspected.** They are where a path
  starts, not entries of a directory, so neither can be a link. Windows cannot
  look at a verbatim prefix alone (`\\?\C:`), and `canonicalize` spells every
  path with one. The Windows job runs `init` and `pull` through this.

Amended by DEC-3448.1 (#3448): a link placed between the check and the write is a limit stated in SPEC §5.6.

<a id="dec-2820-1"></a>

**DEC-2820.1. A transient name carries a random token, and a temp file is created exclusively, so two writers of one file never share a name.**
One rule, from #2820. It adds to DEC-2817.1; nothing there is withdrawn.

- **The rule.** `unused_sibling` builds `.pbps-<kind><n>-<digest>-<token><tail>`
  for the staging file, the aside and the respelling step. `<token>` is 16
  lowercase hex digits of a fresh random 64-bit value, drawn once per call. The
  counter, the digest and the set of reserved names are as before. A name is
  still skipped when it is on disk or reserved.
- **Why the test was not enough.** "The name does not exist" reserves nothing.
  Two processes that write one file both tested `.pbps-tmp0-<digest>`, both found
  it free, both opened it with a truncating write and both renamed it. One could
  install the other's bytes, the file could be torn, and a failing writer's undo
  removed the other's live temp.
- **Why a token and not an exclusive create for all three kinds.** An exclusive
  create can claim a staging file only. An aside and a respelling step are
  rename targets whose source can be a directory, and a placeholder file or
  directory cannot be renamed over by one on every platform. A name that is
  unique by construction needs no claim, so one change covers all three kinds and
  every caller, and no call site changed.
- **The exclusive create is a backstop.** The two writers of bytes
  (`write_staged`, `write_atomic`) open the temp with `create_new`. A name that is
  taken is a refusal that names the path; it never truncates. The undo of a
  failed write does not remove a file that was not created by that write.
- **Why random.** A pid or a clock can agree between two processes (pid
  namespaces over one checkout, a coarse clock). Eight random bytes
  (the `rand` crate's default generator) do not, for this purpose.
- **Why no lock and no sweep.** A lock file would be a new untracked file in the
  checkout and a new platform surface, and would need a guard around every
  command that writes. A sweep cannot tell a dead writer's leftover from a live
  one's temp, and an aside can hold the only copy of a file. A leftover is still
  refused and named by the reader, and a person decides. A leftover from another
  token no longer blocks a new write, because the names differ.
- **Length and reader rules.** The name is still of constant length (at most 72
  bytes: 6 + 7 + 20 + 1 + 16 + 1 + 16 + 5) and far below 255. `tmp` and `aside`
  names still do not end in `.json`; the respelling name still does.
- **Not claimed.** Two whole syncs at once are still not made safe: the later
  rename wins. Only "one write installs another's bytes" is closed. The names of
  the case probe (`.PbpsCaseProbe<pid>`) are not changed here.
- **Test seam.** Under `cfg(test)` the token is `0000000000000000` unless a test
  sets another, and a hook runs inside `unused_sibling` after a name is judged
  free and before the caller claims it. Production builds carry neither.

Amended by DEC-3448.1 (#3448): two whole syncs at once and the case probe's name are limits stated in SPEC §5.6.

<a id="dec-1818-1"></a>

**DEC-1818.1. A recorded name held under another identity is refused as a
replacement, with the identity remedy.**
Fresh local identities against a recorded target (identity files deleted and
pulled again, or a second project adopting the same database) were already
refused: DEC-2414.1 by identity resolution, DEC-2397.1 by checkout ancestry
(#1818, measured on PostgreSQL 18.6 and SQL Server 17.0.4075.5). The words were
wrong. The refusal said the object had disappeared from the declarations that
held it, and asked for `pbps drop-table`. That command could not record the
retirement: it matched nothing, or, once the declaration was removed too, it
retired the newly minted uid and left the same refusal in place for good.

This amends DEC-2414.1's "using the existing reason blockers and remedies" for
one case. A removal whose recorded uid has no tombstone, while the declarations
still hold the name and the resolved identities hold it under another uid, is
`identity.replaced`. It covers every kind with a uid of its own that the removal
inventory lists: table, column, role, type, extension and text search object.
The remedy prints one step, the one that is safe whatever the project holds:
restore the recorded identity files from git or from the repository that holds
them (`pbps state show` names the commit and the identities), and plan again. It
says that adopting the database's identities instead is not a single safe step,
points here and to SPEC 7.1, and prints no command that writes.

No intent answers the refusal, so it joins no intent batch and the prompt offers
no choice.

There is no printed adoption procedure, because each form the draft review of
#3242 tried was unsafe:

- Offering `baseline` alone when the identity files seemed complete: each round
  found another input where that judgement was wrong. With the files absent,
  `baseline` recorded "0 table(s)" (PostgreSQL 18.6).
- A fixed `pull --force`, commit, `baseline`: with a table rename written but
  not deployed, `pull` exits 2 and keeps the identity files, and a `baseline`
  over them records "0 table(s)" (PostgreSQL 18.6).
- The same, committing only after exit 0: `pull --force` rewrites the whole
  declaration set, not only the identity files. One run that exited 0 overwrote
  an uncommitted declaration edit, dropped a `data:` block (rows are read only
  for tables named with `--data`), removed the declaration of a role with no
  grant (#3249), and replaced `partitions: external` with the children it found
  (PostgreSQL 18.6). Review also found that `baseline` records a pending
  rebuild's source uids, which the committed files do not hold.

Each caveat added to the text left the next one. A safe adoption rewrites the
identity files and nothing else. That operation does not exist; design issue
#3261 is its follow-up. The cost until then: a project that cannot restore its
identity files is given no adoption procedure.

The classification relabels an existing refusal and refuses nothing new. A
recorded retirement followed by a new identity, and a rename away followed by a
new object under the old name, plan as before. The checkout-ancestry refusal
appends the same remedy when its list holds such a name, because a second
project's history has nothing to merge; one classification serves both, so they
cannot disagree.

Not chosen: copying uids out of the ledger, or pairing old and new by name. Both
are an identity decision nobody made (SPEC 6).

Out of scope here: the remedy for a recorded uid whose name the project neither
declares nor holds (#3240), and `snapshot` recording replaced uids (#3241).

<a id="dec-3325-1"></a>

**DEC-3325.1. The declared names a rename reaches are listed by one exhaustive
walk (#3325).** After a user renames a declaration's own key, the old name is
still spelled in keys, foreign keys, index columns, grants, `depends_on:` and
reference rows. The places are `pbps-model`'s `name_slots`. It destructures each
struct without `..` and matches each enum without `_`, so a new field or variant
does not build until someone says whether it names something. A list kept by
hand would go stale without a word.

There is one way in for declarations, `project_slots`, over a whole `Schema` and
its `depends_on:` lists, and it destructures `Schema` too. A walk per object
left the maps that hold the objects to each caller, and a caller that put a
renamed trigger back by its new identity overwrote the one already there, with
its definition. No caller puts anything back. The trait a follower implements is
private to `pbps-model`, so outside the crate this walk takes `Dangling` and
nothing else: that a declared value is kept, and that a trigger and its
references go together, must not depend on a follower a caller wrote.

A name is a value the model types as one. SQL text is not walked: pbps does not
parse SQL, and a text rewrite that is nearly right changes behaviour silently.
Constraint and index names are not what a table, column or role rename changes.
Types and text search objects have their own rename and are not walked.

`Renames::apply`, which carries what the engine itself carries through a plan's
renames, runs on the same walk with a smaller set (`Set::Carried`), so there is
one list of places and not two. That set is unchanged: anything more would hide
from the diff a change the engine will not make.

A trigger's `on:` is part of its identity, and whether it may change alone
depends on whether the engine's trigger text names the table too. The caller
answers that (`triggers`). A trigger that stays, for that reason or because its
new identity is taken, keeps every reference to it as written. A declared
trigger is decided once, as a module: a `depends_on:` naming it goes where it
went and asks nothing, so no caller can send the two to different places. Only a
trigger the project does not declare is asked about on its own.

<a id="dec-3325-2"></a>

**DEC-3325.2. The walk over declared names has three duties, and validity is not
one (#3325, #3354).** A rename says where one object went. What nothing else can
do for the walk is its own:

1. No declared value is lost. In a container that holds one entry per key, in
   the model or in the file, two entries never overwrite each other.
2. Only a name the declarations no longer hold is rewritten.
3. Every slot is walked, and every rewrite, kept name and left entry is listed.

Whether the result is valid is `validate`'s to say, and whether the rename
intents agree with each other is identity resolution's. The walk predicts
neither: each prediction would copy a rule owned elsewhere, and there is no end
to them. So it may write what `validate` then refuses (one `depends_on:` owner
spelled two ways), and of two intents that give one name different new names it
takes the later in `Intent`'s order, whatever order they came in. It is for the
command that calls the walk to run `validate` afterwards and list what is left.
`validate` does not check every slot (a foreign key's referenced table, a
history table, a policy's role), so a slot the walk missed there would be
silent: hence the third duty.

For the first: an entry whose new key is already taken (a reference row that has
the new column beside the old one, a role granted on both the old table name and
the new, two triggers of one name on the two tables, two `depends_on:` owners)
is left as written, and listed: joining them would drop a value or a definition,
give one object the other's permissions, or write one key of a file twice, which
does not read back. One rule answers it for every such container. A place is
recorded as rewritten only once its entry is accepted, so the report does not
depend on the order of the entries. A plan's carry joins column keys, as it did
before this walk: there the plan drops one of the two columns. A set (a policy's
roles, a `depends_on:` target list) is not a map: two members that become equal
said the same thing, and one is kept.

For the second: a use of an old name can be rewritten only when that name no
longer means anything: no declared table, module or sequence for a table; no
column or computed column for a column; no role for a role. Where something
holds the old name again (a swap, a new column that takes it), a use may mean
that new object, so it is left as written and listed. What "holds" a table's
name depends on what the place can name (`Slot::names`): a foreign key's
referenced table, a partition's parent, a history table, a `table::` or column
dependency and a serial column's sequence can only be a table; a trigger's `on:`
can be a view as well; an object grant can be any declared table, view, routine
or sequence. The last is approximate: whether an engine's grant can name a
routine or a sequence by that name alone is the dialect's to say, and
`pbps-model` cannot ask it, so it keeps. A name that dangles with no rename
given for it is never touched: absence alone says nothing about what it became,
and a row policy may name a role pbps does not declare. A column renamed along
with its table is looked up under the table's new name, and a partition's
columns under its root's, following each parent to where the renames say it
went.

For the third, two names are not recorded by the walk: a trigger held back by
`triggers`, with the references to it; and a `depends_on:` reference to a
declared trigger that stays, whose own `on:` is recorded. The command that calls
the walk lists both, from the triggers and the lists it holds (DEC-3325.5).

<a id="dec-3406-4"></a>

**DEC-3406.4. The identity tree is the only identity record, history included
(#3406).** Before the first release the single identity file and everything
that read, refused or migrated it go: the `ids_file` key, `pbps ids migrate`,
the `ids.legacy-layout` and `ids.legacy-beside-tree` findings, the
multi-database loader's fallback and the history reader DEC-2600.9 kept until
1.0. What holds for identities now:

- Identities are read from the tree under `ids_dir` and from nowhere else. A
  `schema.ids.json` left on disk is an unrelated file: no command reads it,
  refuses over it or changes it. A `pbps.yml` that names `ids_file` is refused
  as an unknown key, by name.
- A project whose identities are only in that file reads as one with no tree
  yet. Without a ledger, `plan` mints a tree; against a database whose ledger
  records the objects, `plan` refuses with `identity.replaced`, so the loss
  is never a silent re-mint.
- A git revision that declares objects which take an identity and holds no
  identity at all is, for identities, an empty baseline, and `plan` says so
  with the warning `baseline.no-identities`, exit code unchanged. It is said
  and not refused because YAML committed before the first `plan` is exactly
  such a revision, and that flow must keep working. A revision where some
  objects have identities and others do not is a declaration committed before
  its `plan` and gets no warning. `validate --since` reads history through
  `ids_at` and `schema_at`, not the plan baseline, and is unchanged: it counts
  every object of such a revision as changed. `pbps test` revisions keep their
  `IdsOutOfDate` refusal.
- The first write of the tree leaves `pbps.yml` as it is. Naming `ids_dir`
  there only stopped older builds from reading a migrated project as empty
  (DEC-2600.7); `init` still writes the line so the file says where the tree
  is.
- A drop or move whose reason is blank is refused by `IdsFile::validate`
  (`BlankReason`) instead of read back: every command records a `Reason`,
  which is never blank, so a blank one was written by hand or by an older
  build.

Pinned by the unknown-key tests in `pbps-config`, the leftover-file tests in
`ids_commands.rs` and `flow_sqlite.rs`, the `baseline.no-identities` tests,
`a_blank_drop_or_move_reason_is_refused_by_name`, and the unknown-subcommand
test for `pbps ids migrate`.

<a id="dec-3325-3"></a>

**DEC-3325.3. A rename writes only canonical files, declarations before
identity (#3325).** A rewrite renders the whole file, so a comment or a layout
that `pbps fmt` would change would be lost. A file that has to change and is not
canonical refuses the whole command (`rename.not-canonical`), identity files
included, and prints the `pbps fmt` line for exactly those files; above 20 it is
plain `pbps fmt` (the line follows DEC-3342.1's quoting). A file the rename does
not change is not asked to be canonical.

**A file the walk leaves alone is never written.** Nobody writes it but the user,
so its `depends_on` entries stay as written. A moved name can still change what an
entry means: a trigger moved onto the table `column::app.new` is also called
`column::app.new.c`, which makes the typed spelling `column::app.new.c` in a
view ambiguous. The project the rename would leave is loaded before anything is
written, so that shape is refused as the load error of that project, naming the
file and the entry, exit 1, every file as it was. The message is the loader's own,
the one `pbps validate` and the baseline reader print for the same entry: it says
the dependency is ambiguous and offers no remedy. A sentence naming one was built
three times and aimed wrong each time (round 9 for every refusal, round 10 for an
object in another database, round 11 for a view that shares the name), always for a
name that itself holds `::`, so it was taken out with the typed refusal it needed.
What the user does is written here and in SPEC 6.1: write the entry in the
`object::` form, for the example
`object::{"root":{"column":"app.new.c"},"part":"whole"}` (the syntax is in SPEC 4.2,
"`object::<canonical JSON>` is the lossless escape"; `pbps fmt` writes it itself
where a typed spelling would be ambiguous), and run the command again.

The project the rename would leave is not built while a refusal is pending
(`rename.not-canonical`, an unreadable result): it would mix files rewritten with
files that are not, and the load error of that mixture, an ambiguity the formatted
file would not have, would hide the refusal the user can act on first.

The remedy has a limit that cannot be removed from here: `pbps fmt` writes the
shortest spelling that parses, so before the rename it writes the typed one back
over the `object::` form. No spelling survives `fmt` both before and after the
rename. Write the entry, then run the rename with no `fmt` in between. A file the
walk does change is rewritten by the renderer, which spells each entry for the
names after; the same shape in such a file is respelled there, and is not refused.

Round 8 made this rename succeed: it rewrote the unchanged file too, and listed
it. Round 9 found that a run that stopped after the trigger's file left a state
the retry's first load refuses, that a view that was not canonical turned the
refusal into a dependency error, and that refusing from a comparison of two
renders would refuse for ever once the user had written the remedy. The
maintainer decided to take the automatic form out (2026-12-07): the shape is a
schema or table name holding `::`, which almost nobody has, and every failure came
from writing a file nobody asked to change. The reviewer's round 8 request, that
this rename succeed with no edit by the user, is therefore not met. What is kept
is the property that matters: nothing is written, and the load error names the
file and the entry. A run that stops between two files is finished by the same command, since
every file written is one the walk changed. The exception is the same shape in a
file the walk did change (it holds such an entry itself): a stop after the
trigger's file and before that file leaves a project the retry cannot load, though
neither file is cut short; the entry is written in the `object::` form and the
command is run again (SPEC 6.1).

Each rendered file is read back and must
load as the intended model before anything is written (`rename.unreadable-result`).

A declaration is written in place, through the function `pbps fmt` writes its
files with (`write_declaration`), so the file keeps its owner, group, mode, ACLs,
hard links and the link that points at it: they are kept by construction, and no
rule of this command has to restore them. The identity files stay staged beside
their targets.

**The boundary of the recheck.** One pass runs before the first write over every
declaration file the command read, not only those it rewrites (the `table:` edit
a rename was decided from may need no rewrite), and asks of each that the path
still holds the bytes read (`still_holds`). If one does not, or cannot be read
again, nothing is written and the same command is run again. Not checked, once:
a declaration file that appeared after the read; `pbps.yml`, read once at the
start (it gives the dialect and the lists the command prints); and the identity
files, read once at the start, which the identity writer then writes as a
difference against the tree on disk at that moment. What remains is any save
made after the pass, before or during the writes: no write compares first, so it
is lost. The pass narrows the window and does not close it, and a finding of
that kind is answered by this paragraph.

**What in place gives up.** The atomic replace. A write that is killed, or
runs out of room, in the middle of a file leaves that file cut short; it holds
the user's own edit of the key, which is the one thing a rerun cannot rebuild.
On a write error `rename.write-failed` says one of three things: the file is as
it was (it could not be opened, the commonest case, and nothing is written back),
or its original was written back once, or that could not be done and the file is
restored from git and the key edited again. A cut-short file may still load, as a smaller declaration:
`fmt` has the same exposure. A reader (an editor, a watcher) can see the file
half written for the length of the write.

The identity tree is planned before the first declaration is written, from the
declarations as they will stand, and that plan is applied last: a refusal the plan
can make (two declarations that map to one identity file, a linked ids
directory) writes nothing at all. The identity files are written last. A run that
stops between two declaration files leaves the rename unrecorded and some names
already carried; carrying is a no-op on those, so the same command finishes it. A
stop inside the identity tree's placement leaves some renames of a batch recorded,
and the same batch is then refused for them (a current decision is never
absorbed, #973): the retry names only the renames not yet recorded. A kill inside
one declaration's in-place write leaves a cut-short file that may still parse, as
a smaller declaration: compare it with git and restore it, with the edit of the
key, before running the command again. The opposite order would record a rename whose
references still dangle, with nothing left that would carry them.

<a id="dec-3325-4"></a>

**DEC-3325.4. What the walk leaves is written and listed; only the safety of the
write refuses it (#3325, #3354).** The command calls the walk once over every
file's names, so two triggers in two files that would meet are seen. Whatever the
walk leaves as written (a name the declarations have again, an entry that would
have met another) is listed under the file it is in, and the rest is carried and
recorded, with exit 0. The writer's refusals are the safety of the write: a file
that is not canonical, and a result that would not read back.

Refusing on a left entry was the other reading. Every left entry measured is
reported by `validate`, so writing hides nothing, and a name held again, the one
case `validate` accepts either way, is written under both. One behaviour for
everything pbps does not rewrite is easier to know than two, and a new reason for
the walk to leave something then needs no new branch here. What the user gives up
is a rerun that carries the rest: what stays is the entry a person has to decide.

After the write the command asks `validate` about the project as it now stands, by
the same function, and prints its errors under "`validate` still reports". Warnings
and notes stay with `validate`; errors that were there before are listed too. It
prints nothing when there is none: `validate` does not check every slot, so
"valid" would claim more than was asked. The exit code stays 0: the rename is
recorded, and a non-zero code would read as nothing having happened.

Of `pbps.yml`, the entries that name a table, a column or a role are listed and
not rewritten: a consumer's `uses` and `writes`, a suppression's `on`, and
`trusted_roles`. A partition's columns are its root's, so an entry that spells a
root's column through a leaf (`app.leaf.old`) is listed too; the root is found
the way the rest of the model finds it (`partitions::ancestor_chain`). A resolver's `standard.public.grants[].to` is not: it names a
role of the scratch server, which a rename of a declared role says nothing about.

<a id="dec-3325-5"></a>

**DEC-3325.5. A trigger left behind takes its `depends_on:` lines into the list
(#3325, #3354).** On PostgreSQL and SQLite a trigger's text names its table, so
`Dialect::trigger_table_is_in_text` answers `true` (the default) and the walk does
not move it; SQL Server composes the `ON` clause from `on:` and answers `false`.
A trigger that stays on a table that moved, because of that or because its new
identity is taken, is the user's to change. A `depends_on:` that names it keeps
reading correctly until then and then stops, so `validate` shows it only in a
second round. The command lists the trigger (`rename.trigger-table` for the first
reason, the left-entry line for the second) and each file whose `depends_on:`
names it (`rename.trigger-reference`). A trigger declared on a table or view
whose old name the declarations hold again is the same case: on a text engine
the walk is not asked about it, so the command lists it (`rename.name-kept`)
and the `depends_on:` lines that name it, as the walk does where it is asked.
This closes the two names DEC-3325.2 says the walk does not record. It is the command's, not the walk's: the walk would be
recording names nothing is yet wrong with.

<a id="dec-3005-1"></a>

**DEC-3005.1. Types, roles, tables and text search objects resolve a rename in
one pass, and only some of them infer (#3005).** `resolve_renames` is the rule
the four kinds share: the claims and their conflicts (DEC-246), the report of an
occupied target, and the matching. A kind states only what differs through
`RenameKind`: where the identity file holds its names, the shape of its rename
and drop intents, how a name is written, and what else a rename or a drop
carries (a table's columns, moves and exclusions). `intent_is_absorbed` and
`RenameSource::of` ask the same trait where a name is held and where it is
declared, so what counts as absorbed is written once per rule and not once per
kind. A kind that also infers (a vanished name with no intent is ambiguous or
needs a reason, a new name is minted) implements `InferredKind`, and text search
objects do not: DEC-2728.2 refuses that inference, and a second trait makes it a
type error to ask for it, not a flag to leave unset. A search pair across kinds
or schemas is no rename (DEC-2728.5), so its `rename` returns nothing and the
intent claims no name. Columns and moves stay apart: they are scoped by a table
and read the table renames just made. A new kind of object that carries an
identity across a rename implements the trait; it does not get a fifth copy of
the pass.

<a id="dec-3448-1"></a>

**DEC-3448.1. A file-system case the identity writer does not handle is answered by a refusal with a stable `ids.*` code or by a limit stated in SPEC §5.6, never by a new rule in the writer; two paths are one name under the portable key (#3448).**
Identity files stay named after their declarations' paths: a uid-named file
would make a pull request harder to read (`t_a9k2mq.json` for
`sales/orders.json`) and would still have to be matched to its declaration, by
the name inside it. In the week after the tree landed (#2724), seven issues
each added one more rule to the writer (DEC-2600.10, DEC-2817.1, DEC-2817.2,
DEC-2804.1, DEC-2820.1), and each still listed cases it did not cover. The
class grows with every platform and every kind that gets a file.

- **The rule.** A new case becomes one of two things. A refusal before any
  write, under a stable `ids.*` code that `validate` reports, where the case
  can be judged from the declarations and the tree alone. Otherwise a limit in
  SPEC §5.6 that says what the user sees. `PathKey::of`, which moves, the
  read-back proof and removals use, is not extended for it; the planner may
  refuse before any write.
- **The portable key.** `ids_check::portable_key` is NFD, then lowercase, then
  NFD: canonical caseless matching with lowercase in place of full case
  folding. Two paths with one key cannot both exist on some file system pbps
  supports. `ids_check`'s collision check groups by it, and so does
  `declaration_file::refuse_folded_paths`, so a name pbps generates is never one
  `validate` then refuses.
- **`ids.normalization-collision`.** Two case classes (spellings equal under
  lowercase) with one portable key, or two spellings in one class that are
  canonically equivalent. `ids_check::case_only` is the one predicate for a
  case-only pair, shared by `validate` and the planner: equal under lowercase
  and not canonically equivalent. The NFD condition exists for `İ` (U+0130)
  beside `I` with a combining dot above: one name where names are normalised,
  yet both lowercase to `i` with the dot, so lowercase alone called them
  case-only, and the planner wrote both where case is significant. Inside a
  class the validator groups spellings by NFD form: `ids.case-collision` for a
  class with more than one form, the new code for a form with more than one
  spelling; the join of classes by portable key is unchanged. A pair is never
  told as both, and three spellings can give one of each. A declared identity
  path that is the directory of another only once case or normalisation is
  ignored gets the code of what joins the two. `validate` reports it on every
  platform. Unlike `ids.case-collision`, the planner also refuses it before
  writing anything, on every disk. `first_conflict` groups destinations by the
  portable key, the validator's classes, and refuses every pair in a group
  except the one `PathKey::apart` keeps apart: a `case_only` pair where this
  disk keeps case apart, which is `ids.case-collision` (DEC-2600.10). So a pair that
  differs in both case and normalisation (`É.yml` beside a decomposed `é.yaml`)
  is refused where case is significant too. No probe answers normalisation,
  and `é.yml` beside a decomposed `é.yaml` coexist even where names are
  normalised, both mirroring to `é.json`. The directory-above check cuts each
  ancestor from the raw path, since normalising moves byte offsets.
  `PathKey::of` is unchanged. The messages quote each spelling with `Debug`, which escapes a
  combining mark, because the two print alike.
- **Why lowercase and not full case folding.** Lowercase is what the writer's
  key and the earlier check already use, so `ids.case-collision` keeps its
  exact meaning and no project that `validate` accepts today is refused for
  case. A pair only full folding joins (`ß`, `ss`) is a stated limit.
- **Why canonical and not compatibility equivalence.** Every default file
  system holds `ﬁ` beside `fi`; refusing them would refuse a project that
  checks out everywhere by default. A directory with full case folding (ext4
  or f2fs with `chattr +F`) joins them, as it joins `ß` and `ss`: both pairs
  are stated limits of the key, not pairs no file system joins.
- **Why no probe.** A probe answers for the disk it runs on, while the tree is
  committed and checked out elsewhere; the key answers for every checkout. A
  probe for the name limit or for normalisation would also be another writer
  rule of the kind this entry stops (DEC-2817.2 already declined the first).
- **Stated, not refused.** A name limit below 255 (eCryptfs), a link placed
  between the check and the write, two whole syncs at once and the case
  probe's name, folding tables other than the key, and macOS, which CI does not
  run. `pull`'s name budget is not lowered for eCryptfs.

Pinned by the `ids_check` tests (an NFC/NFD pair and one that also differs in
case give the new code; so does `İ` beside `I` with a combining dot, and adding
`i` with the dot gives one of each code; `é`/`e` and `ﬁ`/`fi` give nothing; a
case-only pair gives only `ids.case-collision`; a file beside a directory of
another case or normalisation gives that code), the `portable_key` unit test,
the `ids_store` tests that `plan_keyed` refuses an NFC/NFD pair, an NFC file
over an NFD directory, a pair that differs in both case and normalisation (as a
file and as a directory), and `İ` beside `I` with a combining dot, under both
keys, while `é`/`e` and, where case is significant, a case pair (`İ` beside
`i` with the dot among them) still plan, the `refuse_folded_paths` test, and the
CLI test that `validate` reports the pair (`ids.path-collision` where the disk
reads both stems back in one spelling) and `plan` refuses it with nothing
written.

<a id="dec-3325-6"></a>

**DEC-3325.6. A rename the declarations did not follow is decided once, from four
facts, and the command renames the declaration's own key itself (#3325 part
a1b).** A rename of a column, table or role is judged by `rename_state::decide`
from whether the old and the new name are *declared* in the files as read and
*recorded* in the identity files, plus the shape of the two names. It returns a
form or a typed reason, and every message is made from the reason: no state is
decided where it is printed. An old name declared and recorded with the new one
neither is the command's form: the key is renamed in memory (a column keeps its
place; the `table:` line; the `role:` line), a pending `renamed_from:` of the
table's columns is given the new table name, since the renderer keeps one only
while its table matches, and then the walk and the writer of DEC-3325.1 to
DEC-3325.5 run on the result, so that the canonical check, the read-back, the
in-place write, the list of what is left and exit 0 hold by construction and no
second path writes anything. The key is changed in the files already parsed and in the
declared schema the walk asks, by moving what is there; the walk's own copy of the
files is the one it always made (#3365 is the open design for that copy). An old
name declared and not the new one recorded, with the new declared, is the edited-first form
and goes the same way, byte for byte. Every state of the sixteen that is neither,
and that has no wording of its own, stays the identity resolver's.

The refusals, each exit 2 with nothing written (declarations, identity files and
intent files compared by byte in the tests): `rename.new-exists` (a column, table
or role holds the new name, or a view or routine does where the dialect gives them
one namespace), `rename.both-declared`, `rename.neither-declared`,
`rename.not-recorded` (also a computed column, which has no identity),
`rename.already-recorded`, `rename.unknown`, `rename.same-name`, `rename.new-name`
(a blank name, or a column name holding a dot) and `rename.partition` (a partition
cannot be changed yet, so no file is edited for a rename that could not be planned).
Only `rename.unknown` calls the name a likely typo, in the resolver's own words (a test of
#3465 pins them for a role); the other states have a wording of their own, and a state the
resolver alone can judge keeps its. A batch is judged intent by intent, a column of a
table the same batch renames by the table's old name, and one refused intent
refuses the batch. A chain or swap in one batch is refused as `rename.new-exists`.

`rename-table` leaves the YAML file where it is (file names mean nothing to the
loader and the identity file follows the YAML file's name, SPEC 5.1), and says once
that the file is still named for the old table, by the whole old name or by its
table part when that is what changed, so the user can rename it and run `plan`.

The edited-first states that today's tests pin are unchanged. The one test of the
old refusal of an untouched declaration, `an_untouched_declaration_is_still_refused_and_nothing_is_written`,
is replaced by `an_untouched_declaration_is_renamed_by_the_command`.

<a id="dec-3325-7"></a>

**DEC-3325.7. The prompt writes declarations only after an explicit answer, and
refuses before it records anything (#3325 part a1b).** An answer of the prompt that
renames a column, table or role carries its names with the same functions as the
command (`rename_files::carry_answers`); the prompt says so before its first question
when a choice can be one. Only the renames answered are carried; a type or a text
search rename chosen there is recorded as before, and `renamed_from:` carries
nothing. `plan --check`, `--no-input` and a run without a terminal ask nothing and
write no declaration, byte for byte as before: their output names `pbps rename ...`,
which now does the whole rename.

The order is the command's: everything that can refuse does so first (a file that
has to change and is not canonical, which prints the `pbps fmt` line; a result that
does not read back; an identity tree that cannot be planned), and then nothing is
recorded and the prompt falls through to the commands of SPEC 6.4. Then the
declarations are written, then the identity files, so a run that stops between the
two is finished by asking again (DEC-3325.3). The prompt used to record the identity
first and let the plan fail on the names it had not carried (`nothing holds ... before
change N`, measured); the plan is now made again from the files as they stand. The
refusal of a rename the prompt cannot carry is always the same refusal the command
makes, because both call `plan_rewrite`.

An answer is valid for the bytes that produced the question (round 1 of review of
this decision found it was not). `plan` asks from one read of the declarations, and
carrying the answer reads them again; a file changed meanwhile (changed back by an
editor, a pull) would have classified the answer against bytes the person never saw,
possibly as the command's form, renaming a key they did not write, and recorded an
identity resolved against the first read. The second read is therefore compared with
the first, byte for byte (round 6 found that comparing the parsed project, `Loaded`
equality, compares meaning, which ignores a column's place in its table and every
comment, and the place decides the `CREATE TABLE`): an interactive `plan` reads every
declaration file's text once and builds its project from those texts
(`load_quiet_from`, which the non-interactive plan does not do: no extra read or hash
there), so the question has no second look with a window of its own, and both checks
compare the files' text with that read. A difference writes nothing, records nothing, prints one line, and the plan starts
again from the files (`Resolved::Reload`). The whole-project read is the one the carry
makes anyway; no third read is added, and the write-time check of DEC-3325.3 still
guards the window after it. An answer that carries nothing (a drop, a type)
recorded the identity resolved from the first read with no second read at all, so the
same hole was there; it is closed by the same rule: before the write the declarations
are read once more, on the interactive path only (the texts alone, no more than the
carry's own second read), and a difference records nothing, prints the same line and
asks again (`rename_files::record_uncarried`, `Resolved::Reload`). The identity
files are part of what the question was asked from (round 24): another run that records
a decision while the person thinks (a drop of the very column) leaves the declarations
byte for byte the same, and the answer, resolved against the first read of the
identities and written over them, would undo it. Both paths therefore read the identity
files once more and compare them with the ones the question was asked from
(`identities_moved`); a difference is stale like any other. An identity tree
that cannot be planned (two declarations that map to one identity path) is a refusal
with its own text, then the commands of 6.4, not an error that leaves `plan`: nothing
is written at that point.

The check of names is one rule, not a prediction. Four rounds of review each found one
more kind the rename did not ask (a SQL Server trigger, an index or a standalone sequence,
a serial column's named sequence, then two renames of one batch meeting each other, then a
collision the project already had read as a new one by its rewritten text). So the rename
no longer predicts what `validate` would refuse, and no longer compares with the schema
before it. It is asked of the schema the bytes about to be written READ BACK AS, once, and
of no other: `plan_rewrite` reads the staged files back before it allows a write
(DEC-3325.3), and `pbps_dialect::name_collisions` is asked of that project, so the keys
the batch changed and the references the walk carried (a carried reference can itself
make a collision: a `history:` rewritten onto a declared table's name) are both in it, and
no schema other than the one written can be asked. The sixth round found the earlier
place, after `apply` and before the walk, was that other schema. Not asked while another
refusal is pending, whose files were not read back; a read-back that fails to load is
refused as before. It is the one list of the collision passes `validate` itself
runs (module, history, index and generated-name, constraint names), and `validate` calls
it. A diagnostic that needs no second holder is not in it: the routine-shape check of
`check_module_names` (a PostgreSQL function declared without an argument list) is split
out as `check_module_name_collisions`, so an unrelated rename carries and lists it
(DEC-3325.4) instead of refusing as `rename.new-exists`, while `validate` asks the list and
then `check_module_shapes`: its set and wording are unchanged, and its order is not a promise. The other three passes were swept for the same shape: the
history, index and generated-name, and constraint passes each report only a name two
things hold. If it is not empty the rename is refused whole under `rename.new-exists`: "With this
rename the declarations hold a name `validate` refuses:" and `validate`'s own sentences,
each once. The lead is true whether the rename made the collision or the project already
had it, which is deliberately not computed: a project that holds one is one `validate`
refuses and no plan can be made of, so the rename is refused until it is removed. This
applies to every form (the command, a batch, the edited-first form, whose schema already
holds the new name, and the prompt's carry, which calls the same function), and it is asked
always, not only for a table rename, because it is one pass over a schema already in memory.
The edited-first form, which asked nothing before, is refused when a collision stands, and
before this decision wrote the rename and listed `validate`'s complaint afterwards. Two
triggers of one name on two tables that the rename makes meet (DEC-3325.4 listed it as
"left as written") are now refused too. Not in the list, and so not refused: a name `validate`
refuses for what it is rather than for what holds it (a SQLite ledger name, a reserved
prefix), a partition series that would name a partition so (PostgreSQL), and a PostgreSQL
enum or domain named like the table, which `validate` itself does not know; the rename
writes and lists those as DEC-3325.4 decides.

Under `--format json` the plan that carried an answered rename prints nothing and
restarts. What the carry left for the user to edit (a consumer contract that still names
the old column, an expression left alone) is held by `output::carry`, and every `plan`
report is built from it (`Report::new`), so a restart (a conversion accepted) and an early
exit (a conversion required, a blocker, a stale tree, a failed step) cannot forget it; a
rename that leaves nothing adds nothing. A failure staging the answer under JSON (the
rename makes a short `depends_on` item ambiguous, or the files changed under the read)
is the plan's structured failure with each load error's file and reason, `rename.unstageable`,
and nothing is recorded; a failure after the first write is not covered (#3505).

<a id="dec-3325-8"></a>

**DEC-3325.8. Three points the design left open (#3325 part a1b).** (1) A result of
the command that `validate` refuses (a SQLite table moved to another schema, a role
with no `usage` on the new schema) is written and listed, exit 0, as DEC-3325.4
decides; it is not refused before writing, which supersedes the sentence of the
design note that said so for SQLite. (2) A type and a text search object are not
carried and are not given the command's form: their commands behave exactly as
before. (3) `rename.already-recorded` is a refusal in its own words: the rename was
recorded before, or a name is mistyped; nothing is written and the names of a
recorded rename are not carried. A run stopped halfway is finished through the
edited-first form (the key is then already written and the rename not yet
recorded), never through this state, which needs the new name recorded.

<a id="dec-3325-9"></a>

**DEC-3325.9. A batch of renames is decided as a batch, from one index (#3503 round 7).**
Seven rounds of review found three classes (a collision, a stale answer, the JSON) and each
closed by one mechanism and stayed closed; what remained had one root: the batch was decided
as N independent renames, each looked up against the files as they were and applied by
scanning, with no model of the batch. So (a) what two renames do to each other was found
late, by the loader, as a load error (exit 1, on files that were valid), and (b) every step
paid per rename. The fix is the batch model, in one place. `Held::new` builds the index once:
each table (a partition too) with its file, its table and whether it is a partition, each role
with its file, the recorded columns by `IdsIndex::column_uid`, and the table a rename moves
away from. `look` asks it by lookup; nothing in `rename_state.rs` loops over the files, the
declared tables or a table's columns per rename. `decide_all` then judges the batch, after the
per-rename decisions and before `apply`: the changes the command makes are keyed by the name
they move to (by kind: table, role, and a column with its table as the files hold it), and a
second change to a taken name is refused as `rename.meets`, an intent refusal (exit 2, files
byte-equal), naming both renames. Each change carries the file that holds its key to `apply`,
which groups a table's column changes into one pass and finds what refers to a renamed table
in one pass for the batch.
The rule for each shape, measured on the commit before and pinned by tests: two tables, two
roles or two columns of one table to one new name: refused as `rename.meets` (before, the
first two were a load error, and the columns the identity resolver's answer); a chain
`a -> b, b -> c`, a swap, and a rename onto a name another rename vacates: refused as
existing, which is true of the files as they stand (the first step sees the new name declared;
a batch does not rely on the order of its renames) and is not widened; a column rename and
its table's rename: allowed, composed; the same rename given twice: one rename; one key to two
new names: the first is made and the other is the identity resolver's, as before. The
read-back collision check of round 5 stays the judge of what is allowed. `rename.meets` is a
new id because `rename.new-exists` says the name exists, which is false here.

<a id="dec-3325-10"></a>

**DEC-3325.10. A partition whose key was changed by hand is recorded; only the command's own
write of a partition's key is refused (#3503, merge group).** Round 6 refused both forms,
on the ground that a partition's rename cannot be planned. That ground is true of a plan
(DEC-1690.1 refuses it there) and not of a baseline: a partition renamed in the database is
followed by changing its key under the parent's `partitions:` and recording the rename, and
the baseline then finds the recorded partition under its new name (#1852, whose live test
does exactly this and failed in the merge group). So the edited-first form records, as it
did before this change; `rename.partition` is said only where the command would have to
write the key itself, which it does not do for a partition. The rebuilt-partition exception
of round 6 goes with the refusal it was an exception to.

<a id="dec-3325-11"></a>

**DEC-3325.11. On PostgreSQL the plan refuses a rename that rewrites a module it does not
restate, by one function asked at plan time and again before apply's first statement
(#3325 part a2).** A column or table rename rewrites the views, `BEGIN ATOMIC` routines
and triggers that read it, so the database then holds text the declarations do not. The
plan used to pass and `apply` refused after its statements ran, with a `failed` ledger
entry, under "moved while this plan was running, and not because of it". Measured on 16.15
and 18.6 through `pbps` (`#3325 a2` measure notes): the refusal set is what `apply`'s
comparison refuses, which is smaller and in one case larger than what `rename_impact` calls
carried.
- **The rule is one sentence:** the plan refuses exactly what `apply`'s comparison would
  refuse because of this plan's renames. A column rename travels along the catalog edges that
  name the column (`refobjsubid = attnum`), also in every table below it (`pg_inherits`: a
  view over a partition holds its edge on the partition) **as the plan has the tables when
  the rename runs**: a partition the plan detaches or drops before the rename is not renamed
  with its parent's column, and a view that reads it keeps its text (measured on 16.15 and
  18.6: `apply` passes it, which the plan used to refuse); one detached after the rename
  was renamed along with it. A partition the plan attaches before the rename is not added
  (the walk would need the column's name in that table at the start): that is the stated
  direction, left to `apply` (measured: the plan passes and `apply` refuses it); a table
  rename or a move to another
  schema travels along the edges to the table, whole or per column (DEC-3325.12 says which
  column edges), **and to its row type and that type's array
  type** (`pg_type`: a cast, a parameter, `RETURNS app.t` or `app.t[]`, which `apply` also
  refuses, as a routine named by the table in its arguments changes identity); a column
  rename does not follow the row type. A move also travels along the edges to the table's
  indexes and its owned and identity sequences, which `SET SCHEMA` takes along (a
  `'app.t_id_seq'::regclass` literal, `nextval(...)`, an index by its oid: measured on 16.15
  and 18.6, `apply` refuses each after a move and none after a rename in the same schema,
  which keeps their names); the constraints it takes along are reached only through a routine
  that also reads the table, and a toast table, an extended statistics object and the
  partitions stay where they are. A policy, a sequence the table owns and a publication
  are no module and move nothing. A user rule on a view moves nothing of the
  view's own text, a materialized view and a module the recorded state does not hold are not
  compared, and a name only inside a routine body kept as text is never rewritten, so none
  of them is refused. (Such a routine's parameter and return types are edges it holds itself
  and are followed: `RETURNS app.t` refuses a rename or move of `app.t`.)
- **One read, kept apart from the filter.** `pbps_pg::rename_followers::edges` reads every
  target of the plan in one statement (the targets travel as one JSON text parameter, so no
  name is spliced and the statement does not change shape with the plan), and returns the
  rows that are not modules too: a reader of a table's own CHECK, index or generated
  expressions can join the same rows (they fail the same way through another comparison, and
  are not part of a2). `rename_impact` stays the apply-time report; it asks one target at a
  time and scans every routine body, about 59 ms a target measured on 300 routines, and the
  text half only feeds an advisory.
- **The excuse is shared, not re-derived.** `ChangeSet::touched_modules` is the set the
  comparison excuses and the set the refusal excuses: a module the plan creates, alters or
  drops answers for itself.
- **The membership is the plan's, at the step of the rename.** The statement walks
  `pg_inherits` as the database holds it, which is the membership before the plan; the
  plan passes it, per column target, the partitions that have left the target's table by
  the target's first rename, and the walk does not go through them
  (`rename_followers::tables_gone_by_the_rename`). The list is read off the plan in one
  pass, in the plan's order, with no projection: a partition of the recorded state (found by
  its identity, listed by its start name) that the plan detaches or drops has left; an
  `AttachPartition` of that identity takes it out of the list again; the target's first
  `RenameColumn` takes the list as it stands. One detached after the rename was renamed
  along with it and is still walked. **Each distinct list travels once** (#3550 round 14):
  a list belongs to a *snapshot* of its parent, which a detach, a drop or an attach changes,
  not to a target, so C renamed columns of one parent after the same detaches share one list
  of P names and not C copies (`Gone { lists, of }`). The JSON parameter is one document,
  `{asked: [..., list], lists: [[names]]}`, and the statement resolves each list's names
  once (`gone` CTE) and the walk skips a partition by `(list, relation)`. It is one
  statement and one round trip as before. The
  question is therefore asked of the plan in its final order (`check_final_order` at plan
  time, the saved plan's order in `apply`): asked with the names, where the changes are
  still in the differ's order, the rename came before the detach it follows and the
  partition counted as a member. The first version took the list from
  `PhysicalSources::members_at` at the start and before the step, which cost the whole
  baseline and two reads per renamed column (#3550 rounds 8 to 10); that is gone, and with it the fallback for a projection that could not be read: nothing is
  read that can be unavailable. **Where the two differ:** a partition
  detached and attached to *another* parent before the rename counts as a member here
  (over-refusal); the model cannot make that plan (measured on 16.15 and 18.6: moving a
  partition between parents in one plan is refused as "pbps can create one but not change
  it yet"). No under-refusal against the projection was found.
- **A plan with no rename asks nothing.** The check returns before anything is allocated or
  read when no change renames a table or a column. The plan's name history
  (`PlanNames::of`) is built once by the caller, which asks the rename check first with a
  borrow and then hands the history to the drop-blocker check: `check_final_order` at plan
  time and a fresh run's preflight (`ApplySession::fresh_run_questions`); a resume asks only
  the drop check. `touched_modules` is likewise taken once.
- **Apply asks again, before the first statement of a fresh run,** through
  `ApplySession::refuse_unfollowed_renames` in `preflight`, with the same function and
  words, so a plan file the check never saw is refused by name with nothing applied. A
  resume does not ask: by then the plan's first statements have run and moved the catalog,
  and a target that was renamed is under its new name (the first placement, inside
  `drop_blockers`, which a resume also runs, failed two staged-resume live tests with
  "table app.t is not in this database"). The comparison's own message is unchanged: after
  this check the modules a rename rewrote cannot be in it, so "another session" is true of
  what remains.

<a id="dec-3325-12"></a>

**DEC-3325.12. The plan-time refusal follows the edges a rewrite goes along, and a column
edge only when the depender's stored tree names the table; what it leaves to `apply` and what
it over-refuses are named and counted (#3325 part a2).** The rule of DEC-3325.11 follows a
catalog edge, and an edge is not a rewrite. PostgreSQL stores a view, a `BEGIN ATOMIC` body
and a trigger as parse trees and deparses them on read, so a rename changes the text only
where the deparser prints the name, and the plan cannot run the deparser. The rule below is
the set of edges that predicts the text best without it. It was reached by measurement
(16.15 and 18.6, 60 modules over three renames of tables, the same moved, and eight column
renames, one live test for each, rows in `rename_followers3325.rs`) after rounds of patching
a discriminator over the edges, and it replaces them.
- **Followed, a table target (rename or move), never discriminated:** the whole-relation
  edges (`refobjsubid = 0`: `count(*)`, a whole-row read, a `regclass` literal); the edges to
  the row type and its array type **held by the rule, routine or trigger itself** (a cast,
  `coalesce(r, NULL)`, a parameter, `RETURNS app.t`); for a move, the edges to the table's
  indexes and owned and identity sequences. A user rule on a view is never followed and
  never consulted: the view's own `_RETURN` decides.
- **Followed if the tree names the table, a table target's column edges** (`refobjsubid >
  0`: `SELECT b FROM app.t`, `count(b)`, `ON CONFLICT ON CONSTRAINT`, a trigger `UPDATE OF
  b`): the edge is followed only when the stored tree of the depender holds a range-table
  entry of the table, `:relid <oid> ` in the node text of `pg_rewrite.ev_action`,
  `pg_proc.prosqlbody` or `pg_trigger.tgqual`, chosen by the depender's class. **Why the
  tree and not the edges:** a field read of a row, `(r).a` over a view whose column `r` has
  the row type, records the very edge of a column read, `SELECT a FROM app.t`, and only the
  second changes text under a rename. Nothing in the edge tells them apart, and an earlier
  rule that looked at the depender's other edges was wrong by depender, not by expression
  (a module that reads the column and takes a row of the type from elsewhere lost its edge).
  The tree does tell them apart: a column read puts the table in the range table, a field
  read puts the other view there. Measured on all 60 modules and both servers, the tree
  names a renamed table for 17 modules, and the text of every one of them changes: it never
  names one for a module whose text stays.
- **The match is exact, and its failure is a miss.** The oid is followed by a space in every
  stored tree of both servers (about 250 trees each in the fixture database: no other
  character, none at the end of the text), so the predicate is `position(':relid ' || oid || ' ' IN tree)`, and
  `:relid 123` does not match `:relid 1234`. `:relid` is printed by a range-table entry and by
  its permission entry (the same oid), and `:relid 0` by a subquery entry, which no table
  has. If a server prints the tree in another form, **nothing matches**, the column edges are
  not followed and the module is left to `apply`: a miss, never a refusal of an unchanged
  module, and the matrix tests on both servers are what notice. A view over a partition or
  an inheritance child names the child, which a rename of the parent does not rename or move,
  so it is not followed (`v_pt1`); a view over the parent is (`v_ptw`).
- **Not followed:** the type of a view's own column (`pg_class`, `objsubid > 0`); `CARRIED` is
  as on master. **A column target** follows the edges that name the column and nothing else.
- **Left to `apply`, counted from the matrix (the plan lets it through, `apply`'s read-back
  refuses and rolls back):** four shapes, on a rename of tables and on a move, all
  `ARRAY[]::app.t[]`: with no other reference (`v_array`, `v_arr_u`, `v_arr_from`) or beside
  a column of the row type (`v_both`). The empty array node records no edge, only the view's
  own column does, and the table is not in the tree. The node prints `:array_typeid`, which
  holds for exactly these four in the matrix, but also for `ARRAY[r]` over an inherited
  column, whose text a rename does not change (measured), so it is not used: it would
  over-refuse. A trigger is never one of these: it holds the whole-relation edge to its
  table, and a trigger on a renamed table is refused earlier, by `validate`, because the
  declarations still say it is on the old name. #3552 is the exact answer.
- **Over-refused, counted from the matrix:** none for a table or a move (the 27 and 35
  modules the plan refuses are the 31 and 39 that `apply` refuses, less the four above). For
  a column rename, three modules that read the column through an alias list keep their text,
  `apply` passes them and the plan refuses them (a view `SELECT x.stable FROM app.t AS
  x(stable)`, the same in a `BEGIN ATOMIC` routine, and a list that covers only the renamed
  column). Restating the identical definition clears nothing. The refusal says so after its
  remedy, only for a column rename (a table rename or a move always rewrites), and names the
  way through today: drop the module in this plan and create it again in the next. The live
  test `an_alias_list_view_is_refused_by_the_edge_rule_and_dropped_then_recreated_passes` pins
  it, and #3552 flips it.
- **Why the engine is not asked.** The exact answer is to run the rename in a savepoint of the
  planning transaction and read the definitions back. Measured: that takes ACCESS EXCLUSIVE
  on every renamed table (an ordinary reader that arrived behind a queued rename waited 4 s
  on a 5 s query), needs ownership of the table (a role with only SELECT plans today and
  would fail with "must be owner"), fails in a read-only transaction and on a hot standby, and
  fires the site's `ddl_command_start` event triggers. `plan` takes only ACCESS SHARE today
  and runs no rename, so it keeps doing neither.
- **Pinned as one matrix.** `the_refusal_of_a_table_rename_is_the_matrix_set`,
  `the_refusal_of_a_schema_move_is_the_matrix_set` and
  `the_refusal_of_a_column_rename_is_the_matrix_set` assert the refused set equal to the rows
  of one table, each with its reason in a word and the known disagreements marked, and refuse
  a fixture object that has no row. The two table tests then drop what the plan refuses and
  apply. `a_stored_tree_names_a_relation_by_its_oid_and_a_space` pins the delimiter on the
  text each server prints and on made-up text for the prefix case.

<a id="dec-3557-1"></a>

**DEC-3557.1. The last-column rule reads one table's columns from the identity file by a scan, and builds no index per step (#3557).**

- **What it was.** `last_column::requirements` built two `IdsIndex`es per added or dropped
  column of a plan on an engine that refuses a table's last column (SQLite, SQL Server), so a
  plan of N tables built `4N + 12` indexes and took 11 to 16 s at 1,600 tables (about 250 s at
  6,400), twice over: in the schedule and in the final check. The rule asks of the table's
  columns and of nothing else (`replacement` read only `columns_of`).
- **What it is now.** One rule, `last_column::replacement`, asks the identities one question,
  `ColumnsOfTable::columns_of_table` (the columns recorded under a table, by uid), and two
  callers answer it differently on purpose. **The per-step `requirements` scans:**
  `IdsFile::columns_of_table` reads the file's columns once and keeps the table's, in uid
  order, which is `IdsIndex::columns_of`'s answer; a step asks about one table, and a build
  per step was the whole cost. **The differ's pass (`order::last_column::order`) indexes:** it
  asks of every table a plan drops from, so it builds its two `IdsIndex`es once and asks
  them per table; a scan per table there is quadratic in those tables (measured: the pass
  alone 4.2 ms / 64 ms / 1.26 s at 400 / 1,600 / 6,400 tables dropping a column each, 1.0 /
  4.5 / 29 ms with the indexes, the same calls). The first form of this change gave the pass
  the scan and was wrong. Nothing is cached across calls. The columns of one table are
  **not** a range of `IdsFile.columns`: it is ordered by uid, and a uid says nothing of its
  table. Pinned by `the_identity_indexes_a_plan_builds_do_not_grow_with_its_tables` (builds
  constant, and the per-step scans proportional to the steps) and
  `the_differs_pass_builds_two_indexes_and_scans_for_no_table` (two builds, no scan, for 4 and
  for 40 tables); the counters are `index_builds()` and `table_scans()` in `pbps-model::ids`
  behind the `count-index-builds` feature.
- **Why no cache.** A cache of the index in the `IdsFile` or beside it would go stale: the
  file's fields are public and written directly at about 180 places, so no cache of it can
  be kept right. An index held by `Snapshot` would be safe (a `&IdsFile` cannot change under
  it) and was not done: `Snapshot` is built by struct literal at about 80 production and 300
  test sites. Do not add a cache to `IdsFile`; if the scan itself must go (it is still one
  pass over the file per step), the design is a `ColumnRef`-ordered map that `IdsFile` keeps
  behind its writers, which is a change of the type and is its own issue.
- **Measured** (release build, offline SQLite plan, one added column per table, three
  runs): 400 tables 1.1 to 1.3 s before, 0.32 to 0.40 s after; 1,600 tables 14.0 to 16.1 s
  before, 2.2 to 2.7 s after; 6,400 tables 33 to 47 s after (241 to 290 s before, measured on
  the earlier build of #3557). The plans are byte for byte the same apart from `created_at`
  (the same checksum).

<a id="dec-3325-13"></a>

**DEC-3325.13. The apply preflight says of a carried view that the same plan restates what
is true of it, not that its consumers see no change; it compares no names (#3325 part b,
#3326 part 2).** DECISIONS 395 printed "a view also keeps its old output column name as an
alias, so the view's own consumers see no change" for every carried view. That holds for a
view nobody rewrites. A view the plan restates is dropped and created from its new text
(ADR-0009: `CREATE OR REPLACE VIEW` cannot rename a column), so its output names are those of
that text and the engine's alias is gone.
- **Measured** (PostgreSQL 18.6, the primary of CI; a debug build of master 5af858709; a
  fresh database per cell; `app.t(id, b)`, `app.v = SELECT b FROM app.t`, then
  `pbps rename app.t.b c`): **restated as
  `SELECT c FROM app.t`**: the preflight printed the sentence, and `\d+ app.v` after the apply
  showed the output column `c`: the sentence was false. **Restated as `SELECT c AS b`**: the
  same sentence, the output column stayed `b`. **Not restated**: `plan --db` refuses
  (DEC-3325.11) and `plan --out` without a database writes a preview that `apply` refuses, so
  the sentence is printed for a view the plan leaves alone only when nothing manages it (an
  undeclared view reading the table directly: printed, true, output column `b` after). **A
  declared consumer `app.w = SELECT b FROM app.v` left unchanged next to the restated view**:
  `plan --db` accepted the plan, and `apply` failed on the engine's error (`column "b" does not
  exist`, statement 5 of 5), the whole plan rolled back and the database untouched; after the
  false sentence. **An undeclared consumer view or materialized view reading `v.b`**: refused
  at `plan --db` by `module_dependents` (a materialized view is one this model does not hold).
  A materialized view cannot be declared as `v`; there is no cell for it.
- **The rule.** `apply` marks the carried referrers whose module is in
  `ChangeSet::touched_modules`, the set DEC-3325.11 uses to excuse a module a rename
  rewrote, so the two cannot disagree about what "restated" means. For a carried view so
  marked the note is one sentence of fact: "`app.v` is restated by this plan: its output
  column names are those of its new text." A view not marked keeps the old sentence, word
  for word; where both occur each sentence names its views. A carried object that is not a
  view, and a restated module that is not a carried view, change nothing.
- **Why wording only.** The names the new text produces are known to the engine alone: the
  model holds no view columns (SPEC 4.1) and pbps never parses SQL (SPEC 14.3). Comparing
  them (the third option of the design note on #3325) would put a catalog read and a build of the declared
  view on a path every connected PostgreSQL plan takes, and a printed finding would still be
  only that. The maintainer chose the wording (2026-12-21). The sentence is also true when
  the new text keeps the old names, which is the reason it states no change.
- **Not changed.** The listing line "carried into the new name, keeps working" under a
  restated view; SQLite's note for a `SELECT *` view whose column was renamed, which says
  "keeps working" of a view whose own output names changed (measured on SQLite in the design
  note, cell c5a).
- **Pinned by** `a_carried_view_the_plan_restates_is_not_promised_its_old_output_name`,
  `only_the_restated_module_itself_changes_the_view_sentence` (`deploy/tests.rs`) and the
  three `impact` tests of `pbps-pg` on the sentences.

<a id="dec-3497-1"></a>

**DEC-3497.1. The message after a failed identity write says how far the write got, from a fact of the error.**
Issue #3497. `TreeWrite::apply` stages every file before it places any, so a failure
while staging leaves the tree as it was; once it has placed a file, that file stays
placed whatever fails after it (DEC-3325.3). The one sentence "the rename is not
recorded, so run the same command again" was true only of the first case.

- **The fact is typed.** `apply` fails with `Written`, read back by `ids_store::written_of`:
  `Nothing`, `Partly { placed, pending }` or `Whole { unremoved }`. The error prints as
  its cause does and has the cause's chain beneath it, so a caller that only prints it
  prints what it did. An error that did not come from `apply` has no fact, and the
  message claims nothing.
- **Nothing placed:** the sentence is unchanged byte for byte
  (`a_failure_before_any_placement_keeps_the_sentence_it_always_had`; with no declaration
  written the error is still the bare one).
- **Some placed:** `identity files written: child.json; not written: parent.json; the
  renames in the written files are recorded, so run the command again with only the
  renames not yet recorded`. Measured on a batch with `child.json` placed and `parent.json`
  as it was: the same batch is refused (`` `app.kid` is already recorded and nothing is
  called `app.child` ``, exit 2, nothing written) and the one outstanding rename succeeds
  (`a_batch_recorded_in_part_is_refused_whole_and_finished_by_its_outstanding_renames`).
- **All placed:** `every identity file is written, so the rename is recorded and there is
  nothing to run again`. Measured: the same batch is refused for every rename
  (`a_batch_recorded_whole_is_refused_when_run_again`). Where a removal failed, the old
  path of each moved file that still stands is named, because the next read of the tree
  names a file and its old copy as one identity
  (`identity tree `.pbps/ids` is inconsistent: ... appears in parent.json and
  parent_old.json`, exit 1 from every command;
  `an_old_copy_beside_its_new_identity_file_is_refused_by_the_next_command`) and the
  remedy is to delete the old file: the same test deletes it, and the next rename is
  then recorded.
  The advice to delete the old copies is replaced by DEC-3637.1, which states only what
  the write did and advises nothing about a path.
- **`unremoved` is established, not subtracted.** Before the first removal the write
  settles which planned removals are old copies (the path after any set-aside, dropped
  when it is the file this write placed), and `unremoved` is those not yet removed, named
  where they stand and only while they do. A removal the loop had not reached was not
  checked, so naming it could name a placed file through an alias; measured with a
  symlinked directory (`an_alias_of_a_placed_file_is_never_named_as_an_old_copy_to_delete`:
  the old subtraction named the alias, this names only the removal that failed).
- **Not changed:** the writer does not undo a placed file. A write that stops between
  two files is finished by the next command, as DEC-3325.3 says; this only stops the
  message from saying otherwise.

<a id="dec-3637-1"></a>

**DEC-3637.1. After a failed identity write the message states what the write did and did not do, and advises nothing about a path.** Issue #3637, on DEC-3497.1, whose "delete the old copy" advice it replaces.

- **Words follow the command.** A command whose intents are all renames the walk carries
  says "rename", as it always did; any other intent (a drop, a requirement) or a mix says
  "decision" (`rename_files::Records`). Pinned by
  `a_command_that_records_more_than_renames_does_not_say_rename` and
  `the_words_follow_the_intents_of_the_command`.
- **The rule.** The message states the write's own acts in the past tense and what is
  recorded. It never tells the user to delete or change a path, never says a path "still
  stands", and never says what another command will say of a particular path (the choice
  of DEC-3540's refusal: it names no route and states what binds). Why proof was the wrong
  bar: five findings of one class (an alias after a failed removal, an alias after a partial
  stop, a file still holding another identity, a comparison that could not be made, a path
  that is no longer the file) were each a check made while the write ran, and a proof of the
  past is not a proof when the user reads the message.
- **The sentences.** `; the write did not remove these old files, whose content it had
  written under new names: X`; `; it left X alone, since it could not tell it from a file
  it had placed`; when either is said, one fact about the reader and no path,
  `; a tree that holds one identity in two files is refused when it is read` (pinned for
  the tree format by `an_old_copy_beside_its_new_identity_file_is_refused_by_the_next_command`);
  after a partial stop the retry reads `; once the tree reads, run the command again with
  only the renames not yet recorded` when something was left, and `, so run the command
  again with only the renames not yet recorded` when nothing was. An old file moved aside
  is listed where it stands, in the same list; the aside message of the writer itself says
  where a file was moved and that the write did not remove what is there. Pinned byte for
  byte by `a_partial_stop_states_the_removals_it_did_not_make_and_what_it_left_alone` and
  `a_write_that_failed_after_placing_every_file_says_the_rename_is_recorded`, and by
  `no_message_after_a_failed_identity_write_advises_about_a_path`, which scans every
  message for "delete", "still stand" and "the next read names".
- **What an old file is.** The list holds a planned removal not carried out of an old file
  whose own identity is in a file this write writes, paired with every written file that
  holds one of its identities (`TreeWrite::moved`, one rule for every direction: a move, a
  detach, an attach). Where an identity went is read from the files written, by uid, never
  from the placement: a partitioned parent's file holds its children's, a child may detach
  into a file of its own, and a standalone table that becomes a partition child has its
  identity in its parent's file, so its old file is paired with it
  (`a_table_that_becomes_a_partition_moves_into_its_parents_file_and_back`; an old file
  whose identity is in no written file pairs nothing,
  `an_old_file_is_not_paired_when_its_identity_is_in_no_file_written`). A path the
  filesystem says is absent is left out (an omission, not a claim), and a path the write
  saw to be a placed file (`Sameness::Same`) is no old file.
- **Both callers word it one way.** The command and the interactive `plan` path pick the
  noun with `Records::of` over the intents they record (a prompt can answer a rename and a
  drop in one run, `an_interactive_batch_with_a_rename_and_a_drop_is_carried_and_worded_decision`).
- **Actions are guarded apart from words.** `same_file` answers `Same`, `Different` or
  `Unknown`, and `Unknown` is never read as different: a removal whose comparison with a
  placed file could not be made is not carried out and is listed as left alone. Pinned by
  `the_comparison_of_two_files_is_the_same_different_or_cannot_tell`,
  `an_old_path_that_cannot_be_compared_with_a_placed_file_is_left_alone_and_not_removed`,
  `a_path_whose_comparison_was_not_made_is_left_alone_and_never_listed_as_unremoved`,
  `a_partial_stop_never_names_the_only_copy_of_a_file_still_pending`,
  `a_partial_stop_never_names_an_old_file_that_holds_another_identity_not_yet_placed`,
  `a_partial_stop_never_names_an_alias_of_a_placed_file_as_an_old_copy`,
  `a_whole_placement_names_the_old_file_whose_removal_failed` and
  `an_old_file_moved_aside_is_listed_where_it_stands_with_the_unremoved`.
- **Limit.** The stop is injected only by the test seam; the end-to-end retry after deleting
  the named copy is the state `an_old_copy_beside_its_new_identity_file_is_refused_by_the_next_command`
  builds by hand.
