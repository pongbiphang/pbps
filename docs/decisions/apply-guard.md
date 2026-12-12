# The apply guard

What `apply` checks after its statements run: postconditions, the read-back, and
what the plan itself wrote. Part of the [decision record](../DECISIONS.md),
which says how to add an entry here.

<a id="decision-147"></a>

147. **The read-back and the ledger entry are inside the apply's own
    transaction.** What `apply` records is the database read back, not the
    plan applied to the old state (SPEC §8.2) — and that read used to happen
    after the commit. Between the two, another session could edit a declared
    row or a managed role's grants, and the read would take that in and record
    it as this plan's result: `apply` reporting success, `verify` clean
    against the newly blessed state, and only the next connected plan
    proposing the declaration back. The per-statement postconditions (132,
    136, 143) close the window *inside* each statement; this one is after the
    last of them.
    So `run_uncommitted` leaves the transaction open, the read-back and
    `state::record` run in it, and `commit` is the last thing that happens.
    Two things fall out. The ledger entry becomes as atomic as the change it
    describes — before, a failure to write it left an environment changed with
    nothing saying so — and a failure in the read-back now rolls the
    statements back rather than leaving them applied and unrecorded. The old
    `run_in_transaction`, whose whole shape was "commit immediately", is gone
    rather than left available: it is the misuse this entry is about.
    `bootstrap` had the same shape and is fixed with it; the lock is still
    released after the commit, either way.
    **`apply --staged` keeps the window, by construction.** It runs each
    statement outside a transaction so that a mid-way failure leaves a
    resumable checkpoint (ADR-0003 decision 2), and there is no transaction to
    put its closing read-back in. What guards a staged run is the same set of
    per-statement postconditions, plus the drift check every `--resume` makes
    against the checkpoint.

<a id="decision-148"></a>

148. **The spelling checks name the catalog's objects, not the plan's.**
    `refuse_misspelt` runs before a statement of the plan has run, so the
    database still has the names the *previous* revision left. Almost every
    query it builds converts a literal and names nothing, but one does: the
    key column's collation read (131), which is the whole reason two spellings
    of one key can be caught. Under a renamed table or key column its
    `OBJECT_ID` found nothing, `@coll` came back NULL, and the comparison fell
    back to the database's default collation — silently, which is the shape
    this project keeps paying for: absent read as "nothing to see". Measured
    on a case-sensitive database with a case-insensitive key column: the
    correct names report `a` and `A` as one row, the declared names report no
    conflict at all, and the plan would then hold two inserts the primary key
    refuses.
    So the callers pass what the catalog calls each declared table and its key
    column — `rows::CatalogNames`, built from the two identity files, absent
    entries meaning "as declared". `plan --db` builds it from the resolved and
    recorded ids; `bootstrap` passes none, because nothing it declares exists
    yet; the dev rehearsal builds it from the baseline's ids, since its
    scratch database was built from the previous revision too. Only the table
    and the key column travel: every other declared value reaches the engine
    as a converted literal, under no name at all.

<a id="decision-150"></a>

150. **What `apply` records has to be the baseline plus the plan, and the
    part of that the tool can check exactly is everything the plan does not
    touch.** 147 moved the read-back inside the transaction, which closed the
    window after the commit. The window *before* the statements was still
    open: the pinned checksum is answered at the top of `apply_under_lock`,
    and between that answer and the read-back sit `refuse_unexpressible`, the
    whole of `preflight` — many round trips — and the statements themselves.
    A session that revokes a grant the declarations still hold, or edits a
    declared row of a table this plan never mentions, in that window is taken
    in by the read-back and written down as this plan's own result: `apply`
    reports success, `verify` is clean against it ever after, and only the
    next connected plan proposes the declaration back.
    Neither of the obvious repairs works. Opening the transaction earlier
    moves nothing: SQL Server's metadata reads are read-committed whatever the
    isolation level, so membership in a transaction is not what keeps another
    session out, and raising the isolation level to hold catalog locks for the
    length of a deployment is a cure worse than the disease. Comparing the
    read-back against "the plan applied to the baseline" is not available
    either — computing that is exactly what the read-back exists to avoid,
    since only the engine's stored form compares equal on the next drift check
    (SPEC §8.2).
    What *is* exact needs no dialect knowledge at all: **for every managed
    object no change of this plan names, the state after is the state before.**
    `refuse_unplanned_movement` compares the two, over tables, modules and
    roles, and the apply's own transaction rolls back on a difference. The
    objects the plan does name are exempt because changing them is the point,
    and they are held by the plan's own preconditions and postconditions (132,
    136, 143) and by the locks its statements take. Both ends of a rename
    count as named — the recorded state knows the object by one name and the
    read-back by the other, and a comparison that took one end would read
    every rename as a table vanishing and another appearing.
    Two reads, one question. The baseline is read once and projected twice
    (`baseline_state`): the checksum under the recorded state's spelling and
    the pinned union of scopes, because that is what the plan pinned (98); the
    comparison under the plan's scopes with no reference at all, which is
    exactly how the read-back will be projected. Projecting them differently
    is the false-refusal trap — a cell at its default has three spellings
    (`ObservedRow`) and an `ensure` block that drops a key reads fewer rows
    than the recorded scope, so two views taken under two questions differ
    without anything having moved. Reading the engine twice would be worse
    still: it would ask the same thing twice and could get two answers, which
    is the very thing being detected.
    `refuse_unexpressible` runs on the read-back too, for the same reason it
    runs on every state a command writes down (110): a `WITH GRANT OPTION`
    that arrives mid-apply is as unrecordable as one that was there at the
    start.
    **`apply --staged` is not covered, for the reason 147 gives.** It runs
    each statement outside a transaction on purpose, so there is nothing to
    roll back and a refusal at the end would only strand the environment
    mid-deployment. Its guards remain the per-statement postconditions, the
    checkpoint written after each statement, and the drift check every
    `--resume` makes against that checkpoint.
    The race cannot be staged through two sessions in a test, so the live case
    uses an `AFTER INSERT` trigger that writes a row into a *different*
    declared table: a change landing inside the apply's own transaction,
    between the two reads, which is the window exactly. With the comparison
    reverted, `apply` reports success and records it.

<a id="decision-153"></a>

153. **A table the plan touches is exempt down to the rows the plan names, and
    no further.** 150 compared everything no change of the plan named, and
    exempted a named table whole. An `AFTER` trigger on a declared table
    reaches that table's *other* rows from inside the very statement that
    writes the one the plan asked for — and the statement's postcondition
    speaks for that row alone (132, 136, 143). So the one place a trigger can
    reach was the one place the comparison did not look: the apply committed,
    recorded the trigger's rewrite as its own result, and `verify` called it
    clean. Measured through the CLI with a trigger that rewrites another row
    of the table being inserted into; with the exemption in place the apply
    reports success and records entry #2.
    The table's *shape* stays exempt where the plan names it: altering a
    column is what the plan is for, and a concurrent DDL on the same table
    has to wait for the schema lock this plan's own statements hold. Rows are
    what something can move while the apply is running.

<a id="decision-158"></a>

158. **Two more sides of the same rename, and one of a drop.** 157 said a
    rename is visible from three sides and named the third. It was still short
    by two, and the shape is now unmistakable: **a plan does things to a
    container, and those things show up somewhere the plan never mentions.**
    **A column change re-shapes every row of its table.** A row is keyed by
    column name and each cell reads back in its column's own rendering, so a
    column this plan renames is under one name in the baseline and another in
    the read-back, one it adds is in neither, and one it retypes reads back
    differently. The differ emits only the column change — no row change says
    anything — so 153's row comparison called every row of that table somebody
    else's work and rolled back a valid apply. Rows are compared on the columns
    the plan leaves alone now. Every column-level change counts, not the subset
    that can be argued to alter a rendering: naming one too many only narrows a
    comparison, naming one too few refuses a valid plan.
    **A dropped securable takes its permissions with it.** Measured: a role
    granted `SELECT` on a table holds nothing once the table is dropped. So
    `diff_roles` emits no `REVOKE`, the role is named by no change, and 150's
    whole-role comparison saw the grant vanish and refused. The baseline's
    grants now lose the ones whose object this plan drops, beside 157's
    forwarding of the ones it renames — the two belong together and are written
    together.
    **The count so far, because it is the point:** four rounds of review on
    this one guard, and after the first the findings were all in the same
    direction — the guard inventing movement rather than missing it. Every one
    was a place the plan's own effect reaches past the object the change names.
    The check that would have found them without a reviewer is not "did I
    handle renames" but "for each kind of change, what does it alter that no
    change of its own describes".

<a id="decision-160"></a>

160. **What the plan itself wrote is checked, not excused — and "empty" is
    only safe where it is true.** Three findings, and the first two are one
    mistake made twice: 156 and 150 both *exempted* what the plan touches,
    and an exemption is only correct where something else does the checking.
    For a row there is something else — every row write carries a
    postcondition (132, 136, 143). For a permission and for a module there is
    nothing. `GRANT` reports success and says nothing about what the role now
    holds; `CREATE OR ALTER` reports success and says nothing about what is
    now stored. So a session that reversed either straight afterwards — or a
    database DDL trigger, which does it deterministically — was read back and
    recorded as the plan's own result, with `verify` clean over it ever after.
    **Permissions** are now reconstructed rather than subtracted: what the
    role held, less what this plan revokes, plus what it grants, compared with
    what it holds. That is exact — the statements are `GRANT p ON t TO r`,
    with nothing for the engine to decide — and it subsumes 156, which was
    the same comparison with both sides blinded to the interesting part.
    `PermissionChange` carries the direction, because "the plan moves these"
    cannot say what the role should end up with.
    **Modules** are held to the definition the plan wrote. Comparing exactly
    is safe for a reason the tool already depends on: a module read back
    equals the declaration that produced it, and if it did not, every apply
    would be followed by drift for ever — the live round-trip test says so in
    those words.
    **The third is the opposite shape.** `OLDEST_READABLE_VERSION` reached 3
    through the merge, and a version 3 snapshot predates `module_deps`. For
    `roles` the default is a *true* reading — an environment recorded before
    roles were managed is one with no managed roles — and 138's argument for
    reading it holds. For `module_deps` it is a *missing* one: a revision
    removing several dependent modules has no declaration left carrying their
    `depends_on:` edges, so the order comes from the snapshot, and defaulted
    to empty it falls back to name order and can drop a schema-bound
    dependency before its dependent. Refused, with the re-record
    `check_version` already names. Absent, empty and unreadable are three
    different things, and this is the version boundary being asked to tell
    them apart.
    **And a test that pinned nothing.** The version-boundary test was written
    against `OLDEST_READABLE_VERSION`, so it followed the constant wherever it
    went — it passed unchanged with the boundary put back to 3. A historical
    format version is a fixed thing and the test now names it.

    Superseded by DEC-3406.1 (#3406): `OLDEST_READABLE_VERSION` is gone, and no older state version is read; the rule about absence stands.

<a id="decision-161"></a>

161. **A postcondition is only fair once the statement has run, and only
    against the net result.** 160 gave the plan's own permissions and modules
    a postcondition, which was right, and wired it in two places where it
    could not hold.
    **A module replacement is one name and two changes.** `diff_modules`
    emits `DropModule` then `CreateModule` for a module that changes kind, or
    a trigger that changes its target. Checked change by change, the create
    satisfied `Standing` and the drop then reported the module "still there" —
    because the create had put it back. **Every replacement was refused.**
    Collapsed by name now: the plan is in `order_key` order, which puts the
    drop first, so the last word on a name is the net one.
    **A staged checkpoint is not the end of the plan.** `staged_movement`
    passed the whole `ChangeSet` into a check that had just learned to demand
    the plan's results, so at checkpoint 1 of N it required grants and modules
    from statements still to come, and the run stopped at its first
    checkpoint. `Settled` now says how much has run: `SoFar` compares movement
    alone, `Whole` adds what the plan achieved, and only the last read of a
    staged run gets `Whole`.
    **Two gaps 160 left, of the same kind it closed.** A table the plan
    creates, drops or renames was exempt from the whole-table comparison and
    only its *rows* were checked underneath — so a created table dropped in
    the window was recorded as success. A role with no grants has nothing but
    its name, so the per-target grant comparison had nothing to compare and a
    `CREATE ROLE` another session undid read as success too. Both are
    existence checks now, and existence *only*: the shape of a table comes
    back from the catalog precisely because the engine's stored form is the
    one that compares equal on the next drift check, and holding it to the
    declared shape would refuse valid applies.
    **And a revert check that proved nothing.** The staged wiring was covered
    by a test calling `refuse_unplanned_movement` directly, so reverting
    `staged_movement`'s choice of mode left it green. A test of a pure
    function does not pin the call site that chooses its arguments; the wiring
    has its own test now. That is the second time this round — the version
    boundary in 160 was the first — that a revert did not bite, and both were
    a test written against the thing under it rather than the thing being
    fixed.

<a id="decision-162"></a>

162. **Three places the guard looked, rather than three things it compared.**
    Every one of these is the check being correct about the wrong domain.
    **A target only the plan names.** The per-target grant comparison iterated
    the targets *either side* holds permissions on. A plan that adds the first
    permission a role has on a target puts it in neither set the moment that
    grant is reversed — so the one thing being verified was the one thing the
    loop never visited. The planned targets are unioned in now.
    **A row after its statement commits.** A row write holds itself to what it
    wrote (132, 136, 143), and that is enough inside one transaction: the row
    stays locked until the commit, so nothing else can reach it. A staged run
    commits each statement, and the row is loose from then until the
    checkpoint read. Rows the plan writes are held to being *there* or *gone*
    at the settled comparison. Their **contents** are not, and that is a
    limit rather than an omission: predicting a cell's read-back spelling is
    what 149 exists to avoid, and a declared value equal to its column's
    default is *omitted* from the read-back, so comparing spelled cells would
    refuse valid applies.
    **A column change that moves no reading.** 158 put every column-level
    change into the skip set, arguing that naming one too many only narrows a
    comparison. It does, and the narrowing has a price: a skipped column is a
    cell nothing compares. Nullability rewrites no stored value, and the
    read-back's omission rule turns on whether a column has a *default*, not
    on whether it accepts NULL; a deprecation is a description. Both are out
    of the set now, and a change to the default stays in it.
    Two of the three are the argument of 158 running out: "conservative" is
    the right instinct against a guard that has invented movement six times,
    and it is not free. Where the conservative reading can be shown to cost a
    real check and the aggressive one can be shown to be exact — as here, from
    the omission rule and from the plan's own statements — the exact one wins.

<a id="decision-163"></a>

163. **A loop over the baseline never visits what the plan creates.** Twice,
    on the two halves of the model, and it is 162's lesson again one turn
    later: the comparison was right and its *domain* was wrong.
    A table this plan creates has no entry in the state it is measured
    against, so the row comparison — which walks the baseline — never reached
    it. Its rows were checked only for the *planned* keys being present, so an
    undeclared row that arrived in a table one statement old (a DDL trigger,
    or another session between a staged `CREATE TABLE` and its checkpoint) was
    recorded into an `exact` snapshot and read as clean ever after. The same
    for a role: a grant that landed on one the plan had just created was
    checked by nothing, since only its existence was.
    Both domains now include what the plan creates, with the baseline such an
    object actually had: **no rows, and no grants**. That is not a
    stand-in — a table that did not exist held no rows — and every branch
    already written then does the right thing with it, which is why neither
    fix needed a new comparison.
    An `ensure` table needs no special case and gets none: its read covers the
    declared keys only, so an undeclared row is never read on either side and
    can neither be reported nor missed. The mode falls out of the scope
    instead of being tested for.

<a id="decision-165"></a>

165. **The cells a plan spells, and the difference between an empty table and
    an unspellable one.**
    **The row contents.** 162 held a planned row to its *presence* and named
    its contents as a limit, twice, on the grounds that predicting a
    read-back's spelling is what 149 exists to avoid. Half of that was right
    and half was an excuse. The unpredictable half is a cell **at its
    column's default**: the read-back omits it ([`data::cell`]), and a plan
    value that happens to equal that default lands in the same place — so
    demanding it would refuse a valid apply. The predictable half is
    everything else, and it is exact rather than merely likely: `plan --db`
    refuses a declaration the engine reads back differently (101), and the
    write itself is held to that rendering (132, 136, 137).
    So a planned row is now held to the cells the plan spells, **where the
    read-back carries them**. An omitted cell says nothing; a present one must
    match. What is still not caught is another session setting such a cell to
    exactly its column's default, which makes the read-back omit it — named
    here rather than left to be found, and the smallest limit this comparison
    has had.
    **The probe.** 164 turned "no rows to select from" into an empty relation,
    on the reading that it meant "a table this plan creates that declares
    none". It also meant a table that declares rows whose key cells no probe
    can evaluate — a default that is not a literal (117) — and that table will
    *not* be empty. Called empty, every matching child was counted an orphan
    and a foreign key the engine would have created was refused. The two are
    told apart now, and the unspellable case goes back to no answer, which is
    what every other unprobeable default gets.
    Both halves are the same mistake in opposite directions: 164 read "no
    answer" as "empty" and got a false refusal; 162 read "cannot predict all
    of it" as "cannot predict any of it" and got a missing check. Absence has
    to be classified before it is acted on — which is this file's oldest
    entry, and it keeps needing to be applied one level further in.

<a id="decision-166"></a>

166. **A touched table answers for the shape the plan leaves alone, and a
    historical path is composed rather than asked about.**
    **The shape.** 161 checked a touched table's *existence* and stopped
    there, on the reasoning that holding it to its declared shape would refuse
    valid applies — the engine's stored form is the one that compares equal on
    the next drift check (SPEC §8.2), and the declaration is not it. That
    reasoning is sound and it answers a question nobody asked. The comparison
    that matters is not declaration against read-back; it is **the recorded
    state against the read-back**, both already in the stored form, over
    everything this plan does not move. So a touched table's columns,
    constraints and indexes are compared entry by entry now, minus the ones
    the plan names — the same narrowing its rows got in 153 and its role's
    grants in 156, one level up. Nothing here predicts anything.
    What the plan's own alterations *achieved* is still not checked, and that
    is the part which would need the stored form: a retyped column is
    compared by nobody, and the column and constraint names the plan adds or
    removes are held to being present or absent instead. Third time this
    distinction has had to be drawn — 162 for rows, 165 for their cells — and
    it is the same one: predict nothing, compare two reads.
    **The path.** 155 read a revision's own `schema_dir` and then converted it
    with `relative_to`, which answers by running git *inside the path's own
    parent*. A revision that kept its declarations in `legacy/schema`, since
    removed, has no such parent — `fatal: cannot change to '.../legacy'`, and
    `plan` and `validate --since` failed outright instead of reading the old
    tree. Composed from the project root's own prefix now, which is the one
    directory that is always there. The first fix asked the working tree about
    a path that only history has; the whole point of `paths_at` is that those
    are different.

<a id="decision-167"></a>

167. **Three refinements of 166, and one of them is a gate that should never
    have been there.**
    **By definition, not by name.** The constraint and index comparison asked
    whether each name was on both sides. A constraint dropped and recreated
    under the same name with a different body is on both sides, and the test
    called that unchanged. Compared by value now — which predicts nothing,
    since both values come from a read-back, exactly as the columns beside
    them already did.
    **At every read, not the last one.** The shape comparison was gated on
    `Settled::Whole` out of caution, and the caution was misplaced twice over.
    It compares two read-backs over what the plan does not move, so it needs
    no part of the plan to have run — and each checkpoint's read becomes
    `previous`, so a change that landed before an earlier checkpoint was baked
    into the baseline of every comparison after it. The final `Whole` read
    then measured the contaminated shape against itself. `Settled` is for the
    checks that ask what the plan *achieved*; it was never for the ones that
    ask what moved.
    **`..` is resolved, not dropped.** 166 composed a historical path from the
    project's own prefix and kept only `Normal` components, so a project in a
    subdirectory whose old revision said `schema_dir: ../shared/schema` got
    `<project>/shared/schema` — a path the repository does not have, read as an
    empty baseline, every object new. Resolved against the prefix now, with a
    path that reaches past the repository root, or an absolute one, refused by
    name rather than silently turned into something else.
    The middle one is worth keeping in view: **a guard added "to be safe" cost
    a check and created a way for one contaminated read to poison every read
    after it.** Caution about a comparison is not free, and after eight rounds
    of this guard being wrong in both directions the question to ask of every
    condition on it is which of the two it is protecting against.

<a id="decision-168"></a>

168. **What the plan does to a table's parts is checked, the skip set knows
    which namespace it is in, and a failed read does not unfind what was
    already found.**
    **The parts.** 166 excluded the columns and constraints this plan moves
    from the shape comparison, which is right, and left nothing else saying
    what became of them — `tables_after` answers for the table, not its
    contents. So a column added and dropped again before the checkpoint read
    was recorded as the plan's own result. `columns_after` and the `Presence`
    on `PartChange` name the outcome now, and it is existence only, for the
    reason 166 gives about shape: what a column *is* comes back in the
    engine's spelling and holding it to the declaration would refuse valid
    applies; whether it is there has no such ambiguity.
    This is 160's lesson for the third time — an exemption is only correct
    where something else does the checking — and it is worth saying plainly
    that the pattern is now known: **every time this guard excludes something,
    the next question is what checks it instead.**
    **The namespace.** Indexes and constraints are separate namespaces to SQL
    Server: a table may hold an index `x` and a check `x` at once. The skip
    set was keyed by the bare name, so planning a change to either exempted
    both from every comparison. `Part` travels with the name now.
    **The read.** `status` assigned `state` and `detail` directly on the two
    row-read failure paths, which overwrote an unexpressible permission the
    introspection above had already established. It was known independently of
    that read, and a read that fails does not unfind it. Both go through
    `record_unreachable`, like every other outcome on that path. Swept: the
    only remaining direct assignments are inside the recorders themselves and
    on a row that has just been built, where there is nothing to preserve.

<a id="decision-169"></a>

169. **A postcondition is keyed by what it is about, not collected per change.**
    A constraint or an index whose *definition* changes is a drop and an add
    under one table, kind and name — `diff_constraints` has no `ALTER` to emit
    for either, so `by_name!` pushes both. 168 gave those parts a `Presence`
    each and held it in a `Vec`, which meant the final read-back satisfied the
    add and then necessarily failed the drop's `Absent`: a transactional apply
    rolled back the replacement it had just installed correctly, and a staged
    one stopped. Every redefinition of a unique, a foreign key, a check or an
    index was refused.
    This is 161 one field over, and one entry after it: modules were collapsed
    by name for exactly this reason, and the parts beside them were not. The
    columns already were, by being a `BTreeMap<ColumnRef, _>` — which is the
    tell. **A postcondition collection keyed by identity gets the collapsing
    for free; one keyed by nothing has to remember to.** The plan is in
    `order_key` order, which puts the drops first, so the last word on a
    `(table, part, name)` is the net one.
    Swept: the guard now holds five outcome collections — tables, roles,
    columns, parts and modules — and every one of them is a map keyed by the
    identity it speaks about. Rows and grants need no collapsing and it is
    worth recording why, so the next reader does not add it: the row differ
    branches on presence and emits at most one change per key, and `diff_roles`
    builds the granted and revoked permission sets by `difference` in both
    directions, so they are disjoint and the guard's "held, less revoked, plus
    granted" is already the net.

<a id="decision-170"></a>

170. **Two questions that shared one answer, one question asked a row too
    late, and one hazard that turned out to be unrepresentable.**
    **The columns.** `Change::columns` answers "whose *reading* did this
    move", for the caller comparing a table's rows across an apply; 162
    narrowed it by dropping nullability and deprecation, correctly, because
    neither rewrites a cell. 166 then reused that same set to excuse the
    plan's own edits from the *shape* comparison — a different question with a
    different answer. The catalog reads `is_nullable` back, so the shape
    comparison saw the plan's own `ALTER COLUMN ... NOT NULL` as somebody
    else's work and **every nullability-only plan was refused**.
    `columns_redefined` is the second question now. Deprecation is in neither
    set, and that is not an oversight: it emits no statement at all and the
    catalog reads back neither it nor the description, so it can move nothing
    in a read-back — excusing its column would drop a real comparison to buy
    nothing. This is CLAUDE.md's "a guard whose reason has gone is a filter
    nobody re-reads", in the form where the *reason* moved rather than went:
    when a set acquires a second caller, the question to ask is whether both
    callers are asking it the same thing.
    **The probe.** `rows_after` returns the rows a table will hold, and 165
    taught it that a row whose key cells no probe can spell is not an empty
    table — no answer is the honest one. But it asked that question after
    returning whatever branches it *had* built, so it only fired when *every*
    branch fell away. One unspellable row beside one spellable one produced a
    relation holding just the second: a subset presented as the whole. Which
    way it lies depends only on which side of the constraint it is — on the
    parent side a child matching the missing row reads as an orphan and a
    valid foreign key is refused; on the child side an orphan hidden in the
    missing row is not counted, the probe reports zero, and under
    `apply --staged` the table and row statements commit before
    `ADD FOREIGN KEY` fails. The check is hoisted above the branches.
    **The one that was not there.** A review also reported that a table
    replaced under its own name — `DropTable` plus `CreateTable` for one name,
    with a new uid — would have the guard compare two unrelated tables with an
    empty skip set. It would; the plan cannot exist. `resolve` binds a
    declared name to the uid that name already has, so a drop intent for a
    still-declared name is `UnusedIntent`; a rename onto an occupied name is
    reported as a target-collision blocker before it can consume its source.
    Rather than add a case for replacing a still-declared table, the rule it depends on is now
    pinned by a test that names the guard, so if identity ever stops working
    that way the guard is what to revisit. **A hazard made unrepresentable
    still needs the invariant written down** — otherwise the next reader adds
    the case, or removes the rule.

<a id="decision-171"></a>

171. **A probe may only name what the catalog holds now — and a column this
    plan adds is not that.**
    Found by sweeping 170's shape rather than reported: `rows_after` had just
    been taught that a relation missing a row is not that table's contents,
    and the same function was building the stored branch out of
    `alias.[column]` for a column the plan had yet to add. `AsStored` exists
    to translate a plan's names into the catalog's, and `AsStored::column`
    falls back to the declared name when it knows no other — which is right
    for a rename and wrong for an addition. Measured: the probe fails with
    `Msg 207, Invalid column name`. A probe that throws is reported as
    unchecked and the apply proceeds (124), so the effect is the silence, not
    a failure.
    It was three probes, not one: the foreign-key relation, `AddUnique`'s
    duplicate probe and `SetPrimaryKey`'s null and duplicate probes. And the
    skipped check is precisely the one worth having — a key over a column that
    has just arrived, where every existing row holds the same value in it, is
    the case that *fails*.
    What those rows will hold needs no asking, and the rule is an engine fact:
    **SQL Server backfills only a NOT NULL column.** Measured on 2025 —
    `ADD col NULL DEFAULT 'zz'` leaves every existing row NULL, while
    `ADD col NOT NULL DEFAULT 'yy'` writes `yy` into all of them, which is
    also why NOT NULL is the only kind whose value source the engine insists
    on (`has_required_add_value_source`). So `Added` is three cases: `Null`,
    `Backfilled(constant)`, and `Unspellable` for an identity or a default
    that is not a constant — the same three-way answer an unprobeable default
    gets everywhere else (117).
    Substitution is not uniformly literal, which is the part only the engine
    could say. A constant is fine in a `SELECT` list and in `WHERE x IS NULL`,
    but `GROUP BY NULL` is `Msg 164, Each GROUP BY expression must contain at
    least one column that is not an outer reference`. A column every row
    agrees on groups nothing, so it leaves the `GROUP BY` list altogether —
    grouping by `(a, k)` where every row shares `k` is grouping by `(a)` — and
    an empty list means one group holding every row, which is
    `CASE WHEN COUNT(*) > 1 THEN COUNT(*) ELSE 0 END`.
    The live test is the point of this entry. Every claim above is a claim
    about the engine, and a unit test can only confirm that the SQL says what
    I think it says — which it did, while the engine refused it.

<a id="decision-173"></a>

173. **An exclusion the size of its reason: per field, not per column — and
    "narrow" includes NOT NULL.**
    **The column.** 166 made a touched table's shape comparable and excused
    the columns the plan moves; 170 gave that exclusion its own question. Both
    excused the whole `Column`. The reason is smaller than that: only the
    engine's stored form can say what a *retyped* column became, which is why
    the type is excused at all — but that column's default, nullability,
    identity and description still came back from two reads, like everything
    else on the table. So a default another session added beside the plan's
    own `ALTER COLUMN` was recorded as this plan's result, and `verify`
    reported clean ever after. `ColumnField` makes the exclusion field-sized.
    This is the third form of one lesson, and worth stating as the general
    rule: **an exclusion is correct only where something else does the
    checking, and it must be no wider than the thing that is unknowable.** 160
    found the first, 168 the second ("every time this guard excludes
    something, the next question is what checks it instead"), and this one
    says the exclusion's *shape* is part of the question, not only its
    existence.
    Two things fell out of asking which fields actually move. A type change
    folds a nullability change into itself (§12), so it excuses the
    nullability only where `from_nullable != to_nullable` — a restatement that
    changes nothing leaves a value two reads still agree on. And measured on
    the engine: `ALTER COLUMN` leaves the default constraint's stored
    definition untouched, so a retyped column still answers for its default.
    Identity and description are excused by nothing at all, because no change
    in this model moves either; the whole-column exclusion had been hiding
    both.
    **The contraction.** `change.expand-contract` counted a drop and a
    narrowing type change, and its own description says "add and drop **or
    narrow**". A column that stops accepting NULL accepts less than it did —
    `intrinsic_risks` calls it "the same data hazard as tightening an existing
    nullable column" — and it was neither half. Two spellings were missing:
    `AlterColumnNullability` to NOT NULL, and the type change that folds one
    in, which then carries `NotNull` rather than `Narrowing`. A project
    raising the rule to `error` could still ship exactly the plan it forbids.
    Keyed on the change and not on `RiskClass::NotNull`, deliberately: a NOT
    NULL column *addition* with no value source carries that risk too
    (SPEC §7.1), and it is an add. Asking the risk would make one added column
    both sides of the pattern and fire the rule on it alone — which is why the
    named arms in that match are worth the length they cost.

<a id="decision-174"></a>

174. **One read for the staged baseline, and a probe over the rows its own
    statement will meet.**
    **The read.** [`baseline_state`] already carried the rule in its own doc —
    "one read and two projections, never two reads: two reads would ask the
    engine the same thing twice and could get two answers, which is the very
    thing the comparison exists to detect" — and the staged path took two.
    Between them ran the preflight probes and, on a resume, the role checks.
    Anything another session changed in that window was already in the second
    read, so it became the baseline every later checkpoint was measured
    against: never reported, and finally written down by the closing ordinary
    snapshot as this plan's own result, which is the state `verify` compares
    against ever after.
    A staged apply needs a third difference the transactional one does not: a
    checkpoint watches every module the plan *names*, including ones it has
    yet to create (164), while the checksum must be taken over exactly the
    managed set the plan was pinned to or no plan would validate at all. So
    `staged_baseline` takes two *cuts* of one read rather than one cut of two.
    `pull` and `cut` were split out for it, and the two branches now hand the
    baseline back beside the statement to start at, so there is no way to
    reach the loop with a baseline from some other read.
    Note what the refactor nearly dropped: each of the two reads refused
    `managed_limitations` over its own module set, and the wider one is what
    catches a module this plan is about to write that the catalog cannot read
    back (491edd9). One read refuses over the union, which is the same thing —
    and a `debug_assert` records that the union is the watched set.
    **The probe.** `order_key` runs every row change (11, 12) before every
    constraint a plan adds (13), and `AddCheck`'s probe counted the rows
    standing now. A plan that deletes its own violations and then tightens was
    refused for violations that will be gone; a plan that writes violating
    rows was told there were none. The ordering is what draws the boundary,
    and it is worth stating: **only a probe whose statement sorts after the
    row changes has this problem.** `AlterColumnType`, `AlterColumnNullability`
    and `AddColumn` all sort before them (8-10), so reading the current table
    is exactly right for those. At 13 with `AddCheck` sit `AddUnique` and
    `SetPrimaryKey`, which have it too.
    The check's own fix cannot be the foreign key's. `rows_after` builds the
    rows a plan will leave *for a named column list*, because a foreign key's
    columns are the constraint; a check is an arbitrary predicate over columns
    the plan does not carry, and the expression is deliberately never
    rewritten. So: minus the rows it deletes, which is exact — and no answer
    at all where it inserts or updates, which is what an unspellable row gets
    everywhere else (117, 165, 171).

<a id="decision-179"></a>

179. **The read-back omitting a NULL excuses its absence, and nothing else.**
    `Change::row` dropped every cell the plan writes as an explicit NULL from
    the expectation, because a NULL in a column with no default is omitted
    from the read-back (`canonical` returns `Ok(None)` and the cell never
    reaches `cells`). True — and it justifies not *demanding* the cell, which
    the caller already handles: it skips a column the read-back does not
    carry. Dropping the expectation instead threw away the other half. A
    session that wrote a value into that cell between the DML and the
    checkpoint read left it *present*, and nothing looked; the broad row
    comparison skips a key the plan names, so that was the only check there
    was. Keeping the NULL in `RowAfter::Holding` costs no false refusal and
    catches it, in both shapes — a column with no default omits the cell, and
    one *with* a default reads the NULL back explicitly (`Ok(Some(Null))`),
    where the comparison now matches it outright.
    A cell set to `DEFAULT` stays out, and it is worth saying why it is not
    the same case: its value is omitted only where the engine *confirmed* it
    at the default, while one the engine could not evaluate (`NEWID()`) comes
    back carrying its value. Presence there disproves nothing, and demanding a
    value this change cannot name would refuse a valid apply (117, 165).

<a id="decision-181"></a>

181. **A table this plan creates answers for its shape, by name.** 163 gave a
    created table a synthetic baseline of *no rows*, so an undeclared row that
    arrived in one was caught. Its shape had no such baseline: the comparison
    needs a `before` entry and a created table has none, and `CreateTable`
    names no column and no part of its own, so `columns_after` and
    `constraints` answered for nothing either. Between the two, the only thing
    checked about a table this plan had just created was that it existed. A
    DDL trigger, or another session between a staged `CREATE TABLE` and its
    checkpoint, could add a column or an index to it and have that written
    into the checkpoint as this plan's own result — after which `verify`
    reported clean for good.
    **By name, never by value**, and that is the whole reason this is possible
    at all. What a created column *is* comes back in the engine's spelling —
    which is why 166 left a touched table's shape alone until it had two reads
    to compare, and why a created table has never been held to its
    declaration. A *name* has no such ambiguity: the plan declared these
    columns and these parts, and a name that is not among them was put there
    by somebody else. Measured beforehand, because the engine adds names of
    its own where it can: the index query already excludes
    `is_primary_key = 1` and `is_unique_constraint = 1`, so the indexes a
    primary key and a unique constraint create do not come back as indexes and
    cannot read as unplanned.
    The missing direction is gated on `Settled::Whole` and the extra one is
    not, for a reason the two do not share: a foreign key is split out of the
    `CREATE` into a change of its own, so at a checkpoint it may legitimately
    not be there yet — while a column nobody declared is somebody else's work
    whenever it appears.

<a id="decision-182"></a>

182. **A created table's `CREATE` payload is not everything it will hold.**
    181 compared a created table's component names against
    `CreateTable.table`, and that payload has had its foreign keys taken out
    of it: `diff_partial` does `std::mem::take(&mut table.foreign_keys)` and
    emits an `AddForeignKey` for each, because they sort after every create —
    a new table's key may reference another new table. So the expectation read
    off the payload was empty, and the key the plan itself adds came back as
    movement: **every created table with a foreign key refused**, one commit
    after the check was added.
    The expectation is the payload plus what the plan's own part changes add.
    Keyed by `Part`, so a future split of a unique, a check or an index needs
    no second fix; the columns are left to the payload, and that is not an
    oversight — the differ splits only foreign keys and rows out of a
    `CREATE`, and rows are not shape.
    **The real finding is in the test suite.** Nothing in the live CLI flow
    ever applied a plan that *creates* a table with a foreign key — the word
    `references` did not appear in `flow.rs` at all — which is why 181 shipped
    with the mistake and why 40 live tests stayed green over it. The check I
    reported as retiring the false-refusal risk could not have. A live test
    applies one now, over two tables the same plan creates so the split is
    real, and it fails against 181's code. **A guard that has no live plan
    exercising the shape it guards is not covered by the suite being green.**

<a id="decision-183"></a>

183. **A part is not just a name, where the declaration says what it is.**
    181 compared a created table's components by name, on the argument that
    what they *are* comes back in the engine's spelling. That argument is
    right about two fields and wrong about the rest: a primary key put back on
    different columns, or under a different declared name, is `Some` on both
    sides and a presence check accepts it. So is a unique constraint moved to
    another column under its own name.
    The line is which fields the engine renders for itself. A **check** is
    nothing but an expression and SQL Server rewrites it — 167's problem — and
    an **index's filter** is one too; those two stay with the name comparison.
    Everything else is structure the declaration states outright: a unique
    constraint's columns, an index's columns, includes and uniqueness, a
    primary key's columns, and its name **where the declaration gives one** —
    `name: None` leaves the naming to the database, and `PK__t__3213E83F` is
    not movement.
    Verified against the engine rather than argued: the live apply of a
    created table now carries a named primary key, a unique constraint and an
    index with an `INCLUDE`, and it passes — so the read-back really does
    match the declaration in every field this compares. That test proves the
    absence of a false refusal; the unit test proves the detection. Neither
    proves the other, and after 182 it is worth writing down that they are two
    different claims.

<a id="decision-184"></a>

184. **The last of the created table's parts: a foreign key's definition.**
    182 restored the foreign keys the differ takes out of a `CREATE`'s payload
    — but only their *names*, because that entry was about the false refusal.
    183 then gave every other part a value comparison and left this one where
    182 had put it, so a key replaced under the planned name, pointing at
    different columns or carrying a referential action nobody approved, was
    accepted and recorded.
    Nothing about it is the engine's to render — the child columns, the parent
    and its columns, and the two actions are all structure — so all of it is
    compared. Its definition comes off the `AddForeignKey` change rather than
    the payload, which is the only reason it needed a collection of its own.
    Measured, not assumed: the live created-table apply now declares
    `on_delete: cascade` on one of its keys, so the comparison runs against a
    non-default action that the catalog has to read back faithfully, and it
    passes.
    Three entries to finish one guard is worth noting for what it says about
    the shape rather than the bug: **each was a smaller version of the same
    question — what does this plan promise about the object it creates — and
    each answered it for one more field.** The remaining two, a check's
    expression and an index's filter, are answered by nothing here on purpose,
    because SQL Server rewrites them (167).

<a id="decision-185"></a>

185. **A created column's stable fields, and the measurement that decided
    which ones they are.** 181 compared a created table's columns by name
    alone, on the argument that what a column *is* comes back in the engine's
    spelling. Two P1s later that argument has been split properly: the
    spelling problem is real for exactly two fields, and everything else was
    being excused for nothing.
    Compared now: **nullability**, **identity**, and **whether the column has
    a default at all** — the default's *text* is the engine's, `0` comes back
    `((0))`. And for an index, **whether it has a filter**: the predicate's
    text is rewritten like a check's, but its presence decides which rows the
    index covers and is not the engine's to change.
    **The type is not compared, and this is the entry's real content.** I
    tried it, because the reviewer named it and my own reason for excluding it
    was vague. It passed every test — including a live apply declaring
    `decimal(18,2)`, `char(3)`, `datetime2(3)`, `nvarchar(max)`,
    `varbinary(16)`, `bit` and `int` — and then failed the moment that test
    grew a column declared as bare `decimal`. Measured on the engine: SQL
    Server fills in a type's defaulted arguments, so `decimal` is stored
    `decimal(18,0)`, `char` as `char(1)`, `float` as `float(53)` and
    `nvarchar` as `nvarchar(1)`. Comparing the declared type against the
    catalog's refuses an apply that is exactly right. Those four columns stay
    in the live test so that the next person to think this is safe finds out
    in one run.
    The general form is worth keeping: **"the engine renders this" is not one
    property of a value, it is a property of each field**, and the way to find
    out which is to compare and see what the engine refuses.

<a id="decision-186"></a>

186. **A created column's type is compared, normalized.** 185 concluded the
    type could not be compared at all, on a measurement: SQL Server fills in a
    type's defaulted arguments, so a declared `decimal` is stored
    `decimal(18,0)`. The measurement was right and the conclusion was one step
    short — `Dialect::normalize_type` expands *exactly* those same arguments,
    which is what it is for. Normalized on both sides, a bare `decimal` and a
    stored `decimal(18,0)` are one type and `int` becoming `bigint` is not.
    So the guard takes a dialect now. It had none, which is why the question
    looked settled: the reach of a comparison was being decided by what was in
    scope. A type the dialect cannot normalize gets no answer rather than a
    wrong one, like every other unspellable thing here.
    The live created-table test keeps its bare `decimal`, `char`, `float` and
    `nvarchar` columns — they were added in 185 to prove the comparison
    impossible and now prove it correct, which is the better job for them.

<a id="decision-189"></a>

189. **A planned column or part is held to what the plan gives it, not to
    being there.** 168 gave the parts and columns a plan moves a presence
    check, because the shape comparison excludes exactly those and nothing
    else said what became of them. Presence was the wrong size for the gap
    (173): the exclusion is of a *definition*, so a column another session
    retyped after the plan's own `ALTER`, or a constraint it dropped and
    recreated under the plan's name with other columns, was there — and was
    recorded as the plan's result. The created-table block of 181–186 had
    meanwhile learned to compare the same fields by value; the columns and
    parts of an existing table were the second instance of the shape.
    Each column change now promises a value for each field it excludes
    (`columns_promised`, the mirror of `columns_redefined`, with a test that
    holds the two together), and each part change carries the definition it
    adds — `PartAfter::Standing(PartDefinition)`, so a part cannot be checked
    for presence without the checker holding what it was meant to be. The
    comparison is the one the created-table block already makes: the
    normalized type, the nullability, the identity and the default's presence
    for a column; the columns for a unique, all of a foreign key, the
    structure and the filter's presence for an index, the columns and the
    declared name for a primary key. A check has nothing but an expression
    the engine rewrites, and keeps its name check (183).
    The other half is the `Whole` exclusion itself. "The column is on one side
    only" is true of exactly one read — the one spanning the statement that
    adds or renames it. On every later read of a staged run the column is on
    both sides, a read-back each, and excusing it by name left it exempt for
    the rest of the run. A renamed column is now followed from its old name
    to its new one across that read, and an added or renamed column is
    compared like any other wherever it is on both sides.
    Proved against the engine both ways: a live plan adds a column with a
    bare `decimal` and a default, retypes, loosens, defaults, replaces the
    key with an unnamed one, and adds a unique, an index and a foreign key
    to a table already there, and applies — before it, no live plan had added
    any of those to an existing table at all (182).

<a id="decision-190"></a>

190. **A refusal names the remedy of the read that found the change.** A
    staged run compares each read with the one before it and refuses on
    movement (159). The message said the same thing at every read: "the
    checkpoint holds the database as it stands, this change included —
    resuming accepts it." That is true at a checkpoint, whose read *is* what
    the checkpoint records. It is false at the closing read: that read comes
    after the last checkpoint was written and nothing records it, so a
    `--resume` measures the live database against a checkpoint that does not
    hold the change and refuses it as moved — the very remedy the message
    named cannot work. `staged_movement` now takes `StagedRead::Checkpoint`
    or `StagedRead::Closing` and says, at the close, that no checkpoint holds
    the change and a resume will refuse: undo it and resume, or baseline and
    plan from there.
    Measured: the live staged test makes a hand change after the checkpoint
    and the resume refuses it with "has moved since the checkpoint"; undone,
    the same resume accepts the checkpointed change and closes. The closing
    window itself cannot be hit by a test — the only statement in it is the
    ledger insert, whose `OUTPUT` clause forbids a trigger on the table — so
    the message is pinned by a unit test and the resume behaviour by the live
    one.
    The same message carried a second wrong remedy, older: the guard's own
    refusal ended "nothing has been applied — the transaction was rolled back;
    then apply again", and every staged refusal wrapped it, one line above
    "nothing was rolled back". The guard now states the finding and the
    reason and no remedy; the transactional caller and the two staged reads
    each append their own. A shared function does not know what its caller
    can do about what it found.

<a id="decision-191"></a>

191. **A cell the plan leaves to its default is held to being at it, at the
    closing read.** `RowAfter::Holding` carried only the cells the plan
    *spells*; a `DEFAULT` cell was dropped because the plan cannot name the
    value the engine will put there, and a read-back omits a cell at its
    default, so there seemed to be nothing to compare (165). Dropping it also
    dropped the other half: a value another session wrote into that cell
    between a staged `UPDATE` and its checkpoint read was present in the
    read-back and compared with nothing (the same shape as 179, for NULL).
    The cell stays, as `CellAfter::AtDefault`, and the guard holds it to
    *being omitted* — under two conditions that are the whole of what makes
    "omitted" mean "at the default". First, the read has to be the closing
    one: it is spelled against no recorded row, so a cell the engine confirmed
    at its default is omitted and one that is there is not at it. A checkpoint
    read is spelled against the checkpoint before it, and keeps an at-default
    cell explicit wherever that checkpoint spelled it, so it can say nothing;
    `Settled::Closing` names the difference. Second, the column's default has
    to be one the engine is asked to confirm — a literal, on a type with `=`.
    A `NEWID()` cell comes back with its value on every read, and holding it
    to omission would refuse every plan that touches such a row. The row
    reader already draws exactly that line to build its query; the guard asks
    the dialect the same question (`Dialect::reads_back_at_default`, one
    function behind both), because two spellings of the line would drift.
    Measured: a live plan sets a `nvarchar` cell with a literal default to
    `DEFAULT` beside a `uniqueidentifier` left to `NEWID()` and applies clean.
    Before it no live plan had set a cell to `DEFAULT` at all.

<a id="decision-280"></a>

280. **The apply guard keys a column's promises by field, and the last one
    wins.** 271 splits a retyped column's default into two changes — the old
    default out, the type changed, the new one in — and the apply guard
    collects what a plan promises about each column field, holding the closing
    read to every entry. Two changes about one field meant two promises about
    it, `Default(false)` and `Default(true)`, and no read satisfies both:
    measured through the CLI, the statements applied and the guard then called
    its own result movement —

    ```text
    error: `…/pbps_cli_retypedefault` moved while this plan was running, and
    not because of it:
      dbo.t column `n` does not have the default this plan gives it
    ```

    — and rolled the transaction back, so the migration could not be applied at
    all.

    This is DECISIONS 169 one field along: there, a constraint redefined under
    one name promised `Absent` from its drop and `Present` from its add, and the
    fix was to key the parts by name and keep the last word. The column fields
    were a `Vec` only because, until 271, no plan said two things about one
    field. They are keyed by `(column, field)` now, and the plan is in
    `order_key` order, so the last promise about a field is the net one.

    The pairing of a promise to its field lives on `ColumnPromise::field` in
    the model rather than at the guard: the caller that must key them is not the
    place to decide what each promise is about, and a second caller would have
    spelled it again.

<a id="decision-418"></a>

418. **The apply's read-back on PostgreSQL runs inside the apply transaction
    under a savepoint, and the command says which kind of read it wants.** 147
    puts the read-back and the ledger record inside the transaction that
    built what they record, and 253 makes the pull refuse to run inside a
    caller's transaction. Both are right, and together they refused every
    `bootstrap` and `apply` on PostgreSQL through the binary — the first
    end-to-end run through the seam of 417 ended in `this connection already
    has an open transaction, and a pull cannot run inside one`. SQL Server
    never asked the question: its catalog reads the same inside and outside
    a transaction, so the CLI had never had to say.

    The resolution is two entry points, not a flag on the pull, and a `Read`
    the command names at every catalog read: `Snapshot`, the pull of 250,
    which takes its own `REPEATABLE READ READ ONLY` transaction and keeps
    refusing inside anybody else's; and `InsideOwnTransaction`, which
    *requires* an open transaction and reads under a savepoint. They answer
    different questions — "what does the database look like" against "what
    did this transaction build" — and 253's point stands: the second is not
    an accommodation of the first, and a caller that asks it outside a
    transaction is refused by name, because "nothing uncommitted to see" is
    the first question's answer and not this one's. The CLI passes
    `InsideOwnTransaction` at exactly two sites, the read-backs of
    `bootstrap` and `apply`, and `Snapshot` everywhere else, including the
    baseline read the apply takes *before* its transaction opens.

    Measured on 18.6: the savepoint carries `SET LOCAL transaction_read_only
    = on`, and a `CREATE TABLE` under it fails with SQLSTATE 25006; after
    `ROLLBACK TO SAVEPOINT` the caller's transaction is writable again, its
    `search_path` is what the caller set, `transaction_read_only` is `off`,
    and `txid_current_if_assigned()` is still non-null — the read left
    nothing behind and ended nothing. The canonical settings 250 and 254 pin
    are `set_config(…, is_local)` and go back with the savepoint, which is why
    the savepoint is rolled back on the success path too: a read has nothing
    to keep and everything it set has to go. The read sees the transaction's
    own uncommitted `CREATE TABLE` and the row it inserted, which is the
    whole reason it exists. Reverting the CLI's two `InsideOwnTransaction`
    sites to `Snapshot` brings the original refusal back in both flow tests.

<a id="dec-319-1"></a>

**DEC-319.1. A PostgreSQL plan pins every unmanaged routine not held only by
superusers, under the environment's key, and `apply` refuses a changed pin before its
probes, before its DDL and before it commits (#319).** The drift check
(SPEC §7.6) covers the managed set, and SPEC §8.2 leaves everything else out of
the comparison. It says nothing about the code a plan runs. A CHECK the plan adds
can call `ext.helper(x)`, which the plan does not manage. The helper's owner can
replace it after approval, and the deployer runs the new body twice: once in a
pre-flight probe, and again in the DDL that validates the constraint. #805 made
the probe read-only (DECISIONS 537), so a write from the probe no longer
persists. The DDL runs inside the apply transaction, though, and whatever it
writes commits with the approved changes.

*Why not the obvious fixes.*
- *Lock the routines.* A deployer that is not a superuser cannot: `SELECT …
  FROM pg_proc … FOR SHARE` is `permission denied for table pg_proc`, measured
  on 18.6 for this entry and earlier for module rebuilds (DECISIONS 420). The
  apply can only detect a replacement, not prevent one.
- *Compare the text a plan saw.* A plan file that carries an external routine's
  body, or a bare SHA-256 of it, publishes a guessing oracle for any literal in
  that body. DEC-952.1 answers exactly this: the fingerprint is an HMAC under the
  environment's key.
- *Pin only what the plan can reach.* The first drafts of this entry did that.
  They started from the plan's text and followed calls, triggers, foreign-key
  actions and stored expressions. Each review round of PR #985 found another
  surface through which the engine runs a routine that no statement names:
  - a cascade's target table;
  - a table a trigger body writes;
  - a domain's default;
  - a row-security policy;
  - an `INSTEAD OF` trigger, or a view rewritten to its base table.

  The list does not end there. Operators, casts, a type's I/O functions and
  names built at run time lie on the same road. Every entry on it is a
  `pg_proc` row, though. Pinning the rows, rather than the paths to them, ends
  the enumeration. This is the lesson of DEC-952.1 (#880) in another place: stop
  re-deriving what the engine will do, and pin what it does it with.
- *Resolve bindings as the engine does.* A declaration the plan has not created
  yet has no bindings to read, and a PL/pgSQL body binds when it runs. Engine
  resolution belongs to the resolver (SPEC §9.3.2, #614).

*What is pinned.* Every routine (`pg_proc` row) that meets all three
conditions:
- it is not in the plan's managed set;
- it does not live in a temporary schema. The engine answers this with
  `pg_is_other_temp_schema(pronamespace)` and `pg_my_temp_schema()`, so no
  schema is excluded by name. The deployment session cannot resolve another
  session's `pg_temp_N` routine, and the engine drops that routine when its
  session ends, so a plan made while one existed would refuse after ordinary
  cleanup. pbps creates no temporary routine of its own;
- it is not held only by superusers. It is held only by superusers when its
  owner is a superuser and every role that is a member of the owner, by any
  path and with any grant options (`pg_has_role(role, owner, 'MEMBER')`), is
  a superuser too. Every other routine is pinned, whatever its owner can log
  in to, create or be granted.

  The test deliberately asks less than "who can replace this routine today".
  Two review rounds of PR #985 narrowed it that way. The first counted only
  roles with the owner's rights through `USAGE` or `SET`. The second counted
  only actors in DEC-862.1's sense, meaning login roles and roles with a
  session. The next round found three holes:
  - `CREATE OR REPLACE` also needs `CREATE` on the schema;
  - a backend that ran `SET ROLE` to the owner keeps that role after its
    membership is revoked, while `pg_stat_activity` still names its login role;
  - the answer changes the moment a grant does.

  Each narrowing re-derives the engine's authorization, the second
  implementation DECISIONS 521 and DEC-952.1 warn against, and each can only
  drop a routine that should be pinned. The broad rule's error runs the other
  way. A routine that no one could in fact replace is pinned anyway, and the
  cost is that the environment needs a fingerprint key, which DEC-952.1
  already asks every environment to have. The one exclusion that stays is
  superuser-only ownership. Nothing pbps checks restrains a superuser, and
  measured on 18.6, `MEMBER` counts even `INHERIT FALSE, SET FALSE` grants,
  so no member that could act slips through it. A session that assumed a
  superuser role while it was a member, and kept it after the revoke, is a
  superuser session.

No other schema is exempt. The built-in routines in `pg_catalog` and
`information_schema` belong to the bootstrap superuser and fall out of the set
by the second condition. A routine that an administrator created or re-owned
there, where a plain role can replace it, stays in.

The last condition is the one that keeps the set small. Only the owner, a
member of the owner's role, or a superuser can replace or re-own a routine, and
nothing pbps checks restrains a superuser. Membership counts even into a
superuser's role. A plain role granted `postgres` replaced a `postgres`-owned
function with `CREATE OR REPLACE`, measured on 18.6, while `rolsuper` stayed
false for it. Extension members are included on
the same terms. A trusted extension that a non-superuser installs still creates
its routines owned by the bootstrap superuser: pgcrypto's 37, installed by a
plain role with `CREATE` on the database, measured on 18.6. Owning the
member routines is not the only way to change them, though. The extension's
owner, here the plain role, can run `ALTER EXTENSION … UPDATE`, whose trusted
script replaces member routines and leaves their owner alone, or it can drop
the extension and create it at another version. So an extension member is also
in the set when its extension is not held only by superusers, by the same
test applied to the extension's owner. Its pin input then carries the extension's OID and
`extversion` beside the routine. A routine that changes owner,
or whose owner's membership changes, can enter or leave the set, and that is a
change like any other.

*What a pin holds.* One entry per schema, keyed by the schema's OID. Each is
an HMAC under the environment's key (DEC-952.1), with rule
`pbps/external-routine-pin/v1` and the namespace OID as component. The input
is the canonical list of the schema's in-scope routines, in OID order. (Since
DEC-2333.1 each routine has its own entry; see the amendment below.) Each
routine contributes:
- its OID and its **whole `pg_proc` row**, read with `to_jsonb` minus `oid`
  and minus `proacl`. That covers the body, volatility, `proparallel`,
  strictness, `SECURITY DEFINER`, `proconfig`, cost and the owner. The column
  list is not chosen property by property, because a property left off a
  hand-picked list is a replacement the pin cannot see. An aggregate that
  changes only `PARALLEL` differs only in `proparallel`, which no
  `pg_aggregate` column holds. A column a later PostgreSQL release adds joins
  the input without a code change. A plan and an apply on different server
  versions refuse before any comparison, because the release is recorded
  beside the pins;
- its `proacl` as `aclexplode` rows of grantor OID, grantee OID, privilege and
  grant option;
- for an aggregate, its **whole `pg_aggregate` row** too;
- for a member of an extension a non-superuser controls, the extension's OID
  and `extversion`.

Every reference in the input is an OID and never a name. Every `reg*` column is
cast to `oid`: the `regproc` ones (`prosupport`, the `pg_aggregate` support
functions) and the `regoperator` sort operator `aggsortop`. `to_jsonb`
renders them as names, and an operator's name carries its operand types'
names. A name is what an approved plan
legitimately changes. Measured on 18.6: a routine taking a table's row type
kept a byte-identical row, less `proacl`, while the plan-shaped `ALTER TABLE …
RENAME` and `ALTER ROLE … RENAME` ran. Its `pg_get_function_identity_arguments`
went from `t1` to `t2`, and its `proacl` text changed with the grantee's name.
Pinning names would make the closing check blame an approved rename on an
external change. The engine binds these references by OID, so the OID is also
the faithful input. A routine re-pointed to a different object differs, and a
renamed object does not. Nothing is deparsed: `pg_get_functiondef` renders
what the row already holds, and it refuses an aggregate (SQLSTATE 42809).

The deployer can read all of these for another role's routine, even one whose
`EXECUTE` is revoked from it (measured on 18.6). The saved plan records
each namespace OID with its name at plan time (for messages only), its digest
and its routine count, plus the key identifier, in a new plan version. The plan checksum covers them as it covers the rest of the
file. One entry per schema keeps a plan small when an extension brings hundreds
of routines. It still lets a refusal say where the change is.

*When the plan has no key.* `plan` refuses a database-origin plan whose pin set
is not empty when its environment has no fingerprint key. The remedy names
`pbps key generate` and `fingerprint_key_env` / `fingerprint_key_file`. A
database in which every unmanaged routine is held only by superusers needs
no key and records no pins. Pins apply
under every `unmanaged` mode, `error` included. Extension members are left out
of the unmanaged inventory (DECISIONS 305), so a re-owned extension routine can
sit in an `error` plan's database without refusing it.

*When `apply` checks.* `apply` recomputes the set, then compares it with the
plan's pins in three places:
- under the deployment lock, after the drift check and before `preflight`, in
  a snapshot read of its own;
- inside the apply transaction, after `BEGIN` and before the first statement;
- after the read-back and before `record`, so a replacement during the DDL
  rolls the apply back.

The two checks inside the transaction need a fresh snapshot for each
statement, so the apply transaction opens with `BEGIN ISOLATION LEVEL READ
COMMITTED` rather than a bare `BEGIN`. A bare `BEGIN` inherits
`default_transaction_isolation`. Measured on 18.6 with that set to `repeatable
read` on the database: a transaction's second `SELECT` of a routine's
`pg_proc` row still returned the old `prosrc` after another session's `CREATE
OR REPLACE`. A call in that same transaction ran the new body, because the
engine looks routines up in its catalog snapshot, not the transaction's. A
closing check under such a snapshot would compare the stale row and pass.
The explicit level makes the check see what the DDL ran. A staged step opens
its transaction the same way.

*Managed routines are not pinned.* A routine in the plan's managed set is the
drift check's and the read-back's (SPEC §7.6), and a pin over it would have to
predict what the plan's own statements do to its row: a grant, a rebuild, a
re-owned rebuild. Whether the managed comparison should also hold a routine's
owner and ACL is a question about SPEC §7.6's managed state, not about
external routines, and it is #994. A routine the plan itself creates is in the
managed set, so it never counts as a new unmanaged one. A digest mismatch, a schema that gained or lost pinned
routines, an unreadable catalog row and a key identifier that is not the plan's
all refuse. None of them reads as "nothing changed" (AGENTS.md: absent, empty
and unreadable differ). Each refusal names the schema and gives the remedy,
which is to replan.

A staged plan is checked under the lock before pre-flight, and again before
each step's statements and after each step, before its checkpoint is recorded.
The last step is covered too. It gets no transaction that spans its steps. A
step's statement is permanent once it commits, so a mismatch found after it is
a post-commit guard failure under DECISIONS 159: the step's checkpoint is
recorded, and then the apply stops with the refusal. A replacement is caught
at the step it happened in, not rolled back past it.

The price is over-inclusion. A change between plan and apply to any pinned routine
refuses the apply, even one this plan never runs. The
remedy is a replan, as it is for drift in the managed set. The window between
plan and apply is short, and an external routine that changes inside it is
exactly what an operator should look at before running approved DDL.

*What it does not cover.*
- A new call site attached after approval to a routine that has not changed,
  such as a new policy, domain default or trigger on an unmanaged object. That
  is not a replaced routine. Unmanaged objects other than routines stay outside
  the comparison (SPEC §8.2). Triggers on written tables are DECISIONS 445/451's
  execution-trust check.
- A routine that only superusers can replace. A superuser can change anything
  this check reads, and the check itself.
- A replace-and-restore that falls entirely between two checks. Probes are
  read-only and the last check precedes the commit, so what such a body can
  still do is non-transactional: the SPEC §7.6 limit, "protection against
  arbitrary external writes after the last observation".
- SQL Server. A CHECK there can call a scalar UDF too; its pins are #984.
- #322, which is about binding at run time. A `SECURITY DEFINER` routine the
  plan created binds its unqualified helpers when a user calls it, long after
  `apply` has checked anything.

*As built.* Three details the design did not fix are settled in the code.
- A check outside the apply transaction runs in a `READ COMMITTED READ ONLY`
  transaction of its own. A check inside it runs under a savepoint that is
  rolled back, so the empty `search_path` it sets for `format_type` leaves with
  it (DECISIONS 418).
- A bare `--db` target names no environment and so no key. A plan against it
  that must pin a routine is refused with the `--env` remedy.
- A staged `--resume` after the last checkpoint runs no step, so the run also
  checks the pins before its closing entry.
- A staged row write runs in a transaction of its own, and the pins are also
  checked inside it, after the statement and before the commit (#428). The
  trigger check and the row statement are two server commands. A trigger
  function replaced between them has already run by the time the statement
  returns, and only a check before the commit can still take its write back.
  After the commit, the check after the step can only record the step and
  stop. Deferred triggers are settled first, as a transactional apply settles
  them before its read-back (473); otherwise they would run at the commit,
  after the check. A transactional apply needed nothing new here: its check
  before `record` already runs inside the transaction that wrote.

The live tests are in `crates/pbps-cli/tests/flow_pg.rs`. Each check was
disabled in turn, and so was the `READ COMMITTED` framing, and the test for it
failed each time.

*Amendment (DEC-2333.1, #2333): one pin per routine.* A pin is now one HMAC per
routine, not one per schema, and the plan carries a map from the routine's
`pg_proc` OID to its signature and digest, in plan version 51. Everything above
about what is pinned, what a pin's input holds, the key, the recheck points and
the staged and resume checks is unchanged: the same canonical catalog row is
digested, only the unit of digest is smaller. The digest rule is
`pbps/external-routine-pin/v2`, with the OID as component beside the row.
A refusal names every changed, added and removed routine.

<a id="dec-1687-2"></a>

**DEC-1687.2. A table a change works on, but that no change creates, drops,
renames, attaches or detaches, is held to being there at every read.** The
shape comparison passes over every table a change names, since that change
moves part of it. Presence was answered only by the changes that create,
drop, rename, attach or detach a table (DECISIONS 161). So a table whose index the plan drops, gone by a DDL
trigger along with all its rows, was recorded as the plan's success. The
#1692 review found it through a partition with its own index change beside its
parent's column rename, but any table with any part change was open to it. The
check runs at every read, not only once every statement has run. A staged
run compares each read with the checkpoint before it, so a table gone at one
checkpoint would already be gone from the next comparison's baseline, and the
closing read would have nothing to miss (#1692 review). A table the plan
creates, drops, renames, attaches or detaches is left to the closing read's
checks of those changes, since it may rightly be absent part way through.

<a id="dec-1901-1"></a>

**DEC-1901.1. Table scalar requirements are derived before their read-back
comparison.** The first slice of #1774 replaces separate replica-identity,
storage and persistence collectors and three copies of their UID lookup with
one table-settings index. A setting retains its execution name beside its UID:
settings on either side of a rename can spell one table differently, and two
tables handing off a name must not inherit each other's settings. The same
index supplies a created table's split replica-identity setting; its remaining
created-table checks stay for the later slice.

`deploy::guard::expect` produces explicit kept, planned, planned-or-kept and
unpromised requirements. `check` compares those requirements without deciding
which changes exempt a field. The existing checkpoint policies remain visible:
replica identity and persistence are unpromised mid-run, storage is held to
either side, and period/versioning and partition placement remain kept. This
preserves SPEC §7.6 rather than broadening one family's checkpoint exemption
to the others. A kept read-back is exact; the expression-bearing fields are
not part of this slice.

The existing name normalization remains its own input. Where a partition key's
column names change hands, its kept baseline is brought forward and compared
with the unrewound later read, as in #1692. System-time findings retain their
position after the partition-own findings until that family's slice moves too.
The table-settings match is exhaustive, so a new change must explicitly say
whether this family handles it. Other field families and the production-only
single-change staged contract remain #1774's later slices.

The scalar tests cover kept fields at every read, planned checkpoint policies,
a reset to default replica identity, and settings across a table-name handoff.
The temporary old/new comparison checked full diagnostic strings and ordering
through the deployment tests, then the old implementation was removed.


<a id="dec-1910-1"></a>

**DEC-1910.1. Partition own entries and implied presence have explicit
requirements, and a created partition answers for its place from its first
read (#1774 slice 2, #1608).** The table-change index classifies the relevant
parent and partition effects once. Expected own entries start with exact
kept defaults and NOT NULLs, follow the existing column-name normalization,
and fold the indexed effects in execution order. The comparator reads those
requirements; it does not walk changes or infer which field a change excuses.
The old per-partition change scans and implied-presence predicates are removed.

A parent's default statement overwrites its partitions' defaults; a later own
setting restores the override (DEC-1581.1, #1610). Parent and own effects must
therefore share one ordered fold. Measured on PostgreSQL 16.15 and 18.6, setting
an own text default and then the parent's leaves the child's `pg_attrdef` text
equal to the parent's. Reversing that order leaves the child's own text. The
mid-run footprint remains unpromised; the final read holds the resulting
presence. A parent drop or NOT NULL keeps every unrelated own field exact.

`Expr::Keep` compares two catalog texts exactly, including on a partition
whose other field the plan changes (DECISIONS 166). Projecting every default to
a Boolean had excused an unrelated text rewrite whenever the table was
compared field by field. `Expr::Planned` compares presence because declaration
text is rewritten by the engine; the two policies are not interchangeable.
Partitions touched only through a parent's column change also have explicit
kept presence, so field-wise comparison never excuses an arrival or removal.

A real `CreateTable` now holds `(partition parent, bound, partition key)` to
its payload at every read. A wrong first staged checkpoint must not become
the next read's accepted baseline. Attach and detach retain their existing
checkpoint policies and diagnostics; they are not treated as new creations.
The remaining created-table field families stay for #1774 slice 4.

The bound comparison needs no new SQL or apply-time rewriting. Connected
planning checks spelling before producing the checksum-pinned plan, including
staged plans; `apply` refuses offline previews before connecting. Connected
bootstrap checks before DDL and writes `--sql` output only after its successful
build. Offline SQL output executes nothing and enters no apply guard. Dev
rehearsal checks before executing its build and plan. The live CLI regression
on both supported PostgreSQL versions pins noncanonical numeric-bound refusal
before plan/output/DDL, canonical bootstrap and staged creation, and offline
preview refusal. Numeric values avoid tying this precondition to the separate
temporal normalization work in #1883.

The parent still owns column expectations, the remaining created-table and
part comparisons, table presence/renames, and the production-only staged
single-change restriction. Existing synthetic intermediate-read tests remain
supported through this slice.

<a id="dec-1929-1"></a>

**DEC-1929.1. Column requirements follow pinned identities before comparing
observations (#1774 slice 3).** The production guard receives the saved plan's
actual `IdsFile` and builds `PlanNames` over its ordered changes. Column
movement, final presence and the last promise for each field are derived in
`deploy::guard::expect`; `check` consumes those requirements. The former
column-step/name-handoff simulation and separate field/presence/promise
collectors are removed from the deployment function.

A column name can belong to different UIDs on the two sides of a transaction.
The name index supplies the surviving UID's original spelling, or a known
vacancy, rather than treating a missing identity as a same-named replacement.
Field promises follow that UID through intermediate column spellings. A
vacated spelling has its own absence requirement. Parent effects retain their
execution position and follow the parent's UID through a later table rename,
so dropping a column before renaming its parent also removes the partition's
corresponding own entry. Kept columns, own entries and constraint references
continue to use their respective observation policies.

Parent and partition-own field effects also resolve the column held at their
execution boundary before being applied to the final own-entry map. A dropped
column contributes no final default or NOT NULL requirement to the UID that
takes its name; a surviving column carries those requirements through a name
swap. Applying raw spellings after forwarding the baseline refused the valid
sequence "drop a's default; drop a; rename b to a" when the partition retained
b's own default. PostgreSQL 16 and 18 both preserve that default and b's own
NOT NULL. The same projection handles parent and own settings; it is not a
drop/rename exception. Unmanaged parent columns retain their existing spelling
policy, without inventing managed identities.

Removal addresses the same UID at the other boundary: its baseline name,
not its final name, which no longer exists. A parent column renamed before
being dropped still removes the partition's original own entry. Resolve the
drop's UID at the execution step and its column name at `Start`, while field
requirements resolve surviving columns at `End`. The baseline address is
already aligned and must not be undone again. This also preserves the other
column's own fields through a rename chain and a parent-table rename; no
retired spelling is added to a name-only rename map.

A replacement UID born in the plan has no baseline column to keep, even when
it takes exactly the retired column's spelling. Its own whole-column promise
holds the resulting definition. A surviving UID renamed into that spelling
still carries its baseline fields, and the existing checkpoint boundary rule
keeps them held after the rename. Requiring a rename span for both origins
refused a generated-to-ordinary replacement represented by DROP and ADD. The
origin lookup distinguishes these cases without inferring identity from equal
names. PostgreSQL 16 and 18 confirm the replacement's type, source and default;
negative controls hold its definition and every unrelated column.

`Column` is destructured without `..` both when deriving kept requirements and
when comparing held or declared columns. Kept type, nullability, collation,
expression text, source metadata and annotations compare exactly; a field the
plan sets still uses the existing dialect normalization or expression-presence
contract. Whole-column presence permission never excuses another field's
movement between two catalog readings. A generated column's stored kind,
identity and owned-sequence metadata remain held even when an expression is
planned. Owned sequence names are resolved at their original table/column
address before rename alignment; only a planned declaration uses
`OwnedSequence::declares`.

A staged schema transfer followed by a rename still has a statement-specific
intermediate address (DECISIONS 436). The guard uses that statement's typed
rename with the same pinned table UID and its columns, not newly inferred
identity intent. The production one-logical-change restriction and existing
checkpoint/closing policies remain. No synthetic intermediate-read fixture
needed to be re-scoped for this slice. The legacy fixture adapter is compiled
only in tests; explicit fixture UIDs remain subject to `PlanNames` validation.

Regression cases cover intermediate column spellings with a replaced default,
a parent drop before rename, a retired UID whose name gets a new holder, every
held column field across the rename and
at close, column diagnostic order, and parent/own field settings through
retirement and executable name swaps. Existing name handoffs, impostors,
partition reach, sequence names and staged deployment tests remain in force.
The remaining parts, clustered holder, created-table families and table
presence/rename policy stay with #1774's later slices. Managed spelling history
here makes no claim about physical catalog lineage, which belongs to #1875.

<a id="dec-1947-1"></a>

**DEC-1947.1. Part and created-table guard requirements are derived before
observations are compared.** This is #1774 slice 4. `PartChanges` consumes the
existing exhaustive `Change::constraints()` accessor; it adds no parallel list
of change kinds. Each effect resolves its owner through `PlanNames` at the
statement's `Before` boundary and then at `End`. The primary key has its own
unnamed slot; named constraint, index and computed-column slots remain distinct.
A retired table UID contributes no requirements to the next holder of its name.

The last definition or removal at a slot supersedes its previous definition
and settings. Later parameter settings fold by key, with set/reset order
preserved. A storage-only change derives the complete part from the read-back,
including filter text: either endpoint is accepted while in progress and only
the planned endpoint when whole. A replacement instead compares its declared
structure, normalized keys and expression presence under the existing
SPEC 7.6 policy. Derivation follows execution order; reporting follows the
existing table/kind/name order, with storage findings in statement order.

The clustered holder is derived from the same part effects. Its semantic
selector distinguishes a default primary key from a keyless heap even though
both can have an absent `clustered` field. Storage settings do not move that
holder. SQL Server refuses those settings in its emitter, and PostgreSQL does
not read back a SQL Server clustered selector; the old permissive combination
was not evidence of an engine-reachable SQL Server bug.

`CreatedChanges` keeps create, attach and detach policies separate. It derives
split column defaults, partition-own settings and separately emitted parts
before comparison, using the same final part fold. A later replacement or
parameter setting is the surviving definition, rather than another concurrent
requirement beside the CREATE payload. Created columns reuse the existing
declaration comparator, and placement reuses the existing placement comparator.
A part arriving in a later CREATE statement may first appear at a checkpoint;
a definition already recorded there still compares exactly on subsequent reads.

The retired-owner, setting-across-rename and replacement/setting regressions
failed with the former guard. PostgreSQL 16 and 18 confirm that the surviving
table keeps its own same-named check, and that index settings follow the
surviving definition through rename and replacement. The probes roll back.
Existing-result comparison preserves diagnostic text and order; the corrected
valid-plan refusals are pinned separately. Table presence/rename policy,
`has_run`, exhaustive Table comparison and the explicit read-mode contract
remain with slice 5. No model, SQL or saved-plan encoding changes.

<a id="dec-1950-1"></a>

**DEC-1950.1. A guard read carries the plan's staged admission proof.**
`guard::Read` pairs pinned changes and identities with an explicit transactional,
staged-midpoint, staged-terminal-checkpoint or staged-closing mode. Its fields
are private. Only `guard::Staged` can construct staged reads, after the existing
`logical_changes` rule admits exactly one logical change (ADR-0003 decision 2).
A routine's own `PublicExecution` companion remains part of that change; raw
entry count would refuse a valid staged routine. Empty plans, unrelated
companions and CREATE followed by separate part changes cannot acquire
checkpoint exemptions through an unqualified `SoFar` argument.

The staged executor constructs the proof before reading its baseline or
executing the plan.
Its statement view copies only the already-admitted plan and pinned ids, then
adapts one logical cross-schema rename through the emitter's recorded endpoints.
The same operation moves that table's pinned UID to its intermediate spelling
(DECISIONS 436). This preserves the admitted change count without discovering a
new admission error after DDL has committed. The closing read keeps the complete
logical plan. No SQL, saved-plan format, public admission policy or identity
intent changes.

A transactional read remains plan-scoped, like the staged closing read: an
omitted confirmable default cell is evidence there, while the terminal staged
checkpoint still uses its previous checkpoint's cell rendering (DECISIONS 191).
The existing comparison body and per-field policies remain unchanged. Its
internal settlement view also continues to serve module scoping; that view is
not itself authority to construct a guard checkpoint.

Tests that previously supplied several logical changes to a midpoint now use a
single admitted change or transactional settlement. One `SetPrimaryKey` already
emits its own drop/add; a CREATE payload can emit parts over several statements.
Those supported intermediate states remain covered, as do observed expression
text, wrong part definitions, incoming references and rename impostors. Empty
plans still test transactional comparisons; staged recovery-message fixtures
instead create one unrelated table. Admission tracing verifies that negative
tests do not pass merely because an invalid fixture was rejected at the new
boundary. Reverting the admission and read-mode predicates must fail the
corresponding behavioral regressions. This completes #1774's staged-admission
requirement without enabling the future multi-change work in #624 or #443.

<a id="dec-1774-1"></a>

**DEC-1774.1. Table observation policy is derived before field comparison.**
The final apply-guard slice moves table presence and observation alignment into
`guard::Tables`. The exhaustive `Change::tables_after` accessor folds the final
presence promise in plan order; a table named by an ordinary alteration stays
present at every read unless an explicit presence effect owns that decision
(DEC-1687.2). Their diagnostics remain at the original positions around row,
column, part and role checks. The surviving table spelling comes from the
pinned `PlanNames` UID history, not a second forward rename map.

The rename graph here answers a different question: what a read proves has
already executed. Its bounded `has_run` walk follows observed source presence
and refills. Each read is rewound independently, and the ambiguous-source
impostor rule remains in force (DEC-536.1). Planned identity cannot establish
observed execution. Column handoff alignment reuses the existing ColumnChanges
requirements rather than collecting another name history. The checked read
contract from DEC-1950.1 still admits only one staged logical change and retains
statement-local schema-transfer endpoints; this slice enables no multi-change
staging.

`check::Fields` exhaustively destructures Table and passes borrowed fields to
the actual column, part, scalar, partition-own and created-table comparators.
There is no fallback to the whole Table in those comparisons. Table description
is explicitly catalog-unobserved metadata under SPEC 7.6; data is routed to the
existing scope-aware row comparison. Kept expression text and planned expression
presence retain their separate policies. The untouched-table comparison remains
whole-object equality, as before. Both the Table and Column comparison patterns
refuse a newly added model field until its policy is explicit. Compiler probes
complete temporary upstream constructors only to reach these actual guard
patterns; an unrelated missing initializer is not qualification.

The CLI names the workspace's existing indexmap dependency solely to borrow the
model's ordered column map, avoiding copies or a type-erased wrapper. No package
version, model representation, saved-plan encoding or emitted SQL changes.
The temporary old/new guard harness compares complete accepted and refused
results, including diagnostic ordering, and is removed after qualification.
Runtime predicate reversions establish the retained negative coverage. Table
presence/renames and exhaustive field/read-mode integration now complete #1774's
five slices; module, grant and row policy stays with its existing owner.

<a id="dec-1523-3"></a>

**DEC-1523.3. Saved plans pin referenced types by identity, OID, kind and an unkeyed canonical-definition digest.** Measured on 16 and 18, enum labels and domain constraints can change without a column's type identity changing. Recheck at DEC-319.1's points, including staged checkpoints, and refuse a changed trust list. Offline reference bootstrap refuses without a catalog proof; connected bootstrap reads type prerequisites first (DEC-2181.1).


<a id="dec-2181-2"></a>

**DEC-2181.2. User-written input-path roots require explicit source review and pins.** Plan 46 and schema set 53 carry them; referenced-type state is 29 (DEC-1523.2). `pin_type_routines` defaults false, is saved and must match at apply. Any language is eligible only with complete catalog source in the saved plan and human/JSON output; selected roots, including superuser-held ones, reuse DEC-319.1's canonical catalog HMAC (including `prosqlbody`, `proconfig`, `prosecdef`, owner and signature). Unreadable nodes, audited SQL-running built-ins and owner/actor trust remain unchanged. Immediate bootstrap and pre-review resolver execution refuse roots requiring review; plan-time probes remain unchecked. A referenced input path containing any non-immutable routine, including built-ins classified by `pg_proc.provolatile`, also leaves plan-time probes unchecked; rollback cannot undo `nextval`, measured on 16 and 18. Apply verifies eligibility and pins around probes, before statements and settle, and before commit; transactional staged steps check before commit, nontransactional steps before and after committing, before checkpoint, including resume. PostgreSQL cannot lock routine definitions against replacement, so nontransactional checks detect changes rather than prevent execution (DEC-319.1).

Pinned by `any_language_roots_require_source_review_and_the_saved_opt_in`, `superuser_owned_root_replacements_are_pinned_separately_from_replaceable_callees`, `partition_default_parsing_runs_domain_checks_only_after_source_approval`, `bootstrap_refuses_before_partition_default_parsing_can_advance_a_sequence`, `plan_probes_do_not_run_nextval_in_domain_checks_and_only_probe_immutable_paths`, `bootstrap_probes_do_not_run_nextval_in_domain_checks_and_only_probe_immutable_paths` and the staged type-routine regressions, live on 16 and 18.

<a id="dec-1635-5"></a>

**DEC-1635.5. Compare saved catalog SQL after forwarding only approved type casts.**
On PostgreSQL 16 and 18, an enum or domain rename and schema transfer change
`pg_get_expr`, `pg_get_constraintdef` and `pg_get_viewdef` text in dependent
domain defaults/checks, column defaults/generated expressions, table checks,
policies, views, bound SQL routine bodies/defaults and index expressions/predicates;
the bound trees remain unchanged. An OID constant of `regtype` also deparses its
type name inside a literal, so only that typed literal follows the same map. Enum LIST and domain RANGE partition bounds keep their text. Saved schemas and declared
type before-pins contain text without bound trees, so their comparison copies
forward qualified casts through the approved rename map. Type pins use the
executed statement prefix; read-back guards use the admitted change endpoints,
including a staged schema-transfer endpoint. A renamed type retains its exact
before-catalog definition, since RENAME writes no expression; only a CREATE
switches to declaration-presence comparisons. Apply each original name once,
so rename chains do not follow a new holder. The scanner preserves literals,
comments and same-named functions or columns. Compare every other byte and all
structural fields normally: a different default or check is still drift.
Record the actual read-back for subsequent drift/checksum comparisons, and
keep the declaration record's authored spelling (decisions 207/208).

<a id="dec-2333-1"></a>

**DEC-2333.1. Routine pins are one keyed digest per routine, so a refusal can say which routine changed.**
DEC-319.1 pinned one HMAC per schema. A mismatch could therefore name a schema
and two counts, and a routine that was removed could not be named at all, because
the plan held no trace of it. The refusal is a security alarm: a routine the plan
can run was replaced between approval and apply. The obvious remedy, planning
again, re-pins whatever the catalog holds now, and unmanaged routines never appear
in a plan's diff (SPEC §8.2). An operator told only "something in `ext` changed"
cannot tell a routine that was upgraded from one that was swapped, and would
re-pin a replaced routine unseen. So the unit of the pin is the routine, and the
refusal lists every routine that changed, was added or was removed, each by
its schema-qualified name and argument types, through the model's routine
identity (`RoutineId::raw` stored, `Escaped` shown).

*Why still keyed.* A per-routine digest is more exposed to guessing than a
per-schema one, since it covers a single body. It stays an HMAC under the
environment's key (DEC-952.1), so the plan file tests no guess about a body or a
literal in it. The plan carries each routine's signature in the clear, which is
what the catalog already shows to any role and is no body. The key, key
identifier and server version checks are unchanged and still come first.

*Why the entry is keyed by OID and carries the signature.* The signature is the
text an operator reads, but it cannot be the identity: measured under DEC-319.1,
an approved rename of a schema or of a table whose row type appears in an
argument list changes the signature's spelling and leaves the routine untouched,
so a signature-keyed map would blame the approved rename on an outside change.
The OID is stable through `CREATE OR REPLACE`, through those renames and through
`ALTER FUNCTION … OWNER`, and it is already in the digest's input. A routine
dropped and created again gets a new OID and reads as removed and added under one
signature, which is what happened to it. Two overloads of one name have
different OIDs and different argument lists, so they never collide.

*What is unchanged.* The pin set (every unmanaged routine not held only by
superusers), the canonical row, the recheck points (under the lock before the
probes, before the first statement, before recording, before COMMIT, around each
staged step and on resume), the empty `search_path` read and the `READ COMMITTED`
framing. Selected type-routine roots (DEC-2181.2) and the reviewed type
pins reuse the same digest and the same comparison, so their refusal names the
routine as well. Absent, empty and unreadable stay distinct: an unreadable
catalog is an error before any comparison, never an empty set. A plan that must
pin a routine is still refused without a key; a database whose every unmanaged
routine is held only by superusers records no pins. A `removed` routine is one
that left the pin set, whether it was dropped or its owner became a superuser's
alone.

*Format.* Plan version 51. A version 50 plan is refused as an older format with
the ordinary replan remedy before any pin is read. A saved plan grows by one
entry per pinned routine, about 150 bytes each, where it grew by one per schema
before; an extension that brings hundreds of routines adds tens of kilobytes.

Pinned by `one_changed_routine_among_several_is_the_only_one_named`,
`an_overload_changing_is_named_by_its_own_signature` and the other unit tests in
`crates/pbps-cli/src/pins.rs`, and live on 16 and 18 by the tests in
`crates/pbps-cli/tests/flow_pg.rs` named in DEC-2333.1's revert witnesses
(`a_refusal_names_only_the_routine_that_changed_among_several`,
`a_routine_added_or_removed_after_approval_is_named`,
`an_overload_replaced_after_approval_is_named_by_its_signature` and
`an_approved_schema_rename_does_not_read_as_a_routine_change`).

<a id="dec-2563-3"></a>

**DEC-2563.3. The reference-data trigger guard judges a trigger's function by the admission predicate (PostgreSQL).**

(#2563, slice 2a.) The guard authenticated a trigger by its recorded definition
and by an owner rule of its own, written in SQL with the current user only
(DECISIONS 445, 451). It now asks the predicate of DEC-2563.2 of the function the
trigger runs, in the same snapshot as the trigger is read: the owner is trusted
by the existing walk (a superuser, the deployer, a role that can act as one, a
`trusted_roles` member), the function sets a fixed `search_path` unless it is `c`
or `internal`, and it is not `SECURITY DEFINER` with an untrusted owner. The
guard now honors `trusted_roles`, which its own rule never did. The roles are
held by the guard that `prepare` returns, so the recheck before each row
statement judges as `prepare` did. A refusal names the function, the cause and
the exact `ALTER FUNCTION` line.

A trigger is declared and recorded, so rule 2 holds of it, and the review of
`pin_type_routines` is not offered here: a trigger function is not on a path the
plan can name before the guard runs, and the guard exists to refuse code no
approval covered (a plan that must run one is a plan to bring it into the
project). Compatibility: a recorded trigger whose function sets no `search_path`
is refused for reference-data writes where it was admitted, with the `ALTER
FUNCTION` that admits it.

<a id="dec-3234-1"></a>

**DEC-3234.1. The row guard keeps its catalog statements for one transaction, and a reader with nothing to ask sends nothing (PostgreSQL).**

(#3234.) A declared row costs one `INSERT`, `UPDATE` or `DELETE` and a check of
what that statement will run (DECISIONS 445, DEC-2563.9). Measured on a table of
10,000 declared rows, most of the server's time was planning the guard's own two
large catalog queries again for every row, and most of the requests were
prerequisite readers asked about empty sets.

*Kept statements.* `check` sends four queries through `Conn::query_reused`: the
expression sites, the triggers, the referential actions and the partition
movement. PostgreSQL parses each text once and executes it before every row
statement, under the same lock and the same empty `search_path` as before, so
the check, its text, its moment and its refusals do not change. `prepare` keeps
sending fresh texts: it runs once, with the plan's removals written in. Measured
on 16.15 and 18.6, a site query's planning falls from 9–33 ms to about 0.1 ms,
and a kept statement returned the rows the same text sent fresh returned in
every comparison: after DDL on the guarded table and on others, a rolled-back
savepoint, a role change, a `session_replication_role` change, a commit by
another session and a rolled-back transaction.

*One transaction, not the connection.* The statements are dropped at
`Conn::begin`, `commit` and `rollback`. Inside a transaction a pooler cannot move
the session and no `DISCARD ALL` or reconnect can come between two calls, so
there is no path that recovers from a statement that is gone, and no retry:
the server's error (`26000`) has already aborted the transaction, and it goes up
as it is. A staged apply commits after each row and therefore gains nothing.
A transaction opened by hand through `execute` does not end the lifetime;
apply and bootstrap use the three functions.

*Key and cap.* The key is the exact text, which holds the table's OID, the event
and the column list, so one table has several. The OID stays in the text: as a
parameter, `plan_cache_mode = auto` planned five more times before choosing a
generic plan. At most 16 statements are kept, the least recently used dropped
first, because an executed site query holds up to 2.3 MiB in the server. A
write whose cascade needs more than 16 texts asks for them in the same order for
every row, so each is dropped before it is asked for again: it costs what it
cost before.

*Empty sets.* The settled-type, operator and class readers, the input-path
reader and `missing_roles` return before sending anything when asked about
nothing. A failure of those reads was already discarded, since an answer for no
object has no place to hold it, and a refusal that needs no read is made ahead
of them. A missing trusted role is still asked about by name wherever a role is
declared. The one difference: a broken connection is reported by the next
statement rather than by a query over an empty list.

*What stays per row.* Counted as driver requests and Parse messages
(DEC-2121.1), for a table with no expression to judge: a bootstrapped row 35 and
18 before, 9 and 5 after; an inserted row 42 and 22, then 15 and 8; an updated
row 44 and 24, then 17 and 8; a deleted row 157 and 85, then 42 and 22, which
includes the delete preflight probes. A table with a `CHECK` costs 5 more
requests and 5 more parses a written row, before and after: judging the stored
expression is not reused here. The wrote-the-row check's own query is not
changed.

Pinned by `deploy::row_cost_tests` in `pbps-cli` (the per-row bounds, the
refused row and the missing role), `guard_reuse` in `pbps-pg`'s live suite (a
change between two rows is judged) and the eviction tests in
`pbps-db/src/postgres.rs`.

<a id="dec-3441-1"></a>

**DEC-3441.1. A partition's own default that the engine stores as its parent's is refused by the apply's closing check, which says so; no plan stores DDL on the target to ask (PostgreSQL).**
Supersedes the plan-time probe of DEC-1609.1 and DEC-1663.1's use of the role
walk for it (#3441).

The reader drops a partition's own default whose stored text is its parent's
(DEC-1578.1), so a declared `(1)` beside the parent's `1`, or `('x'::text)`
beside `'x'`, applies and then reads back as no default of its own. DEC-1609.1
asked the engine first: `plan --db` stored each pair in a temporary table on
the target and read both texts back. That made a read-only command (SPEC §9.8)
run DDL, and the DDL had to be fenced three ways: no enabled DDL event trigger
(#1669), no `pg_temp` in a text (#1706), and no role that could change the
catalog (#1663, #1707). On an ordinary multi-role database the last fence left
the probe unrun, so the user got a warning and the apply's check anyway. The
probe cost five issues and answered nothing the closing check does not.

**What is checked, and where.** `guard::refuse_stored_as_parent` runs at the top
of `refuse_pinned_movement`, which the transactional apply and the staged
apply's whole and closing reads all go through, and before the generic
comparisons, so the refusal is not read as another session's change. It folds
the plan's own defaults for partitions: a created or attached partition's own
column default, a `SetPartitionDefault { to: Some(_) }`, cleared by a later
`to: None` or by a later change of the parent's default, which replaces every
partition's own (#1610). Where the read-back partition holds no own default
for a column and the parent's column holds one, the plan is refused. The
stored text is the parent's read-back default, so no query is asked. It names
the partition, the column, the declared text and the stored text, and gives
the remedy: declare the default on the parent only, or give the partition a
value the engine stores differently. The caller's tail says what was done: in
a transaction nothing has been applied; in a staged run the statement has
committed and the refusal is the failed entry's reason. The error is the typed
`StoredAsParent`, so the transactional apply ends it with the rollback line
alone: the usual "`pbps verify` shows what moved; then apply again" would be
wrong, since nothing moved and applying again is refused the same way. No
command writes a JSON envelope for an `apply` failure, so it has no finding id.
`bootstrap --db` runs the same function on the schema it read back, before it records, so
a build the next connected plan would change again is rolled back with the build's own
tail ("Nothing was built — the build's transaction was rolled back"), which claims no more: the
failed bootstrap still adds its `failed` audit entry, as any other refused build does. It records no state. The parent's last default change is kept
by index and compared in one final pass, so the work is linear in the plan.
Bootstrap builds the plan's name index for the check only when `sets_a_partition_own_default` holds
(it reads the same own texts the fold declares), so a schema with no partition default pays nothing
inside the open DDL transaction.
A parent whose default is a serial's (`ValueSource::Sequence`, DEC-2217.1) is asked the same way:
a partition that declares the call of the parent's sequence reads back as having none (measured
on 16 and 18), and the message names the call as the dialect renders it
(`owned_sequence_default`). An identity or generated parent has no default text for an own one to
equal: the engine keeps the partition's own default beside an identity (measured, 16 and 18) and
refuses one beside a generated column, so neither is asked. Before this the parent's source was
read only as a plain default: `bootstrap --db` recorded the serial case as a success and an apply
was refused with the generic "moved while this plan was running" text.

**The tails.** What follows this refusal is decided in one place, `StoredAsParent::told`, which
takes the caller and falls back to the caller's own tail for any other error (round 8, past seven
rounds: by mechanism, not by case). A transactional apply says nothing has been applied and the
transaction was rolled back; a bootstrap says nothing was built; neither says to apply again or
that something moved. A staged apply, at its final checkpoint or its closing read, says the
statements committed and the ledger records them, that `--resume` reads the same database and is
refused the same way (a checkpoint does not hold what the engine will not store, so resuming
accepts nothing and the closing read is not a movement after it), and gives the way out: correct
the declaration, then `pbps baseline --reason ...` takes the database as it stands (the staged
tails of DEC-190 name the same command), and `pbps plan --db` shows what is left. Pinned by
`a_staged_apply_refused_for_a_default_stored_as_its_parents_says_what_works`, which follows the
path to a clean `verify` on 16 and 18. Every text in the message that a declaration or the catalog
supplies, the rendered serial call included, is shown through `Escaped`, so a name with a line
break cannot split it.

The check cannot tell the engine's storing the text as the parent's from
another session clearing the partition's own default between the statement and
the read: both read back as none beside a parent default. Either way nothing
is recorded.

**What stays.** The reader of DEC-1578.1, and `validate`'s refusal of an own
default whose declared text is the parent's byte for byte. There is no offline
normalizer: `(1)` beside `1` passes `validate`, since which texts the engine
stores alike is the engine's to say, and a normalizer would refuse more than
the engine does. DEC-1663.1's walk stays for the input-path gate, the
admission rule and the user-type reads. A connected plan's rehearsal, where
one runs, finds the same plan not converging and refuses it with its generic
`rehearsal.structural` message; it does not reuse this one.

**What goes.** The finding `plan.partition-default-unasked`, the model's
`defaults_as_parents` and `defaults_unasked`, the plumbing that told the probe
whether a type routine awaited review, and the probe's tests. No saved format
changes.

Pinned on 16 and 18 by the CLI's
`a_partitions_own_default_stored_as_its_parents_is_refused_at_apply_naming_both_texts`:
- with a `ddl_command_start` event trigger logging into a table, `plan --db`
  with an own `(1)` beside the parent's `1` succeeds and logs nothing, and its
  apply is refused naming `app.ev_a`, `v`, `"(1)"`, `"1"` and the remedy, with
  no state recorded and the default unchanged;
- a new partition's `('x'::text)` beside `'x'` is refused the same way, and no
  table is left behind;
- negatives: own defaults `2` and `'other'`, and `(false = NULL)` under a
  database that sets `transform_null_equals`, plan, apply and verify.

The function's own unit tests are in `guard/own_defaults.rs`, and
`a_partition_default_follows_the_last_parent_or_own_setting` holds the
ordering against the parent's.
