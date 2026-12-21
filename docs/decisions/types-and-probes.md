# Type changes, probes and estimates

Type-change risk, the conversion and key probes that measure existing rows, and
cost estimates. Part of the [decision record](../DECISIONS.md), which says how
to add an entry here.

<a id="decision-149"></a>

149. **A retyped column carries both of its types, and the engine converts
    between them.** 146 read "neither type can compare this cell" as "hold it
    to nothing", and that dropped more than a comparison: the precondition on
    a row write is also the *stale-row* guard (122, 136, 143). A revision that
    retypes a column and changes one of that table's declared rows therefore
    updated or deleted the row without checking it at all — and that is the
    cell most likely to have moved, since a column being retyped is a column
    somebody is working on. Another session edits it after the plan's read;
    `AlterColumnType` converts whatever it now holds; the `UPDATE` overwrites
    it or the `DELETE` removes it, `@@ROWCOUNT` is 1, and the apply records
    the loss as its own result.
    What 146 ruled out was converting the recorded text straight into the new
    type — correctly: `CONVERT(int, N'1.50')` is Msg 245, and the value the
    column holds came from a `decimal(5,2)`, not from that text. What it did
    not try is the two-step the engine itself took: the recorded text back
    into the type that *rendered* it, and then the conversion the `ALTER` ran.
    So `UpdateRow` and `DeleteRow` carry the pair — `types` the type the text
    was read in, `after_types` the type the column has when the statement runs
    — and the emitter writes
    `read_expr(col, now) = read_expr(TRY_CONVERT(now, TRY_CONVERT(read, N'…')), now)`.
    The tool computes no conversion; it asks for the one already performed.
    Measured on SQL Server 2025, across every rendering that carries a style:
    `decimal(5,2)`→`int` (`1.50`→`1`, truncating, and `TRY_CONVERT` truncates
    identically), `varchar(10)`→`date` under style 126, `varbinary`→`binary`
    under style 1, `char(10)`↔`varchar(10)` with the padding both sides agree
    on, `float`→`decimal` under style 3 and `money`→`decimal` under style 2.
    Every untouched row matched; a row edited to `9.25` beforehand did not,
    and the apply rolled back naming the row.
    `TRY_CONVERT`, not `CONVERT`: a recorded value the new type cannot hold
    means the cell is not what the plan recorded, and "the row is not as the
    plan recorded it" is a better answer than a conversion error raised from
    inside the write. A type with no comparison at either end — `xml`, `text`,
    the spatial types — still holds nothing, which is 146's answer kept for
    the case it was actually right about.
    **One thing no predicate can see**, and it is named rather than left to be
    discovered: an edit the conversion erases. `1.50` and `1.99` are both `1`
    once the column is `int`, so a session that moved the cell between them is
    invisible — the column no longer holds what would tell them apart. The
    baseline checksum still covers it up to the moment `apply` reads the
    state.

    **Amended by 471: "a type with no comparison at either end" is no longer a
    case.** That sentence kept 146's answer for `xml`, `text` and the spatial
    types; the comparison is of text now, so all of them are held. What is left
    of 146's answer is narrower, and is about the retype alone: a column this
    plan retypes whose old type cannot be spelled back from its own rendering
    — `image`, `geometry`, `geography` — is carried and held by nothing.

<a id="decision-151"></a>

151. **The new foreign key is probed against the rows the plan will leave,
    not the ones it finds.** `AddForeignKey` sorts at 13 and the row changes
    at 11 and 12, so the probe — which runs before statement one — was
    answering about a table that will not exist in that shape by the time the
    constraint is created. Two faults, and the first is the one that matters:
    a plan that inserts the parent rows its children need, or repairs the
    orphans by update or delete, was **refused for the violation it was
    written to remove**. Measured: five customers, three of them orphaned, and
    a plan that adds the missing region, points one orphan at an existing one
    and deletes the third — the probe counted 3 and the engine, run in plan
    order, created the constraint without complaint. There is no workaround
    but splitting one revision into two deployments. The second fault is the
    mirror: a child row the plan itself inserts with no parent was counted by
    nothing, so under `apply --staged` the insert commits and the constraint
    then fails, with the environment left half-changed.
    112's sweep did not see either, because it asked only whether a probe
    could *miss* a violation and answered that for this one correctly: inside
    a transaction the engine's refusal is loud and total. A false refusal is
    not loud — it is a plan that never runs.
    The fix asks the engine for the arithmetic rather than doing it here.
    `rows_after` builds each side of the comparison as a derived table: what
    is stored, minus the rows this plan deletes and the ones it rewrites *in
    the key's own columns*, union what it writes — a literal row per insert,
    and per rewriting update a row taking the changed cells from the plan and
    the rest from the table. Both sides go through it, so the parent's rows
    include the ones the plan inserts and exclude the ones it deletes, and a
    table this plan creates simply has no stored branch. That last case was
    unprobed before and is ADR-0004's own flow: create the parent, insert its
    rows, add the key that references them.
    A row is dropped from the comparison where the plan writes a value the
    probe cannot evaluate into one of the key's columns — a default that is
    not a literal, which has no value before it runs (117). That is the
    direction every other probe leans, and here it is the safe one: the engine
    refuses such a row loudly inside the transaction, where a guess could
    refuse a plan that is perfectly good.
    **Still not counted, and deliberately:** a parent row this plan deletes is
    excluded from the parent side, so a child left pointing at it *is* now
    reported — but a parent row an `UpdateRow` moves *off* a referenced value
    is not, because a foreign key may reference a `UNIQUE` rather than the
    primary key and an update can write those columns. The probe stays
    over-permissive there, which is 112's accepted mode for this probe: the
    engine refuses, loudly, inside the transaction.

<a id="decision-152"></a>

152. **A probe that unions rows names its columns and states their type.**
    151 built each side of the new-foreign-key probe as a `UNION ALL` of what
    is stored and what the plan writes, and left both to the engine's
    defaults. Both defaults are wrong, and each fails in the direction that
    hides it.
    **Names.** A derived table takes its column names from whichever branch
    comes first, and for a table this plan *creates* the first branch is a
    literal projection — which has none. Measured: `Msg 8155, No column name
    was specified for column 1 of 'r'`. `preflight` reports a probe that
    errors as *unchecked* and `apply` proceeds, so the case 151 was proudest
    of adding — ADR-0004's create the parent, insert its rows, add the key —
    was the one case it silently never checked. Every branch is aliased now,
    not just the first, so no reordering can bring it back.
    **Types.** `UNION ALL` reconciles its branches by data-type precedence.
    Measured: a child column of `int` beside a planned `N'01'` makes the
    literal integer `1`, which matched a parent holding `'1'`; the probe
    counted none, and `ALTER TABLE ... ADD CONSTRAINT` then failed, because
    once the column is `varchar` the two are different values. Every branch
    is projected through the type the column will have when the constraint is
    created, for the columns this plan gives a type to — one it retypes, one
    it adds, every column of a table it creates. A column it leaves alone
    already holds its final type, and the engine coerces a literal to it the
    same way the `INSERT` will.
    `TRY_CONVERT`, not `CONVERT`: a stored value the new type cannot hold
    makes `CONVERT` throw, and a probe that throws is the *unchecked* silence
    above. Such a row cannot survive the `AlterColumnType` either, and it is
    that change's own conversion probe which counts it and names the column.

<a id="decision-175"></a>

175. **The key probes moved onto the relation the foreign key probe already
    used — and it subsumed 171's substitution.**
    174 named the shape and fixed one of the three: `AddCheck`, `AddUnique`
    and `SetPrimaryKey` all sort after the row changes, and all three read the
    table as it stands. The check could only subtract its deletes, because its
    predicate is arbitrary. These two are the opposite case: a unique
    constraint's columns *are* the constraint, exactly as a foreign key's are,
    so `rows_after` — stored rows minus the deleted and rewritten, union the
    planned ones — is already the relation their statements will meet
    (DECISIONS 151, 164, 165, 171). They group over that now, keyed `k0..kn`
    like the foreign key probe.
    Two things fell out of it, both improvements nobody asked for.
    **171's special case disappeared.** Probing a key over a column this plan
    adds had needed a substitution — the column's post-`ALTER` value in place
    of a read, and dropped from the `GROUP BY` because `GROUP BY NULL` is
    `Msg 164`. Inside a derived table it is a *column*, `k0`, which groups
    like any other; `rows_after` already spells added columns (171), so the
    general mechanism covers the special case and the substitution machinery
    is gone.
    **A table this plan creates is probed now**, where it was skipped
    entirely. That skip's stated reason — "probing it would only produce
    invalid object name" — was true of a probe that named the table and is
    not true of one built from `rows_after`, which spells the declared rows,
    or the typed empty relation where there are none. It is 164's argument one
    constraint over: "none" is an answer rather than the absence of one. A
    plan creating a table with two rows under one unique key is now refused
    before it runs rather than at `ADD CONSTRAINT`.
    That is worth naming as its own lesson, because a test encoded the old
    reason and had to be rewritten rather than repaired: **when a guard's
    reason goes, the test that pins it is testing the reason, not the
    property.** The right move was to state the better property, not to keep
    the old assertion alive.

<a id="decision-227"></a>

227. **`normalize_type`'s contract is stated on the trait, and the `serial`
    family is refused rather than normalized.** The contract: normalization is
    idempotent, **and its output is what introspection reads back for a column
    declared that way**; a spelling for which that is impossible is an error.
    Measured on PostgreSQL 18.6, `smallserial`, `serial` and `bigserial` read
    back as `smallint`, `integer` and `bigint`, each with an owned
    `<table>_<col>_seq`. No normalization makes the declared spelling equal the
    read-back one, so left alone it is a schema that differs from itself on
    every run — the permanent phantom change.

    The refusal is `Invalid`, not `NotBuilt`: "the type catalogue is not built
    yet" sends its reader away to wait for a release, and this one is a
    declaration to change today. It is raised at `validate_table` as well as at
    `normalize_type`, naming the column, and it names what to declare instead —
    which per ADR-0010 §7 also disposes of the sequence-grant problem, since an
    identity column needs no sequence privilege and a `serial` one does.

    *Amended by [DEC-1631.1](#dec-1631-1): the loader holds a bare `type:
    serial` as its integer type and an owned sequence, which is what reads
    back; the refusal stays for a `serial` that reaches the dialect as a type.*

<a id="decision-240"></a>

240. **The PostgreSQL catalogue is closed, and every bound in it is the
    engine's own — including the two the engine does not enforce.** A name the
    table does not hold is refused, never passed through. Passed through, a
    base name no catalog ever returns makes a column that reads as changed on
    every run and no plan can fix: ADR-0012 §1 names that trap for `text ARRAY`,
    which loads happily as the base name `text array` because spaces are legal
    in one. Both array spellings are refused for the same reason, and so is
    `bpchar` — measured, `bpchar(5)` reads back as `character(5)` and a bare
    `bpchar` reads back as `bpchar`, so any single alias for it would be right
    in one case and wrong in the other.

    The bounds are the engine's and **not SQL Server's**, which is the half that
    had to be measured rather than recalled. `numeric(10,-5)` is legal here and
    reads back as itself, so the SQL Server rule `0 <= scale <= precision` would
    refuse a column this engine will happily make; the scale's real range is
    -1000..=1000 and the precision's is 1..=1000. A bare `numeric` stays
    unbounded rather than gaining the `(18,0)` SQL Server fills in, `character`
    gains the `(1)` that SQL Server also gives it, and `character varying`
    gains nothing — three different answers to "what does an omitted argument
    mean", and one rule for all three would have been wrong twice.

    Two bounds are enforced here **although the engine does not enforce them**,
    and that is the identifier-truncation shape one layer down: measured,
    `interval(7)` is stored as `interval(6)` and `time(7)` as `time(6)`, with no
    error. A declaration the engine quietly reduces records itself at one value
    and reads back at another, which is a drift report that never goes quiet.

<a id="decision-241"></a>

241. **The cost of a change stays out of `TypeChangeRisk`.** ADR-0012 §3's
    boundary, written down with the catalogue rather than with the estimate that
    will use it, because that is the moment the pressure to blur it is lowest.

    **Measured on PostgreSQL 18.6**, by comparing `pg_class.relfilenode` either
    side of the statement — the engine's own answer to "was this table rebuilt",
    not a proxy for it:

    | Change | Rebuilt? | Risk |
    |---|---|---|
    | `integer` → `bigint` | **REWRITE** | `Safe` |
    | `character varying(10)` → `character varying(20)` | no | `Safe` |
    | `character varying(20)` → `text` | no | `Safe` |
    | `text` → `character varying(20)` | **REWRITE** | `Narrowing` |
    | `numeric(10,2)` → `numeric(12,2)` | no | `Safe` |
    | `numeric(10,2)` → `numeric(10,4)` | **REWRITE** | `Narrowing` |
    | `ADD COLUMN d integer DEFAULT 7` | no | — |
    | `ADD COLUMN d uuid DEFAULT gen_random_uuid()` | **REWRITE** | — |
    | `SET NOT NULL`, `DROP COLUMN`, `ADD COLUMN` with no default | no | — |

    `DROP COLUMN` is in that table for a reason that is not about risk at all:
    it rewrites nothing, and it also **does not reclaim the space**. "The drop
    was cheap" and "the table got smaller" are different claims, and an estimate
    that conflated them would be wrong in the direction that surprises an
    operator (ADR-0012 §6).

    The first row is the whole argument: the textbook widening rebuilds a
    million-row table in 410ms against 0.662ms for one that does not, under an
    `AccessExclusiveLock` that blocks readers — and it is `Safe`, correctly,
    because a rewrite loses nothing and cannot fail. Reclassifying it as
    `Narrowing` would lie twice: `Narrowing` tells a reviewer the change may
    *fail or lose data*, and the class's criterion is deliberately
    data-independent (SPEC §7.2) while a rewrite's cost is entirely a function
    of how many rows there are.

    The rewrite is also **not always a property of the declaration**, which is
    why this is a boundary and not a second column in the same table. Measured:
    `timestamp` → `timestamptz` is free under a `UTC` session and rewrites under
    `America/New_York`, and `ADD COLUMN ... DEFAULT` depends on the expression's
    volatility, which this tool does not parse. The estimate (SPEC 14.1) answers
    `unknown` for those rather than guessing *cheap*, which is the direction
    every probe in this project already leans. Phase 5 step 9 builds it; this
    entry is what it is built against.

<a id="decision-242"></a>

242. **A precision on `time` or `timestamp` is refused, because this model
    cannot hold the engine's own spelling of it.** Measured: `timestamptz(3)`
    reads back as `timestamp(3) with time zone` — the modifier goes **inside**
    the name — and `timestamp with time zone(3)` is a *syntax error*. A
    `ColumnType` is a base name followed by its arguments, so there is no value
    `normalize_type` could return that both introspection reads back and the
    emitter can spell, and ADR-0011 Amendment 3 says a spelling for which that
    is impossible is an error rather than something to normalize.

    Refused rather than normalized to the unmodified type: `timestamp(3)` and
    `timestamp` are different columns to the catalog, so folding one into the
    other would be the phantom change `serial` already demonstrated. Refused as
    `NotBuilt` rather than `Unsupported`, because the engine has the feature and
    pbps does not — and a reader sent to PostgreSQL's documentation for a
    limitation of this tool looks in the wrong place. Lifting it is a
    `pbps-model` change, exactly as arrays are (issue #130), and the refusal
    names the declaration to write in the meantime.

<a id="decision-243"></a>

243. **`Incompatible` is defined by a measured matrix, not by a rule.** The
    class means "this engine refuses the conversion outright", so what it must
    agree with is the engine. Twenty types, four hundred ordered pairs, each
    `ALTER TABLE ... ALTER COLUMN ... TYPE` run on an **empty** table — with no
    rows the only thing that can fail is the conversion itself, which is exactly
    the question the class answers. The matrix is in `pbps-pg`'s unit tests and
    the live suite re-measures it against a real server, so the two disagree the
    moment either the engine or the classification moves.

    A rule would have been wrong, and it was: `timestamptz` converts to `timetz`
    and `timestamp` does not, and no property of the two types predicts it.
    `interval` converts to `time` and to neither `timetz` nor `timestamp`, so a
    classification phrased as "anything with a time part" called two refusals a
    narrowing — found by the matrix, in the first run.

    Getting it wrong is expensive in both directions: a pair called
    `Incompatible` that the engine accepts refuses a plan that would have
    worked, and a pair called `Narrowing` that the engine refuses fails half way
    through an apply, after the changes before it have run.

<a id="decision-244"></a>

244. **`Safe` is decided by what a type *holds*, not by how many digits it
    has.** Two rules that look right and are not, both found by review on the
    PostgreSQL catalogue (#131) and both measured:

    - **A digit count is not a magnitude.** `numeric(10,0)` and `integer` are
      both "ten digits", and `9999999999` into an `integer` is `integer out of
      range`. The same holds for `numeric(5,0)` into `smallint` and
      `numeric(19,0)` into `bigint`. The integer types are not powers of ten, so
      the classification carries the largest value each one holds and compares
      *that*.
    - **A decimal that prints back is not a decimal the float holds.** `0.1` in
      a `real` is `0.10000000149011612`, and ten of them sum to `1.0000001`
      where the exact sum is `1.0`. The engine renders the shortest decimal that
      reads back as the same float, so `0.1::real::text` is `0.1` and every
      round trip through text says the value survived. So the question is
      whether the float holds the value **exactly** — no fraction, and no gap
      below its magnitude, which is 2^24 for `real` and 2^53 for `double
      precision`. Measured: `16777217` into a `real` reads back as `16777200`.

    The next round found two more of the same shape, and both are about
    `numeric` being a wider thing than its width says:

    - **`NaN` is a value every `numeric` holds**, whatever its precision —
      measured, `'NaN'::numeric(4,0)` is accepted — and no integer type has one:
      `cannot convert NaN to smallint`. So a `numeric` never reaches an integer
      type safely, however narrow it is, and the widths are not the question.
      (`NaN` and infinity both pass into a float unchanged, so that direction
      keeps its bound.)
    - **A scale larger than the precision still bounds the value.**
      `numeric(2,3)` holds values below `0.1` and `numeric(2,4)` below `0.01`,
      and measured, `0.099` into the second is `numeric field overflow`. The
      integer-part exponent is `p - s` and it is kept **signed**; clamping it at
      "no integer part" made two different capacities compare equal.

    The round after that found the same shape in the date types, where the
    property standing in for the answer was *which components a type stores*:

    - **A `date` reaches further than a `timestamp`.** Measured,
      `'5874897-01-01'::date` is accepted, `'294276-12-31'` is the last date
      that converts, and `'300000-01-01'::date::timestamp` is `date out of range
      for timestamp`. Adding a time to a date looks like the textbook widening
      and is not one. With that, **no change between two date-or-time types is
      `Safe` except a type to itself** — each of the rest drops a component,
      moves with the session's time zone, or runs off the end of the calendar.

    Every one was `Safe`, which is the class that bypasses the gate entirely, so
    every one was a plan approved by nobody that fails or silently changes data
    at the apply. The common shape is worth naming: each rule described a type
    by *one* of its properties — its digit count, its components, its width —
    and each time the property was true and not the whole answer. Both are also **in `pbps-mssql`**, measured on SQL Server 2022:
    `decimal(10,0)` into `int` is `Arithmetic overflow error converting
    expression to data type int`, and `decimal(2,1)` into `real` stores
    `1.000000014901161e-001`. That is issue #135; it is a shipped dialect and a
    change to it needs its own measurements.

    The general lesson is the one the live suite is built around: a
    classification cannot be checked against itself. What catches these is a row
    at the boundary — the largest value the source holds, and a value the target
    cannot represent — put through a real server, with `Safe` asserted as *the
    statement runs and the value does not change*.

<a id="decision-263"></a>

263. **A type change this engine refuses outright is refused by the emitter,
    with the clause named.** ADR-0012 §5 decides that no `USING` is emitted; the
    placement is this step's. The catalogue already knows which conversions the
    engine will not make — `TypeChangeRisk::Incompatible` is defined as exactly
    those (DECISIONS 243) — so the refusal is made where the plan is built, in
    the message that names `USING` and the two-step remedy, rather than left to
    a server error halfway through an apply.

    Both ends are normalized before the catalogue is asked, and that is not
    hygiene: the families are keyed on the spelling the engine gives back, so an
    unnormalized `varchar(10)` is a type the catalogue does not know and *every*
    change from one reads as `Incompatible`. A widening would have been refused
    for needing a clause it does not need. The trait says the caller normalizes
    first; a dialect that only works when it is called correctly is a trap, and
    normalizing twice is free (the same correction as DECISIONS 244).

    *Amended by [DEC-2331.1](#dec-2331-1): the refusal stands for a change with
    no recorded conversion, and its message now names `pbps convert`. A change
    with one is made with the recorded `USING`.*

<a id="decision-268"></a>

268. **A type change the session's `TimeZone` would answer is refused, the way
    a `USING` clause is.** `timestamp` → `timestamptz` and its relatives do not
    fail on this engine — they are *answered* from the session's `TimeZone`.
    Measured, one stored value under one `ALTER`, twice:

    ```text
    timestamp -> timestamptz, stored 2026-01-02 12:00
      TimeZone = UTC               -> 2026-01-02 12:00:00 UTC
      TimeZone = America/New_York  -> 2026-01-02 17:00:00 UTC

    timestamptz -> timetz, stored 2026-01-02 12:00:00+00
      TimeZone = UTC               -> 12:00:00+00
      TimeZone = America/New_York  -> 07:00:00-05
    ```

    **The second shape arrived a round later and it is what the rule is.** The
    predicate was first written as "the offset is gained or lost", which is the
    shape the first measurement had. `timestamptz` → `timetz` keeps its offset
    on both sides and is still the session's answer, because what moves is the
    *date* part: a value is being read out of a day, and a zone decides which
    day it was in. So the question is not "does the offset change" but "does
    the session decide", and the predicate is now `(ao || bo) && (ao != bo ||
    ad != bd)` — a zone has to be involved at all, and then either end of it
    moves.

    **With one exception, and finding it took a third round.** `timetz` → `time`
    involves a zone and moves it and is still *not* the session's: `timetz`
    stores a local time and its offset side by side, so dropping the offset
    keeps the time that is already there. Measured, `12:00:00+03` becomes
    `12:00:00` from a `UTC` session and from an `America/New_York` one alike.
    `timestamptz` is the opposite, and that is why the exception is exactly
    this narrow: it holds an *instant*, so writing it without a zone means
    choosing one — measured, the same value into `timestamp` is `12:00:00`
    under UTC and `07:00:00` under New York. What decides it is what the type
    holds, not which way the offset went. Refusing the projection would have
    refused a valid plan, and the loss it does carry is what `Narrowing` is
    for.

    `types::change_risk` already knows the shape and answers `Narrowing`, with a
    comment naming exactly this. That is not enough: `Narrowing` is a risk class
    a human clears at the gate, and what the human cleared was the *loss*. The
    zone was never in the plan to approve.

    The framing (267) pins `TimeZone` to UTC, which makes the result
    reproducible — and reproducible is not declared. Under the pin the change
    would silently reinterpret every stored value as UTC, which is a data
    transformation nobody wrote down and nobody reviewed: the same ground
    ADR-0012 §5 refuses a `USING` clause on. So the emitter asks a separate
    question, `types::depends_on_the_session_time_zone`, and refuses on it by
    name with the two-step remedy — add the column, fill it in a declared step
    with the zone written out, drop the old one.

    *Amended by [DEC-2331.1](#dec-2331-1): a conversion recorded for the change
    is the declared, reviewed statement of what the values mean, so the change is
    made with it, and #1919's idea of pbps writing the recorded zone in itself
    stays ruled out.*

<a id="decision-283"></a>

283. **`timestamp` is classified as opaque, not as a binary type with the width
    `sys.types` reports.** SQL Server's `timestamp` (`rowversion`) sat in the
    `varbinary` arm of the type-family classifier, so every change it took part
    in was answered by comparing capacities. Measured on the pinned image, the
    engine refuses `ALTER COLUMN` on either end of it, whatever those capacities
    are: `Msg 4928` leaving the type, `Msg 4927` arriving at it — including
    `ALTER COLUMN v timestamp` on a column that is already one, which fails at
    compile time and takes the whole batch with it.

    Giving the alias its real width is the repair that suggests itself and it is
    the wrong one. The classifier was deriving the width from absent arguments
    and getting 1; correcting that to the 8 `sys.types` reports turns
    `timestamp -> varbinary(8)` from an accidental `Safe` into a deliberate one.
    The capacity is not what governs. Opaque is, because every pair an opaque
    type takes part in falls to the `Incompatible` arm, and `Incompatible` is
    already this codebase's answer for a conversion the engine can refuse.

    The identity is untouched. `change_risk` returns `Safe` for `from == to`
    before any family is asked for, and `rowversion` normalizes to `timestamp`,
    so a column that keeps its type still produces no change — which matters
    more than it looks: a phantom change on every table carrying a `rowversion`
    would be proposed for ever and could never be applied.

    **And the pre-flight probe for such a change is not built.** A probe answers
    a question about the rows, and there is no such question here — the
    prohibition is on the column. Worse, the probe answers confidently: measured,
    `CONVERT(timestamp, 0xAB)` succeeds and returns `0xAB00000000000000`, so
    `TRY_CONVERT` finds nothing to report and the pre-flight line reads as a
    pass under a statement that will not compile. A probe that cannot see a
    prohibition must not stand beside the classification that can (#141).

<a id="decision-298"></a>

298. **A `timestamp` / `rowversion` declaration may be nullable, but its
    nullability may never be altered.** Measured on SQL Server 2025,
    `CREATE TABLE ... rowversion NULL` succeeds and the catalog records the
    column as nullable. The same engine refuses every `ALTER COLUMN` that names
    either spelling with 4927, even when the type is unchanged and only
    nullability is restated.

    The refusal therefore belongs to the nullability-change arm of the dialect
    emitter, using the same `alter_column_is_refused` fact as type-change
    planning. Refusing the declaration in offline `validate` would reject a
    state the engine does represent; classifying the intrinsic nullability risk
    differently would merely ask for approval before emitting SQL that cannot
    run. Ordinary `varbinary(8)` remains alterable, so binary capacity is not
    used as a proxy for the engine's `timestamp` rule.

<a id="decision-299"></a>

299. **A narrowing into a non-Unicode character type is probed by exact round
    trip, in addition to any character count.** `LEN` answers whether the source has
    more characters than a bounded target. It cannot see a legacy code page replacing
    `王小明` with `???`, or a UTF-8 `varchar(4)` exceeding its byte capacity.
    Measured, the legacy ALTER succeeds and silently stores the changed value,
    while the UTF-8 ALTER refuses with truncation; `LEN` reports 3 in each case.

    The second probe converts through the non-Unicode target and back to
    `nvarchar(max)`, then compares under `Latin1_General_BIN2`. The binary
    collation is part of the question: the source column's own collation may
    call two spellings equal, which would turn another loss into a clean count.
    The inner value is collated to `DATABASE_DEFAULT` before conversion because
    that is the target collation the emitter's `ALTER COLUMN` establishes when
    it writes no `COLLATE`; measured, a source column with an explicit UTF-8
    collation moves to the database default after that ALTER. This does not
    solve the separate declaration/read-back gap for explicit collations
    (#94); it makes the preflight match the statement this emitter writes.

    The existing length probe stays beside it. It is the direct, readable count
    for ordinary length loss, while the round trip is added only when the
    source is any supported character type and the target is `char`, `varchar`
    or legacy `text`. This includes non-Unicode sources because an explicitly
    UTF-8 or otherwise non-default source collation moves to `DATABASE_DEFAULT`
    under the emitted ALTER and can lose characters. A max or `text` target
    gets only the round trip because it has no length question, but it can
    still replace characters under a legacy code page.
    Both endpoints are normalized before classification, so accepted aliases
    such as `character varying(max)` ask the same probe as `varchar(max)`,
    matching the type spelling the emitter will use.
    This code-page question is independent of the ordinary narrowing risk:
    even widening `varchar(20)` to `varchar(max)` can replace an explicitly
    UTF-8 value when the ALTER resets the column to a legacy database default.
    Such a widening gets the round-trip probe without a meaningless length
    probe.
    A legacy `text` source is first converted to `varchar(max)` under its
    source collation before applying `DATABASE_DEFAULT`; SQL Server refuses a
    direct cross-code-page `COLLATE` on `text` itself.
    Unicode-to-Unicode and non-Unicode-to-Unicode changes keep their one length
    probe rather than paying for a question they do not ask.
    Because SQL Server does not accept `LEN(ntext)` or `LEN(text)`, those legacy
    sources are first converted to their corresponding max type for the length
    count; the round-trip comparison likewise converts `ntext` before using
    the comparison operator.

<a id="decision-387"></a>

387. **A cast is not the assignment the `ALTER` performs, so the conversion
    probe measures the value.** The obvious probe for a narrowing type change
    is "count the rows a cast rejects", and on this engine it reports a table
    clean that the statement then refuses. **Measured** on 18.6:
    `SELECT 'abcde'::varchar(4)` is `'abcd'` and
    `ALTER TABLE t ALTER COLUMN v TYPE varchar(4)` over the same value is
    `value too long for type character varying(4)` — the cast is an *explicit*
    conversion, which truncates, and the `ALTER` is an *assignment*, which
    does not. So `types::cannot_become` returns a predicate over the value and
    never a cast: for a bounded string target,
    `length(rtrim(v, ' ')) > n`. **Trailing spaces only**, because that is the
    engine's own exception — `'abc  '` into `varchar(3)` is `'abc'` and
    `E'abc\t'` into the same is refused — and `length` rather than
    `octet_length`, because the bound is characters: `'王小明'` is three of
    them and nine bytes and fits `varchar(3)`.

<a id="decision-388"></a>

388. **A `NaN` and an infinity sort greatest here rather than outside the
    order, so a range test finds them and a target that accepts one has to
    take it back out.** **Measured**: `'NaN'::numeric > 1e131071` is true, and
    `'NaN'::float8 = 'NaN'::float8` is true where C says neither. So the
    integer-target predicate is a plain range test and catches all three
    failures the engine names (`integer out of range`, `cannot convert NaN to
    bigint`, `cannot convert infinity to bigint`). But `numeric(10,2)` **keeps**
    a `NaN` and refuses an infinity — measured, `'NaN'::float8` into it is
    `NaN` and `'Infinity'::numeric` into it is `numeric field overflow` — so
    the bounded-`numeric` predicate excludes `NaN` by name, and the binary
    float predicate excludes `NaN` and both infinities, which pass through
    unchanged. Left in, each would have counted a row the engine keeps and
    refused a change it makes.

<a id="decision-389"></a>

389. **The engine tests the value it would store, so the probe rounds first —
    the way that target rounds.** **Measured**: `2147483647.4::numeric` into
    `integer` is accepted and `2147483647.6` is `integer out of range`; a
    `numeric(10,2)` holding `999999.995` is already `1000000.00` and fails
    into `numeric(10,4)`, whose message names the test — "must round to an
    absolute value less than 10^6". And the two families round differently:
    measured, `round()` on a `numeric` is half-away-from-zero while a float
    into an integer is half-to-even (`0.5`, `1.5` and `2.5` become `0`, `2`
    and `2`). So the float boundary is written out asymmetrically rather than
    derived — `>= 2147483647.5` fails and `< -2147483648.5` fails, because
    measured, `-2147483648.5::float8` into `integer` is `-2147483648`, which
    fits. Reading it as a symmetric bound counted a row the engine keeps.

<a id="decision-390"></a>

390. **A float target overflows at the midpoint above its largest value, and
    the threshold is written as the engine's own arithmetic.** **Measured** by
    bisection: the largest `double precision` that becomes a `real` is
    `3.4028235677973362e38` and the smallest that overflows is exactly
    `2^128 - 2^103`; the same construction one exponent range up is the
    `double precision` bound, and the value just below `2^1024 - 2^970`
    converts while the value at it does not. Written as
    `2::numeric^128 - 2::numeric^103` rather than as a decimal literal, which
    for the second is three hundred digits long. The largest finite value is
    the wrong bound: `3.4028235e38` is above it and converts, so a probe using
    it refuses a change the engine makes.

<a id="decision-391"></a>

391. **`NULLS DISTINCT` is this engine's rule and `GROUP BY`'s is the
    opposite, so the duplicate count excludes a key holding any NULL.**
    **Measured** on 18.6: two rows holding NULL are accepted under
    `UNIQUE (a)`, and two rows holding `(1, NULL)` are accepted under
    `UNIQUE (a, b)`; `GROUP BY` over those very rows reports two duplicates.
    The SQL Server probe one crate away groups without excluding them and is
    right to — there a `UNIQUE` treats two NULLs as one value — and ported
    across it counted a collision the engine would never produce and refused a
    plan the engine accepts, which is the worse of the two directions
    (PITFALLS #5).

<a id="decision-392"></a>

392. **A probe over a key spanning a column this plan narrows is not built.**
    Projecting a stored value through the new type means a `CAST` that can
    raise, and a probe that raises is reported as *unchecked* while the apply
    proceeds — the silence, arriving through the fix for something else. A
    widening cannot raise, by `TypeChangeRisk::Safe`'s own criterion, so it is
    written out and a narrowing is not. The row that would raise cannot
    survive the `ALTER COLUMN … TYPE` either, and that change's own conversion
    probe (387) is what counts it and names the column.

<a id="decision-393"></a>

393. **The orphan count compares under the referenced column's collation,
    spliced in from the catalog at the comparison site.** **Measured**, two
    stored columns collated differently cannot be compared at all —
    `q.k0 = r.k0` between a `"C"` column and an `"en_US"` one is `could not
    determine which collation to use for string hashing` — so the probe never
    answered on the plan shape it exists for. The clause has to be *at the
    comparison*: measured, a `COLLATE` inside the derived table's select list
    does not survive into the join and the same error comes back. Only the
    catalog can spell it, so the body carries the mark of DECISIONS 353 and
    the count is assembled by the engine, which is the machinery the
    pre-delete probe already had.

<a id="decision-399"></a>

399. **The estimate is a separate axis and carries no risk class.** ADR-0012 §3
    decides it and this is where it is built: `integer -> bigint` is `Safe` and
    rewrites a million-row table under a lock that blocks readers, and folding
    that into `Narrowing` would lie about what the class means and break the
    class's data-independent criterion. Nothing in `estimate.rs` reads or
    produces a `TypeChangeRisk` or a `RiskClass`, and a test asserts it over
    the module's own source, because the pressure to connect the two axes is
    highest exactly when somebody is looking at a large table.

<a id="decision-400"></a>

400. **A rewrite is avoided only where the target constrains no byte already
    stored.** **Measured**: every ordered pair of the catalogue's spellings,
    263 of them accepted by the engine, with `pg_class.relfilenode` either side
    of the statement. Ten pairs of distinct types rewrite nothing —
    `character varying(5)` into a wider one, into an unbounded one and into
    `text`; `text` into an unbounded `character varying`; `numeric(10,2)` into
    `numeric` and into `numeric(12,2)`; and `timestamp` against `timestamptz`
    both ways, which the session decides. Everything else rebuilds, including
    `integer -> bigint`, `real -> double precision`, `character(5) ->
    character(10)` — the padding is in every row — and `numeric(10,2) ->
    numeric(10,4)`, where widening the *precision* is free and widening the
    *scale* is not. Nothing about the declaration's shape suggests that
    asymmetry, which is the argument for measuring the whole table rather than
    reasoning about it. The live suite re-measures the matrix and holds the
    dialect to every accepted pair.

<a id="decision-401"></a>

401. **Whether the table is rebuilt and whether every row is read are two
    facts, because one is invisible to the other.** ADR-0012's Limits state it
    and this is the measurement: on a hundred thousand rows,
    `ALTER COLUMN v SET NOT NULL` rebuilds nothing and reads **all** of them,
    while `ALTER COLUMN w TYPE varchar(20)` from `varchar(10)` rebuilds nothing
    and reads **none**. Carried as one fact those two changes are the same
    change, and one of them is free. `ADD CHECK`, `ADD UNIQUE` and
    `SET PRIMARY KEY` each rebuild nothing and read every row; `ADD COLUMN`,
    `DROP COLUMN`, `SET DEFAULT` and both renames read nothing.

<a id="decision-402"></a>

402. **A foreign key locks the table nobody named.** **Measured** from inside
    the statement's own transaction: `ADD CONSTRAINT … FOREIGN KEY` takes
    `ShareRowExclusiveLock` on the **referenced** table as well as on the one
    the constraint is written on, and takes no `AccessExclusiveLock` at all —
    so it blocks writes to a parent that may be enormous and blocks no reader
    anywhere. Every other `ALTER TABLE` subcommand measured here takes
    `AccessExclusiveLock`, a non-concurrent `CREATE INDEX` takes `ShareLock`,
    and a concurrent one takes `ShareUpdateExclusiveLock` — measured from a
    second session, because it cannot run in a transaction. `Estimate` carries
    the referenced table in `also_locks` for that reason: it is a cost on an
    object the change does not mention.

<a id="decision-403"></a>

403. **An unparsed default expression is `unknown`, never free.** **Measured**,
    `ADD COLUMN d integer DEFAULT 7` rebuilds nothing and reads nothing, and
    `ADD COLUMN d uuid DEFAULT gen_random_uuid()` rebuilds every row. Both are
    one `AddColumn` carrying a default and only the expression tells them
    apart, which this tool does not parse (SPEC §8.2). ADR-0012 §4 rules out
    the guess by name, and the constant test the row reader already owns
    (`rows::is_constant`) is what decides which side a default falls on.

<a id="decision-404"></a>

404. **A shape the measurements never covered takes the answer back to
    `unknown`, whatever the static half said.** ADR-0012's Limits name three —
    a partitioned table, an inheritance parent, and `ALTER TYPE` on an indexed
    column — and `estimate::against` reads `relkind`, `relhassubclass` and
    `pg_index` and returns each with its reason. An estimate measured on
    ordinary tables and quoted about a partitioned one is worse than no
    estimate, because the number carries the authority of a measurement it did
    not come from. A table the database does not have is `unknown` too, and
    not a table with no rows in it.

<a id="decision-405"></a>

405. **`reltuples = -1` is "nobody has looked", not "no rows".** **Measured**,
    a table holding a thousand rows that has never been analyzed reads
    `reltuples = -1` and `relpages = 0`, and reads `1000` and `5` straight
    after `ANALYZE`. Read as a count it says the change is free on the largest
    table in the database, so `Rows` has an arm of its own for it and no
    caller can spell it as zero.

<a id="decision-406"></a>

406. **A probe may only measure a rendering that every session renders alike.**
    A probe is issued *before* the deployment's transaction framing is
    established, so it runs under the operator's own settings while the
    statement it clears runs under the ones the framing pins (DECISIONS 267).
    For a length taken over `::text` that is not a detail: **measured on
    18.6**, `'\x0102'::bytea` prints 6 characters under `bytea_output = hex`
    and 8 under `escape`; `'1 day 02:00:00'::interval` prints 14 under
    `IntervalStyle = postgres` and 9 under `sql_standard`; a `timestamp` prints
    19 under `DateStyle = ISO` and 24 under `Postgres`; the same value as a
    `timestamptz` prints 22 under `TimeZone = UTC` and 25 under `Asia/Kolkata`;
    and `1.0/3.0::float8` prints 18, 17 and 12 under `extra_float_digits` of
    1, 0 and -5. The pinned rendering is not consistently the longer or the
    shorter of a pair, and that is the point: a `bytea` or a `timestamp`
    renders *longer* unpinned, so a probe measuring the operator's session
    counts rows this engine accepts and refuses a valid plan, while an
    `interval` or a `float8` renders *shorter*, so the same probe counts
    nothing and clears a statement the engine then refuses — a probe passing
    for the wrong reason, which is the failure probes exist to prevent. There
    is no direction to correct for, so the bounded-string conversion probe is
    gated on an **allow-list** of source families whose text no pinned setting
    moves — measured unmoved with all of those settings changed at once: `json`,
    `jsonb`, `uuid`, `boolean`, `numeric`, the integers and the string types
    themselves. A `date` is excluded with the rest of its family even though
    every `DateStyle` prints ten characters for one: that is a coincidence of
    the styles this engine happens to have, not a promise. The ordering itself
    — that probes run outside the framing — is a wider question than this
    catalogue, and is filed as its own issue rather than answered here; if it
    is ever reversed, this gate is what may be lifted.

<a id="decision-409"></a>

409. **An estimate names its table twice: as the plan has it, and as the
    catalog does.** The same translation as DECISIONS 407, one module over. A
    plan may rename a table and then alter one of its columns, and the
    `AlterColumnType` and `RenameColumn` both carry the *declared*,
    post-rename table. `estimate::against` reads `relkind`, `relhassubclass`
    and `reltuples` from the catalog before any statement has run, so asked
    about that name it found no row and reported "this database has no table by
    that name to measure" — a rename read as an absence, on a table sitting
    there with its rows in it. `Estimate` therefore carries `table`, which the
    operator reads and which is the name the table will have when the statement
    runs, and a private `stored`, which is the only name `against` may query.
    Private is the design and not an accident: `Estimate` has no public
    constructor, and the single-change `estimate` is not public either, so the
    only way to hold one is `estimates(&ChangeSet, Strategy)` — the only
    function that can see the rest of the plan. A caller mapping the
    single-change form over a change set would rebuild exactly the estimate
    that cannot be measured, and now cannot write it.

<a id="decision-410"></a>

410. **A retype is the one plan change that leaves a probe able to run and
    wrong, so a probe over a retyped table is skipped rather than allowed to
    answer.** `AlterColumnType` runs at rank 9 and `AddCheck` at rank 13, so
    the engine tests a check against the *converted* value while a probe built
    before any statement tests the stored one. **Measured on 18.6**: a
    `numeric(10,2)` holding `1.50` and `2.25`, converted to `numeric(10,0)` and
    then given `CHECK (v = round(v))`, stores `2` and `2` and the engine accepts
    the constraint — while `WHERE NOT (v = round(v))` over the stored values
    counts both rows and refuses the plan. A skip and not a projection: the
    predicate is arbitrary SQL naming its own columns, and supplying converted
    values would mean rewriting that text by substitution, which this module
    refuses on principle (DECISIONS 259's neighbourhood). A skip and not a
    failing probe either, which is how the same probe treats a renamed or an
    added column: those make the probe *fail to run* and the runner reports
    them by name, which is the more visible silence. A retype produces no error
    at all, which is the one outcome no report can catch. The partial-index
    probe already asked this question; the check probe did not, and one spelling
    (`AsStored::retypes_in`) now serves both so they cannot drift apart again.

    The rule is **per table, not per column**, and it is the coarser of two
    answers on purpose. Narrowing it to "does this check's expression name the
    retyped column" needs a name scan over arbitrary SQL, and that scan's
    failures run the wrong way: a miss — a name spelled in another case, or
    quoted with its quotes doubled, both of which the existing scan in
    `crate::impact` gets wrong today — keeps a probe that refuses a valid plan,
    while the coarse rule's failure only loses a probe the engine still
    enforces. AGENTS.md's finding rules make the first mandatory to fix and the
    second not, so the coarse rule is the safer error, and it is what the
    partial-index probe beside it already does. The cost is real and is paid
    knowingly: a plan that retypes any column of a table gets no check probe on
    that table, even for a check over a column it does not touch.

<a id="decision-411"></a>

411. **A binary float is measured in its own domain, never through `numeric`.**
    `float8::numeric` on this engine goes by way of the float's shortest
    round-tripping decimal rather than its exact value, so it is a *rounding*,
    and the rounding is largest exactly where a conversion probe's boundary
    tests sit. **Measured on 18.6**: `(-9223372036854775808::float8)::numeric`
    is `-9223372036854780000`, four thousand million past the value, so the
    probe for `double precision -> bigint` counted `-2^63` — a value the engine
    stores exactly — as out of range and refused a valid plan. The same root
    cause reached the `real` target: `3.4028235677973362e38`, the largest
    `double precision` that converts, reads as
    `340282356779734000000000000000000000000` in `numeric` and clears the
    threshold `340282356779733661637539395458142568448`, while in the float
    domain it does not and the engine takes it. Both tests now compare as
    `float8`. Every threshold either needs is exactly representable there: the
    integer bounds by construction, and `2^128 - 2^103` because it asks for 25
    of the 53 mantissa bits. Only the `real` target is reachable from a float
    source — `real -> double precision` is a widening `change_risk` has already
    called `Safe` — so `2^1024` never has to be written as a `float8`.

    The `numeric` route stays for an **exact** source, and not by omission: an
    `ALTER` from `numeric` or an integer type to a float converts the exact
    value, so the exact domain is the one the engine is working in. The rule is
    not "prefer floats", it is "measure in the domain the statement measures
    in" — the same rule DECISIONS 387 draws between a cast and an assignment,
    one level down.

<a id="decision-412"></a>

412. **The calendar probe takes `infinity` out by name, because the target
    keeps it.** Every other range test in `cannot_become` already excludes the
    sentinels its target accepts — 411's float arms, and the bounded-`numeric`
    arm which counts an infinity and spares a `NaN`, each measured. The
    temporal arm was written as a bare `value > 'last-12-31'::date` and did
    not, so the one value that sorts after every finite date was counted as a
    row the conversion cannot carry. **Measured on 18.6**: a `date` column
    holding `infinity` becomes a `timestamp` holding `infinity`, and the
    `ALTER` does not raise — while the probe counted 1 and refused the plan.
    `'294277-01-01'` is still counted, and still `22008` at the engine, so the
    bound itself is intact.

    One spelling covers the whole family rather than one per source type:
    **measured**, `'infinity'::date` compares *equal* to `'infinity'::timestamp`
    and to `'infinity'::timestamptz`, so the literal need not be written three
    times. `-infinity` is left alone deliberately — it cannot satisfy a `>`
    against a finite bound, and there is no lower test for it to escape,
    `Family::Temporal` carrying no `first_year`. This is the third instance of
    a shape this file already names twice; the sweep that found it is the rule
    in AGENTS.md, not a lucky read.

<a id="decision-413"></a>

413. **A created table's columns are remembered from the plan, because its key
    is the one column no row change types.** `InsertRow` carries "the type of
    every non-key column the table has" and no more, by its own documentation
    — and the row key is exactly what a foreign key points at. For a table
    that already exists the catalog answers; for one this plan creates there is
    no catalog row, so both sides of such a key reached the probe as unknown
    literals, which the engine resolves to `text` in a select list.

    **Measured on 18.6**, through the differ rather than a hand-built plan: a
    parent declaring its `numeric(5,1)` key `1.0` and a child declaring its
    `numeric(5,2)` one `1.00` — each of them the engine's own rendering, which
    is what the spelling check requires a declaration to use — produced
    `NOT EXISTS (... WHERE q.k0 = r.k0)` over `E'1.0'` and `E'1.00'`, counted
    **one orphan**, and the engine then took the very same plan. The count and
    the verdict disagreed, and the count was the one that was wrong.

    The types are in the plan already: `Change::CreateTable` carries the whole
    `Table`. `crates/pbps-mssql` has remembered them at that arm all along, so
    this is the pg crate catching up rather than a new idea, and it is the
    reasoning of DECISIONS 339 and 341 — two unknown literals compare as text,
    and `'2026-01-02'` and `'01/02/2026'` are one `date` — arriving at the one
    column those entries could not reach.

<a id="decision-414"></a>

414. **The missing-value count is kept only for a value this crate can read
    without running anything.** `has_required_add_value_source` is lexical and
    deliberately so: `crates/pbps-model/src/schema.rs` looks for the words
    `null`, `nullif`, `try_cast`, `try_convert` and `try_parse` in the default
    expression, and answers "this column may arrive without a value" if it
    finds one. That is the right *conservative* answer to give a risk class.
    It is the wrong answer to hand a probe, which does not classify but counts
    — and a count aborts the apply.

    **Measured on 18.6**, one word and both answers:

    ```text
    ADD COLUMN c integer NOT NULL DEFAULT NULLIF(1, 2)   every row reads 1
    ADD COLUMN c integer NOT NULL DEFAULT NULLIF(1, 1)   23502, contains null values
    ```

    So the count now stands only where there is no default at all, or a
    default that is the literal `NULL` — the two cases `constant_default` can
    read. An expression is the case DECISIONS 124 already answers with no
    probe rather than a guess, and the trade is stated rather than hidden: a
    `NULLIF(1, 1)` reaches the engine and is refused there, inside the plan's
    own transaction, instead of being refused at the gate.

    The alternative was rejected on purpose. Asking the engine
    `SELECT CASE WHEN (expr) IS NULL THEN (SELECT count(*) ...) ELSE 0 END`
    would answer exactly, and would also **run the operator's own expression
    before the plan is approved** — the hazard #274 records, and something no
    probe in this crate does; `backfill_of` splices a default only through
    `constant_default` for the same reason. SQL Server has the same defect at
    the same predicate, measured on the pinned image, and it is filed as #283
    rather than carried here.

<a id="decision-415"></a>

415. **A probe pins its own session, and the allow-list of 406 widens to every
    type the catalogue holds.** The pins were established by
    `transaction_framing().begin` on one path and by a `session_pins` call on
    the other, and **both ran after `deploy::preflight` returned**. So every
    probe was answered under whatever settings the operator's session carried,
    while the statement it cleared ran under the nine pinned ones. Three
    mechanisms, each measured on 18.6 and each of them refusing a plan this
    engine takes:

    - **A value rendered to text.** `'\x0102'::bytea` is 6 characters under the
      pinned `hex` and 8 under `escape`; `'1 day 02:00:00'::interval` is 14
      under the pinned `postgres` and 9 under `sql_standard`. Not consistently
      one direction, so a length probe goes wrong both ways.
    - **A literal the plan carries.** `CAST('01/02/2026' AS date)` is 2 January
      under the pinned `MDY` and 1 February under `DMY`.
    - **The operator's own declared expression.** One stored row `2026-01-15`
      and a declared `CHECK (d < '02/01/2026')`: the probe counts 1 under
      `DMY` and 0 under the pinned `MDY`, and the engine accepts the
      constraint.

    The fix is the ordering, not a guard. `preflight` pins as its first act, so
    the edition read, the role checks and the rename impact scans are pinned
    too; and `run_probes` — the probe loop, extracted — **pins again rather
    than trusting its caller**, because it is the function whose answers depend
    on it and a second `SET` batch costs nothing. The staged path keeps its own
    call for the case that skips `preflight` entirely: a `--resume`.

    A per-probe `SET` prefix stays refused, and DECISIONS 260 is why: measured,
    `DateStyle` is read at parse analysis and *does* take effect for the next
    statement of the same batch, while `standard_conforming_strings` is read by
    the lexer and does not. A prefix that fixes five settings and misses the
    one deciding where a string ends is worse than no prefix, and `Probe` is
    one statement by contract.

    **406's allow-list then had no reason left.** It becomes
    `renders_alike_under_the_pins`, which admits every family the catalogue
    holds — measured under the pins, the probe and the engine agree on the same
    character for all nine sources that had lost it:

    ```text
    bytea 6   interval 14   date 10   time 8   timetz 11
    timestamp 19   timestamptz 22   real 3   float8 18
    ```

    each `varchar(L)` accepted and each `varchar(L - 1)` refused. It stays a
    check rather than being deleted because one reason survives and is not the
    ordering: `lc_monetary` is **not** among the nine, and measured with all
    nine pinned and only the locale changed, `1234.56::money` is `$1,234.56`
    under `en_US.utf8` and `1.234,56 €` under `de_DE.utf8` — nine characters
    and ten. `money` cannot reach a probe today because ADR-0012 §1 keeps the
    catalogue closed; the test is driven from `CATALOGUE` itself so that
    admitting it later fails loudly rather than measuring it wrong in silence.

    What the ordering does **not** fix: a probe still evaluates the declared
    expression, so a volatile function in a `CHECK` advances a sequence before
    the plan's first statement. That is #274, and pinning a session does
    nothing about a side effect.

<a id="decision-430"></a>

430. **Connected cost is advisory output beside the plan, never part of its risk.**
    `plan --db` asks the engine facade for operational cost while its connection
    is open, then renders the same answer in a separate human section or JSON
    `data.cost`. PostgreSQL supplies the measured rewrite, scan and lock facts
    and its approximate catalog row count (ADR-0012 §3). Each estimate retains
    its original change index and uses that change's strategy, so an unmeasured
    change cannot shift the column queried by the connected estimator and an
    ordinary index cannot inherit another index's concurrent-build lock.

    Every planned change has either an estimate or a named unavailable answer.
    SQL Server reports the unmeasured capability by name (#255). A failed
    catalog query makes the affected estimate unavailable; it neither guesses
    from the static half nor refuses a valid plan. Unknown rewrite/scan reasons,
    never-analyzed tables, other locked tables and absent row-count reasons
    survive into both formats. The existing global-strategy estimator API keeps
    its contract; the command uses the per-change API. Cost never enters
    SavedPlan, its checksum, risk classification, or an apply approval (#305).

<a id="decision-433"></a>

433. **The required-add-value scan's identifier boundary is the caller's, not
    always SQL Server's.** `Column::has_required_add_value_source` split a
    default's text on `is_regular_identifier_continue` — SQL Server's rule —
    to look for a bare `NULL`-producing word, and PostgreSQL's preflight
    called it unchanged. Measured on 18.6, a combining mark (`\u{301}`)
    continues a PostgreSQL identifier and is not alphanumeric, so
    `null\u{301}x()` — a plain call to one name the engine accepts unquoted —
    split at the mark under the shared rule into the bare word `null`, and a
    column with a perfectly good default was read as having none.

    `has_required_add_value_source_with` takes the identifier boundary as a
    parameter, the same split ADR-0011 Amendment 2 made for
    `normalize_definition` and DECISIONS 315 made for the dependency and
    reference scans. The no-argument form keeps SQL Server's rule as its
    default: right for `pbps-mssql`'s own preflight, because that caller is
    SQL Server. The model's dialect-free `Change::intrinsic_risks` also keeps
    the no-argument form, but not because SQL Server's rule is right for it —
    it classifies risk before any dialect is chosen, across many risk classes
    besides this one, and still reads every dialect's defaults by SQL
    Server's boundary. That is a known gap, not a decision that it is
    correct; threading a boundary through it is a larger, differently shaped
    change than this one, and it is tracked separately as issue #343.
    `pbps-pg`'s preflight is the caller this decision closes: it now asks
    with `Lexicon::identifier_continues`, PostgreSQL's own byte rule.

    The model's dependency and reference scans (`creation_order_with`,
    `references_with`) already took this shape. Of the two production
    callers of `is_regular_identifier_continue` this issue named, `pbps-pg`'s
    preflight is now closed; `Change::intrinsic_risks` is not, and is #343's
    to close (issue #128).

    **The `pbps-pg` wiring is unpinnable today.** The row-count probe this
    arm builds is also gated by `constant_default`/`rows::is_constant`, which
    recognizes only a closed set of literal shapes — `NULL`, a boolean, a
    quoted string (its content already blanked before the keyword scan
    runs), a typed literal, a signed number — and refuses every bare
    identifier or function call, `null\u{301}x()` included. Every shape
    `is_constant` accepts either carries no unquoted letters or has its
    lettered content quoted and blanked before the keyword scan sees it, so
    the two boundary rules can never disagree on a default that reaches the
    inner check: `NULL` itself is unambiguous under both. The outer guard's
    answer therefore never moves this arm's output, for any default.
    Reverting only `crates/pbps-pg/src/preflight.rs`'s guard to the
    no-argument form, with the model's fix left in place, left every
    existing test green — measured, not assumed. The wiring stands as
    defence-in-depth against that inner gate ever being relaxed, not
    something a test can fail today.

    Pinned by
    `a_combining_mark_is_read_as_a_name_byte_under_postgresqls_boundary_and_a_gap_under_the_shared_one`
    in the model, which holds SQL Server's own answer unchanged, and by
    `the_required_add_guard_reads_a_combining_mark_by_this_engines_own_boundary`
    in `pbps-pg`, which pins the guard's own answer over the boundary this
    crate actually wires in (`crate::LEXICON.identifier_continues`) — not
    `build()`'s output, which the paragraph above explains cannot move.

<a id="decision-438"></a>

438. **A `numeric` with a negative scale is judged by its granularity, not its
    magnitude alone, when the target is a binary float.** 244 already carries
    the shape "`Safe` is decided by what a type *holds*, not by how many
    digits it has" for the integer-and-`NaN` cases; `exact_in_float`
    (`pbps-pg`'s `types.rs`) had one more instance of the same mistake, found
    by review (#138).

    `numeric(p, s)` with `s <= 0` holds `m * 10^|s|` for `|m| < 10^p`, and the
    classification asked only whether the *magnitude* `10^(p - s) - 1` fit
    under the float's mantissa gap — treating a negative scale as if it meant
    "round to a whole number and then judge the size." It does not:
    `10^|s| = 2^|s| * 5^|s|`, and the `2^|s|` half is free — a binary float's
    exponent carries any power of two at no mantissa cost. So the question is
    whether `m * 5^|s|` fits, not `m * 10^|s|`. Measured on 18.6,
    `numeric(1,-7) -> real` was called `Narrowing` (its largest value,
    `90000000`, is above `real`'s 2^24) although every one of its ten values
    is exactly representable:
    `SELECT bool_and((k*10000000)::numeric(1,-7)::real::double precision =
    (k*10000000)::double precision) FROM generate_series(-9,9) k` is `t`.

    No separate check against the float's own exponent range is needed
    alongside the mantissa one. `max_exact_int` is at most 2^53, and the
    `pow10`/`pow5` arithmetic is checked against `i128` (~1.7e38) rather than
    against where the engine actually overflows (~3.4e38 for `real`, far
    larger for `double precision`), so an `i128` overflow already refuses
    everything anywhere near where overflow could matter. And short of that,
    the mantissa test is strictly the tighter one: by exhaustive search over
    `p` and `|s|`, the largest total magnitude that can still pass it at all
    is nine orders of magnitude below either float's overflow point.

    Pinned by a unit test on both directions and both float widths —
    `numeric(1,-7)`/`numeric(1,-8)` Safe into `real`, `numeric(1,-9)`/
    `numeric(9,-7)` Narrowing, and the matching boundary pair for
    `double precision`'s 2^53 at `numeric(1,-21)`/`numeric(1,-22)` — and by
    three rows in the live suite's
    `a_change_the_dialect_calls_safe_neither_fails_nor_alters_a_value`. That
    live comparison needed its own correction: a `real`'s own shortest
    round-trip printing only promises to re-parse to the same bits at
    `real`'s own precision (measured, a `real` actually holding `8999999488`
    still prints `9e+09`, since that is shorter and still parses back to the
    same `real`), so the test now widens a `real` result through `double
    precision` before reading it as text, and compares a binary float target
    as the number its text spells rather than as the characters — the same
    value may be spelled `90000000` coming out of `numeric` and `9e+07`
    coming out of a float, and that difference is not the finding.

    The two other open issues touching this catalogue at the time — #233
    (`_int4[]` folding to `integer[][]`) and #281 (a narrowing that rounds
    rather than raises drops the preflight probe) — are untouched here: #281
    in particular already owns the case where a `numeric` remains genuinely
    `Narrowing` into a float and the probe that should catch a rounding row
    does not; that is a preflight-contract gap, not a risk-classification one.

<a id="decision-446"></a>

446. **A column type's argument position is a word boundary in its base name.**
    Supersedes 242 for PostgreSQL's four time and timestamp forms (#130).
    `ColumnType` keeps its complete base name for dialect lookup and comparison,
    and a validated optional position puts its arguments between name words.
    The model knows no PostgreSQL suffixes: `timestamp(3) with time zone` is
    syntax, while accepted names, positions and precision bounds belong to
    the dialect. SQL Server continues to require arguments after the full name.
    A trailing identifier can therefore be syntactically representable without
    being a type either closed catalogue accepts.

    Serialization remains a string. Existing types retain their exact encoded
    shape and meaning, so schema, plan and state versions do not move; older
    readers reject the new in-name strings rather than discard their modifier.
    Arrays still need an independent dimension representation and remain
    refused: an argument position does not stand in for an array suffix.

    PostgreSQL admits precision 0 through 6 and preserves explicit 6, as
    `format_type` does. Reducing it rounds stored values and is narrowing;
    widening keeps them. Precision does not shorten a timestamp's calendar,
    so the date-range preflight predicate is restricted to an actual calendar
    narrowing. A last-calendar-day timestamp with reduced precision remains
    a valid change. Live tests pin all four canonical forms and their aliases,
    rendering back into executable SQL, bounds, and precision loss.

<a id="decision-449"></a>

449. **A key this plan adds over a column it narrows excludes the rows its
    `CAST` would raise on, one row at a time — it does not skip the whole
    key.** DECISIONS 392's rule for this shape — no probe is built for a
    narrowing key, because the row that would make the `CAST` raise cannot
    survive the `AlterColumnType` change's own conversion probe either, and
    that probe is what counts it — is true **per row**, not per column, and
    a gate built at the column's type pair rather than at the row is wrong
    in two different ways, found across two rounds of review on the same PR.

    **First wrong direction: too narrow.** Gating on `TypeChangeRisk::Safe`
    alone breaks two pre-existing live tests protecting DECISIONS 340 (a key
    spanning a retyped column compares the converted values) over a
    rounding-only narrowing whose `CAST` can never overflow. **Measured**:
    `CAST(999.99::numeric(5,2) AS numeric(5,1))` is `1000.0`, no error, and
    over the fixture
    `a_key_this_plan_adds_on_a_column_it_retypes_compares_the_converted_values`
    pins — both `child.amount` and `parent.amount` narrowed from
    `numeric(5,2)` to `numeric(5,1)` — the `AlterColumnType` conversion
    probe on each column counts **zero**. Nothing there catches the hazard
    that test exists for: two stored values, `1.04` and `1.00`, round to the
    same `1.0` and collide once the key is validated. A gate that skips this
    pair's key probe entirely would have deleted the only thing that sees
    it.

    **Second wrong direction, and the one this entry's design answers:
    too broad.** A first attempt narrowed the gate to a bounded, measured
    `numeric`-only predicate (`types::narrowing_cast_cannot_overflow`,
    since deleted) admitting a pair only where its `CAST` could *never*
    raise for any value, and skipping the pair's whole key otherwise —
    matching origin/master's own pre-#253 behaviour of always building the
    key probe, just made conditional on the type pair. Review caught the
    same conflation one level down: for `numeric(20,0) -> integer`, a child
    value of `2` and the referenced parent row `2` deleted by the same plan,
    the `AlterColumnType` conversion probe counts **zero** — `2` fits an
    `integer` fine — and the coarse skip built from the type pair took the
    key probe with it anyway, because *some* value of that pair (`5000000000`,
    say) can overflow. Before #253 touched anything, a table whose rows all
    fit had a working orphan check, because the unconditional `CAST`
    happened not to raise for any of them. A coarse, type-level skip took
    that check away from every such table, not only the one row that
    overflows — the same shape as the first wrong direction, one level down:
    a comparison made against the case that fails, when the case that
    succeeds is the one being taken away.

    **The fix asks the question `cannot_become` already answers, per row —
    and excludes, rather than blanks.** `AsStored::converted` still admits
    `TypeChangeRisk::Safe` outright and still builds the plain `CAST` for
    everything else — origin/master's own behaviour, unconditionally. A
    first version of this fix instead wrapped that `CAST` in `CASE WHEN
    <cannot_become predicate> THEN NULL ELSE CAST(...) END`, reasoning that
    a `NULL` there already means "matches nothing" everywhere this feeds a
    key comparison (DECISIONS 337, 348). **A second round of review found
    that reasoning incomplete: this query already gives `NULL` that one
    meaning, and a manufactured `NULL` is a second, different fact — "this
    value could not be tested" — riding the same wire.** On the parent
    side specifically, a manufactured `NULL` does not merely read as
    absent: it makes that *specific* parent row stop matching as a survivor
    for *every* child that might otherwise have matched it there, which
    over-counts the very probe DECISIONS 449 exists to keep honest — and
    over-reporting a pre-delete count is refusing a plan that may be valid,
    which this project's finding rules treat as the most serious of the
    three mandatory-fix cases. (It turns out to be moot here specifically —
    see below — but "moot because something else fails first" was rightly
    judged a reason to write the correct thing, not a reason to leave the
    wrong one in place.)

    So the design excludes instead: `AsStored::raise_guard(column, expr)`
    answers, separately from `converted`, the predicate over `expr` that
    names the rows a column's `CAST` would raise on, and each of
    `planned_key_probes`'s three row contexts — the child's own stored row
    (`ch`), the specific parent row a key's probe asks about by primary key
    (`p`), and every surviving parent row a comparison might match against
    (`q`) — gets its own `AND NOT (<raise_guard predicate over that row's
    own alias>)` term, added to that context's own `WHERE` clause rather
    than folded into any one comparison. A `NULL` keeps its single meaning
    throughout; the excluded row is not silently dropped from the plan's
    safety net, it is counted and named by the `AlterColumnType` conversion
    probe running beside this one, which is the premise DECISIONS 392
    actually needs, true per row instead of per column. No whole-key skip
    exists in this design at all — every key this plan adds over a narrowed
    column gets its own probe, unconditionally.

    **Why the parent-side exclusion's over-count risk is moot, in the one
    case that can trigger it.** `raise_guard` only ever fires for a column
    this same plan retypes (it reads `retyped_from`/`retyped` directly), so
    a parent row it excludes on the referenced column is a row belonging to
    a table whose `AlterColumnType` change carries its own conversion probe
    (387) — a second, independent probe, scanning that whole table
    unconditionally. That `ALTER` runs at rank 9, strictly before any
    `DELETE` (DECISIONS 340), so every row still present at that point —
    including one a later statement in the same plan is about to delete —
    has to survive it or the deploy is already refused, regardless of what
    this key's own orphan probe does or does not count. The excluded
    parent row is therefore always independently caught, on the same plan,
    by a probe that does not depend on `planned_key_probes` at all.

    **A later round found a second, distinct parent-side gap: the exclusion
    is a count-time filter, not an evaluation barrier, and this entry
    should not be read as claiming otherwise.** `excluded_p`/`excluded_q`
    are `AND NOT` terms in the *same* flat `WHERE`-clause conjunct list,
    inside the *same* correlated `EXISTS` subquery, as the
    `CAST(p.<column> AS ...)` / `CAST(q.<column> AS ...)` that `tuple()`
    emits for the comparison itself. PostgreSQL does not promise an
    evaluation order for the conjuncts of a `WHERE` clause: nothing here
    guarantees the guard runs before the cast beside it, so on the parent
    side an out-of-range value can still raise, leaving this key's own
    probe reported as *unchecked* rather than counted or excluded. **This
    repo has already been bitten by exactly this class**, and the fence for
    it is a precedent, not a surprise: DECISIONS 324 records the spelling
    queries needed an `OFFSET 0` fence because the planner folded a
    single-row `VALUES` list into a `Result` node and evaluated a cast at
    planning time, before the guard meant to protect it ran. Same shape —
    an `AND`/`CASE` beside a raising expression is not a barrier unless
    something forces the order — a different query and a different guard
    here.

    The bound is the same rank-9 argument just given, aimed at *this* risk
    instead of the over-count one: `raise_guard` only fires for a column
    the same plan retypes, so a parent row this ordering hazard can reach
    belongs to a table whose `AlterColumnType` change carries its own,
    unconditional conversion probe (387) — one that counts by evaluating
    `cannot_become`'s predicate directly, never attempting the `CAST`
    itself, so it cannot raise the way this key's own guarded comparison
    can. That `ALTER` runs at rank 9, strictly before any `DELETE`
    (DECISIONS 340), so a row that cannot survive the retype has already
    refused the whole plan before any delete this key's probe exists to
    protect could run. What a parent-side raise costs here is only this
    key's own report of a row a different, unconditional probe was always
    going to refuse the plan over — not an orphan escaping undetected, not
    a wrong recording — which is why it is deferred rather than fixed on
    this PR (issue #435), not answered by the rank-9 bound being reused
    from above: the bound is the same, the risk it is bounding is not.

    **The child-side guard is not exposed to this.** `excluded_ch` is not a
    conjunct inside the correlated `EXISTS`'s own `WHERE` list at all — it
    is ANDed against the *result* of the whole parenthesized
    `EXISTS`-based expression, one level outside it (`as_backfilled =
    format!("({}){excluded_ch}", references(&|_| None))`). The child's own
    `CAST`, reached only from inside that subquery, does not share a flat
    conjunct list with its guard the way `p`/`q` do, so this hazard has no
    child-side counterpart. This PR's own live coverage narrows only the
    child column — the shape that cannot hit this gap — so it exercises
    none of what this paragraph describes; a fixture that narrows the
    *parent*'s column is what issue #435 needs before an expression barrier
    there can be verified.

    **Where `cannot_become` returns `None` for a pair that is `Narrowing`
    (not `Safe`), this builds the plain, unguarded `CAST` — exactly
    `origin/master`'s own behaviour, left alone rather than papered over.**
    `None` there is *unexpressed*, not *safe*: **measured**,
    `CAST(3000000000::bigint AS integer)` raises `22003 integer out of
    range` on `w80b-pg`, yet `cannot_become` has no match arm for
    `Exact::Integer -> Exact::Integer` at all (only `Exact::Numeric` and
    `Approx` sources are covered), so it falls through to its catch-all
    `None`. Building the unguarded `CAST` here can raise, and the probe
    runner reports that by name — issue #253's own finding, applied to a
    pair this PR cannot close. This project's declared failure mode is
    doing the wrong thing *silently*; a probe that is present and loud is
    preferred over one silently narrowed to skip a pair with no evidence
    behind the skip, and a whole-key skip for this pair would have thrown
    away the working check for every table whose `bigint` values all fit
    `integer` — the same regression this entry exists to name. The
    `cannot_become` gap itself is filed separately (issue #429): it
    predates this PR, it also affects the `AlterColumnType` change's own
    conversion probe on this same pair, and closing it needs its own
    measurement matrix across every `Exact::Integer` narrowing, not only
    the one this issue happened to need.

    `types::narrowing_cast_cannot_overflow`, the strict/scale-aware,
    `numeric`-only type-level predicate an earlier round of this same PR
    built and measured, is retired: nothing in this design consults a
    type-level "can this pair ever raise" answer any more, only the
    row-level one `cannot_become` already gave. Its doc comment recorded
    two real, hard-won measurements worth keeping here instead: `CAST(
    999.99::numeric(5,2) AS numeric(4,1))` — equal `int_digits`, `3 -> 3` —
    raises `22003 numeric field overflow`, detail "A field with precision
    4, scale 1 must round to an absolute value less than 10^3", while the
    same cast on `12.34` succeeds as `12.3`; a type-level predicate that
    once admitted that pair by a non-strict comparison would have passed
    any fixture whose rows happened to be small. `cannot_become`'s own
    bounded-numeric-target arm asks the equivalent, per-row question
    directly — round the value to the target's scale and compare against
    the bound — so this shape is now answered without a second predicate to
    keep in sync with the first (issue #253).

    **The guarded probe says so.** Issue #253 asked that a probe skipped for
    this reason name the fact in its own description; that request went
    unmet through the whole-key-skip design, because a probe never built has
    no description to carry it (the reasoning behind #270, which this
    shape was compared against and then retracted from once the skip it
    named stopped existing). Under this design the probe is always built,
    and its count now means something narrower than it used to — "orphans
    among the rows whose conversion cannot fail" rather than "orphans" — so
    `planned_key_probes` appends a clause to the probe's own description
    wherever a guard actually excludes something, naming the
    `AlterColumnType` conversion probe as the one that counts what this one
    does not. A probe with nothing to exclude carries no such clause: the
    count still means exactly what it always did.

    *Amended by [DEC-3439.1](data/pre-delete.md#dec-3439-1): the delete probe takes no
    key this plan adds, and
    `a_key_this_plan_adds_on_a_column_it_retypes_compares_the_converted_values`
    was removed with that simulation. The per-row exclusion stays in the
    constraint probes, where
    `narrowing_projection_keeps_added_foreign_key_checks_for_fitting_rows`
    pins it.*

<a id="decision-462"></a>

462. **An identity increment must fit PostgreSQL's directional sequence span
     (issue #181).** The existing identity check already uses the sequence's
     own default bounds: `1..=type_max` when ascending, `type_min..=-1` when
     descending. It now refuses an increment whose magnitude exceeds the
     difference between those endpoints. Equality is allowed: measured on
     PostgreSQL 18.6, `smallint` starting at 1 by 32766 produces 1 and 32767,
     and starting at -1 by -32767 produces -1 and -32768. The corresponding
     integer and bigint boundaries work in both directions too.

     PostgreSQL accepts larger increments at `CREATE TABLE` and stores them
     unchanged; the second insert then fails with sequence exhaustion
     (`2200H`) for every valid seed. This is an explicit data-path validation
     rule requested by #181, not a claim that the engine rejects or silently
     rewrites the declaration (decision 266). The diagnostic says which step,
     type, bounds and usable span caused the refusal. It does not narrow the
     seed rule: a seed at an endpoint with an ordinary increment stays legal.

     Arithmetic widens to i128 before subtraction or absolute value, so the
     model's i64 minimum increment is refused without overflow. Unit cases
     cover all three integer types, both directions, aliases and endpoints.
     CLI tests pin refusal before connecting and bootstrap the six exact-span
     boundaries, insert two generated rows and verify convergence. Reverting
     the span check makes the new refusal regressions fail.

<a id="decision-476"></a>

476. **A planned PostgreSQL key gets a collation compatibility probe even when
     its row values cannot be projected.** A foreign key between different
     collation OIDs is rejected when either collation is nondeterministic,
     including an empty child table and two separate collation objects with
     identical provider and locale settings. Orphan counts cannot detect this
     metadata condition (issue #234); SPEC 7.5 asks before the first statement.

     The probe covers every column pair in both `AddForeignKey` and a created
     table's keys. Stored columns use `pg_attribute` under their pre-rename
     names. Created, added and retyped columns use `pg_type.typcollation`:
     measured on PostgreSQL 18.6, `ALTER COLUMN ... TYPE varchar(20)` resets a
     text column's explicit collation to the type default. Retaining the old
     OID would refuse valid plans. Missing catalog metadata returns an unreadable
     count, distinct from compatibility; a noncollatable column's OID zero is
     known metadata. Row-projection failures do not suppress this independent
     check. Live tests compare 25 collation pairs with actual constraint DDL
     and cover renames, new columns, created tables, retypes and missing objects.

     Superseded by DEC-3442.14: the rule is PostgreSQL 18's and wrong on 16.

<a id="decision-478"></a>

478. **Connected PostgreSQL estimates own their catalog provenance.** The
     operator reads the plan's table and column names; catalog shape queries
     must read the original names. The old table-only translation left the
     column caller-supplied, so renaming and retyping an indexed column, or
     tightening one with a validated CHECK, lost its unknown estimate
     (issues #267 and #347). Collect the whole plan's column renames by UID
     before estimating, and remove the column argument from `against`.
     The CLI consumes this same representation without reconstructing names;
     original change indices and per-statement strategies remain intact.

     A created table has a distinct source variant with no catalog name to
     query (issue #296). Resolve table provenance by UID before associating
     declared names with it: a new table can reuse an existing table's old
     name, but the existing table's rename still measures its own UID. A
     rename followed by creation in declaration history, deployed together,
     demonstrates the difference on the engine. Missing existing objects
     remain unknown; created objects retain their static cost with no row
     count, because intervening planned inserts need not leave them empty.

     This extends 409's name separation without changing 399/430's boundary:
     estimates stay outside correctness risk, saved artifacts and checksums.
     Index-expression coverage, CHECK lifecycle and other cost refinements
     remain their own questions; no expression is parsed to infer a proof.

<a id="decision-479"></a>

479. **Nullability scans follow the statement and its surviving CHECKs.**
     A type change can carry a nullability tightening in the same ALTER TABLE
     (ADR-0011 Amendment 1). Its `SET NOT NULL` still scans when the type's
     widening rewrites nothing: the live regression measures 100,000 rows
     beside a plain widening's zero, with both relfilenodes unchanged (#271).

     A validated CHECK covering that column is a possible proof, not an
     expression this tool interprets (SPEC §8.2). The existing named regression
     `a_check_the_engine_may_prove_the_column_from_takes_the_scan_back_to_unknown`
     measures ordinary / validated proof / NOT VALID at 100,000 / 0 / 100,000
     rows. Only Reads becomes unknown; known Rewrite and Lock answers survive.
     A non-proving CHECK beside a folded tightening also stays unknown (#292).

     CHECK lifetime is the executed plan prefix, unlike the whole-plan catalog
     spelling map (478). Estimates carry earlier CHECK removals through table
     renames and keep newly created identities separate. The connected query
     excludes those names before selecting a candidate, so another surviving
     CHECK remains visible; a future drop or another table's drop cannot hide
     it. The canonical replacement plan adds its new CHECK after tightening,
     so the old catalog CHECK cannot supply that statement's proof (#291).

     Constraint names travel as a bound JSON array, preserving arbitrary
     identifier spelling without a separator convention or SQL interpolation.
     This refines advisory estimates only: 399/430's correctness-risk, approval
     and saved-artifact/checksum boundaries remain intact.

<a id="decision-480"></a>

480. **Narrowing projections exclude unconvertible rows, not whole keys.**
     `rows_after` supplies the post-plan rows to UNIQUE, unique-index, primary-key
     and added-FK probes. Its old `TypeChangeRisk::Safe` gate lost all of those
     questions when a column narrowed, including fitting rows and conversions
     that only round (#281, #424). The narrower type-level predicate originally
     proposed for #281 would still lose fitting rows of a pair that can raise;
     #424's updated row-level design and 449's `cannot_become` predicate keep
     those rows testable without adding another type catalogue.

     Stored branches and unchanged cells in updated rows carry an exclusion
     over the same raw value the projection casts. Inserted and explicitly
     updated cells already have their final declared type; they keep their
     ordinary projection. A predicate that is unknown on NULL is not a failed
     conversion: `IS NOT TRUE` retains that row for the primary-key NULL probe.
     No excluded value is replaced by a fabricated NULL. The existing type
     conversion probe still counts and names values the ALTER cannot accept.

     The exclusion alone is not an evaluation barrier. Live duplicate, orphan
     and updated-row probes all raised with a flat WHERE: PostgreSQL pushed the
     outer NULL test or key comparison beside the guard. An `OFFSET 0` fence
     around each guarded projection branch keeps that comparison above the
     exclusion. Unguarded and literal branches need no fence. This is confined
     to `rows_after`; #435's separate `planned_key_probes` aliases remain their
     own issue.

     The live matrix measures rounding collisions, fitting and overflowing
     rows on each FK side, NULLs, composite keys, planned inserts/updates and
     renamed catalog spellings. Duplicate counts name affected rows (375):
     `1.04` and `1.00` becoming `1.0` count two rows, not one group. The connected
     CLI regression uses a sequence-backed DDL witness, whose increments
     survive rollback, to prove refusal before statement one and successful
     reuse of the approved plan after the offending row is removed.

<a id="decision-493"></a>

493. **Unicode conversion probes measure the capacity ALTER enforces.**
    SQL Server's `nchar(n)`, `nvarchar(n)` and `sysname` capacities count UTF-16
    units, while `LEN` under an SC collation counts an astral surrogate pair
    once. Measure the unbounded `nvarchar(max)` conversion with
    `DATALENGTH(RTRIM(...))` against twice the target bound; the unbounded
    conversion avoids measuring an already truncated result, and trimming
    preserves ALTER's acceptance of trailing U+0020 spaces. Keep the target
    `TRY_CONVERT(...) IS NULL` test alongside capacity, so conversion validity
    does not disappear when a bounded Unicode target takes this branch.

    Bounded binary and varbinary sources have a different truncation rule. Measured
    on SQL Server, 258 bytes encoding 129 ordinary Unicode characters are
    refused by ALTER to `sysname`, while 200 bytes encoding 100 characters fit.
    A suffix of zero bytes beyond the 256-byte capacity may be discarded, but
    a suffix encoding a Unicode space may not. Inspect that binary suffix with
    `SUBSTRING(...) <> 0x`: SQL Server's binary comparison zero-pads its shorter
    operand, accepting only an all-zero suffix. This also handles fixed binary
    padding and odd-length suffixes without confusing source bytes with target
    character counts. In contrast, `varbinary(max)` follows the converted-text
    rule: a trailing Unicode space may be discarded, but a trailing zero unit
    may not. It therefore uses the unbounded Unicode measurement above. No
    catalog collation lookup or source mutation is needed.

    The live matrix compares every generated probe with the actual ALTER for
    all three Unicode targets, SC and UTF8 character sources, legacy ntext,
    binary/varbinary/max sources, ordinary numeric conversion, exact capacities,
    supplementary characters, spaces, zero padding, odd bytes, empty values
    and NULL. An oversized value is refused with 2628; accepted padding stays
    unblocked. Existing non-Unicode code-page probes, unbounded targets,
    timestamp refusal and static risk classification keep their boundaries.

<a id="decision-515"></a>

515. **A retype asks the catalog for the keys standing on its column, not only
     for the keys the plan drops (issue #503).**

     `key_drop_blockers` was built around a key *removal*: a `SetPrimaryKey`,
     `DropUnique` or `DropIndex` gives it something to ask the catalog about,
     and it names the foreign keys bound to that index (460). A bounded
     `varchar`/`nvarchar`/`varbinary` widening keeps its key and its index, so
     such a plan carries no removal at all — and the differ's own retype
     maintenance recreates only the foreign keys inside the managed projection,
     because that projection is the recorded schema. A key held by a table this
     project does not declare is therefore in nobody's list, and the first thing
     that notices it is the engine.

     Measured on 17.0.4075.5: widening `varchar(10)` to `varchar(20)` on a
     column an undeclared child references fails with 5074 naming the
     constraint, followed by 4922; the child's own column fails the same way,
     and the same column with no key on it widens. So the check now also takes
     every `AlterColumnType` whose dialect answer demands foreign keys removed
     (`RetypeDependents::foreign_keys`), and asks `sys.foreign_key_columns` for
     the keys that reference that column *and* the keys that column is part of
     — both refuse — minus everything the plan removes before it. What is left
     is named and refused during connected planning and again before apply,
     through the path the key side already uses; nothing is added to the
     approved plan, and no change is ever synthesized for the unmanaged table.

     **The name asked about is the environment's, not the declarations'.** A
     `RenameColumn` is `order_key` 3 and an `AlterColumnType` 9, so by the time
     the statement runs the column has its declared name — but this check runs
     before any statement. The reversal walks the plan backwards by the
     column's *uid* rather than by name, because a plan may rename two columns
     into each other's names and a name-matched walk can follow the wrong one.
     An absent column is a failed read and refuses, exactly as an absent key
     does; the table half already stops at `stored_key_table` for a table this
     plan creates.

     **PostgreSQL needs none of this.** Measured on 18.6, the same widening
     under the same external foreign key succeeds — the engine rebuilds the
     constraint itself. What it refuses is a type the key cannot be implemented
     over at all (`varchar` to `integer`), which is an incompatibility rather
     than a dependency standing in the way, and is not what this check is for.

<a id="decision-516"></a>

516. **The guard a narrowing key's probe carries is the condition of a `CASE`,
     not a conjunct beside the `CAST` it protects (issue #435).**

     A key whose referenced column this plan narrows compares through a `CAST`
     that can raise, and the row it would raise on is excluded with `AND NOT
     (<guard>)` (449). On the two parent aliases — the row a delete targets
     (`p`) and every row that survives it (`q`) — that exclusion sat in the
     same flat `WHERE`-clause conjunct list as the `CAST`, and a conjunct is
     not a barrier: PostgreSQL orders the quals of one clause by cost.

     **Measured on 18.6.** With the guard written first and made the costlier
     of the two, the plan came back reordered — `Filter: (((c)::integer = 7)
     AND (NOT pricey(c)))` — and the query raised `integer out of range` on a
     row the guard was there to keep it away from. Written through a `CASE`
     whose condition is the guard, the same query answers. A probe that raises
     is reported as *unchecked* rather than as a violation, and `apply`
     proceeds, so the failure is silent in the direction that matters.

     Today's guards are cheap builtins and today's plans order safely; the
     change is that the order stops being the planner's to choose. This repo
     has been here before: DECISIONS 324 records a cast folded to planning time
     ahead of its `pg_input_is_valid` guard, fenced with `OFFSET 0`. The orphan
     probe beside this one still uses that fence, which is why the two shapes
     differ — the fence suits a subquery's target list, the `CASE` suits an
     expression in a `WHERE`.

     **The exclusion stays a separate term.** A guarded row must be *absent*
     from the comparison, not merely compare as `NULL`, which already means
     something else in this query (449): a parent row that silently stopped
     matching every child would over-count every child pointing at it.

     **The child side is left alone**, and measured rather than assumed. Its
     guard is not a sibling of the `CAST` but of the whole `EXISTS` the `CAST`
     sits inside, and on 18.6 that `EXISTS` is pulled up into a join whose
     condition carries the cast — evaluated after the scan filter that carries
     the guard. Measured: the same fixture answers rather than raising.

<a id="dec-399-1"></a>

**DEC-399.1. Planned risks come from the selected dialect's `change_risks`, and
`Change::intrinsic_risks` is kept only as the dialect-free default (#399;
closes the gap DECISIONS 433 left to #343).** DECISIONS 433 recorded that the
model's `Change::intrinsic_risks` read every dialect's defaults by SQL Server's
identifier boundary. It called that a known gap and left it to #343. #397 closed
it with the parameterized shape DECISIONS 433 and ADR-0011 Amendment 2 had
already established for `normalize_definition` and the dependency scans:

- `Change::intrinsic_risks_with(continues_ident)` takes the boundary.
- `Dialect::change_risks` calls it with the engine's own
  `Lexicon::identifier_continues` and adds the type-change risk.
- Both halves that have to agree ask the one `Dialect::change_risks`: the
  differ, which sets each `PlannedChange`'s risks (`pbps_diff::diff`), and
  saved-plan validation, which re-derives them and refuses a plan whose file
  says otherwise (`validate_saved_plan`). A plan cannot be classified by one
  rule and checked by another. Every change a connected planner adds after the
  diff is classified the same way, for the same reason (DEC-314.1).

`Change::intrinsic_risks()` and `PlannedChange::new` keep SQL Server's boundary
as their default. That is an API-compatibility role for dialect-free callers,
not the classification any plan is saved with: every change that reaches a
saved plan has its risks overwritten by the selected dialect's answer before
the plan is written. The historical entry (433) keeps its wording, and this
entry records that the gap is closed. Pinned by
`required_add_risks_follow_the_dialects_identifier_boundary` and
`planned_required_add_uses_postgres_default_identifier_boundaries` in
`crates/pbps-pg/src/lib.rs` (planning), and by
`saved_add_column_risks_use_the_selected_dialect_and_reject_edits` in
`crates/pbps-cli/src/main.rs` (saved-plan validation).

<a id="dec-415-1"></a>

**DEC-415.1. A PostgreSQL temporal type's precision change is estimated as a
rebuild only when the precision narrows, and an omitted precision is the
engine's 6 (#415).** Admitting temporal precision (#130, #414) made
`timestamp(3) -> timestamp(6)` and its family reachable. The estimator's
`rewrites` had no arm for them, so every such change fell through to
`Rewrite::Yes`, an answer nobody had measured. ADR-0012 §3–4 ask for the
engine's own answer.

Measured on 18.6 and 16.15, with `pg_class.relfilenode` compared before and
after each `ALTER COLUMN … TYPE`:

- the four types are `time`, `timetz`, `timestamp` and `timestamptz`;
- every ordered pair of an omitted precision and `(0)`..`(6)` was tried;
- each pair ran on an empty table and on a populated one;
- that is 512 statements, all accepted, and the two engines answered
  identically.

The rule has no exception. The table is rebuilt exactly when the target
precision is below the source's, counting an omitted precision as 6. So
`timestamp -> timestamp(6)` is free in both directions, and
`timestamp -> timestamp(5)` rebuilds. Populated and empty tables agree: the
rewrite is a property of the statement.

The column's indexes were measured with it. The altered column carried both
a plain index and a primary key's. Each index's `relfilenode` moved in exactly
the 216 narrowing statements, and in none of the 296 that hold or widen the
precision, on both engines. So the index side of ADR-0012's boundary needs no
new answer. `against` takes an indexed column's estimate back to unknown only
where the table is rebuilt, which drags the index along. A widening that
rebuilds nothing rebuilds no index either, and its `No` stands.

The estimator now answers this family by that rule, for the same base only. A
change into another base keeps its existing answer, including the
session-dependent `timestamp -> timestamptz`. `TypeChangeRisk` is untouched,
because cost stays apart from correctness (DECISIONS 399). The live suite
re-measures the whole matrix and holds the estimate to every statement, so
the rule cannot go stale without a red build.

<a id="dec-419-1"></a>

**DEC-419.1. Narrowing `timestamp` or `timestamptz` precision gets no count
and no extra refusal, although a value at the very top of the range rounds to
one the engine will not re-read (#419).** Measured on 18.6 and 16.15, with the
same results on both, for `timestamp(6)` and `timestamptz(6)` narrowed to
every precision 0 through 5, under `UTC`, `Pacific/Kiritimati` and
`America/Adak`:
- **Every `ALTER` succeeds.** Nothing is refused at the upper bound, at the
  half-rounding threshold, or at the BC lower bound.
- **Rounding carries past the upper bound.** A value within half a unit of the
  bound (`23:59:59.5` at precision 0, `.95` at 1, up to `.999995` at 5, on
  `294276-12-31`) is stored as `294277-01-01 00:00:00`, rendered in the session
  zone for `timestamptz`. That text is then refused as a literal with
  `timestamp out of range`.
- **Nothing else loses the round trip.** One microsecond below each threshold,
  the value keeps its day and round-trips, and so does the BC lower bound.

There is no count because SPEC §15 counts what the engine refuses, and the
engine refuses nothing here. A predicate that labelled these rows "would fail"
would report a failure the `ALTER` does not have. There is no extra refusal
either. Every precision reduction is already in the `narrowing` class, so it
passes the gate only with `--allow narrowing`, which is the place where lost
fractional seconds are accepted. The carried value is also loud rather than
silent: a later statement that spells it as a literal fails on the engine. The
live fixture `timestamp_precision_narrowing_rounds_past_the_upper_bound_without_refusing`
pins both sides of each threshold and the lower bound. If a release starts
refusing, it fails there, and a count then belongs in the probes.

<a id="dec-605-1"></a>

**DEC-605.1. Adding an identity column rebuilds the table and reaches every
row, which narrows Decision 401's "`ADD COLUMN` reads nothing" (#605).**
Decision 401 and ADR-0012 Amendment 2's scan table were measured on plain and
literal-default additions. An identity addition is different, although it
too carries no explicit default: the sequence backfills a value into every
stored row. Measured on PostgreSQL 18.6 and 16.15, `ADD COLUMN d int
GENERATED ALWAYS AS IDENTITY` changes the table's `relfilenode`, even when
the table is empty, and every populated row receives its own sequence value.
`pbps_pg::estimate` therefore answers `Rewrite::Yes` and `Reads::EveryRow`
for it. Plain and literal-default additions stay metadata-only, and an
expression default stays `unknown` (DECISIONS 403). Decision 401 keeps its
text and number; this entry is the correction. The unit test
`adding_an_identity_backfills_rows_without_an_explicit_default` and the live
`the_estimate_says_what_the_engine_does_about_rebuilding_the_table` pin both
sides, with the plain and literal-default additions as negative controls.

<a id="dec-1167-1"></a>

**DEC-1167.1. A PostgreSQL array column is `T[]`: an array marker on its
element type, not a rank. An element change is taken only where every element
keeps its value (#1167).**

Measured on 16.15 and 18.6, with identical results:

- `int[3]`, `int[][]`, `integer ARRAY[4]` and `_int4` all read back as
  `integer[]`, with `attndims` of 1, 2, 1 and 0. Neither a declared size nor a
  dimension count is enforced. Element typmods are kept, a modifier inside the
  name included: `timestamp(3) with time zone[]`.
- Every element type change rewrites the table, the widenings a scalar takes in
  place included: `integer[]→bigint[]`, `varchar(10)[]→varchar(20)[]` and
  `numeric(10,2)[]→numeric(12,2)[]` each gave the table a new `relfilenode`.

**The model.** `ColumnType` carries one array marker. A declaration writes
`T[]`. The other spellings are refused by name, because they would read back as
`T[]` and so be either rewritten silently or drift forever. Scalars serialize
exactly as before. A routine's argument is a `RoutineArg`, not a `ColumnType`,
so routine signatures are untouched. The reader keeps a type only where it
parses and normalizes back to itself. So an array of an element pbps cannot
name, such as a quoted `"char"` or a user-defined type (#1523), stays a named
limitation and is never read as a scalar.

**Changes.** An array keeps its element's risk class. A change between a
scalar and an array is `Incompatible`, and the emitter refuses it for the
`USING` it would need (ADR-0012 §5). The emitter also refuses an element change
that is not `Safe`. Narrowing needs element-wise probes over NULL arrays, NULL
elements, empty arrays, nondefault bounds and shape, and none count them yet,
so the narrowing probe is not built for an array at all. The plan's note says
the change is refused rather than counted. The estimate is a rewrite that reads
every row under `AccessExclusiveLock`.

**Rows.** `data:` on a table with an array column is refused. A row's `Value`
is scalar, and an array's equality includes its bounds (`'[0:1]={1,2}'` is not
`'{1,2}'`), so rows beside an array wait for a codec of their own.

**SQL Server** refuses an array type by name, rather than reading `int[]` as
`int`.

**Every check that reads a type's base name was audited for arrays once**
(#1525 review), because an array's base is its element's.
- An identity on `integer[]` is refused.
- So is a GIN index over `jsonb[]`, in validation and in the reader, which
  leaves one out.
- A default whose meaning depends on the session is held to the same rule for
  an array of such elements, which is right as it stands.
- The row reader refuses a table with an array column by name, before any
  query. So does `pull --data`, which reads rows before any `data:` is
  declared, rather than reading `{1,2}` as a malformed integer.
- Every other check is behind an array test already: the estimate, the risk
  classification and the probe.

<a id="dec-1631-1"></a>

**DEC-1631.1. A PostgreSQL `serial` is held as its integer type and a
sequence the column owns, declared `type: serial`, and read back as one only
where it is exactly the shape `serial` makes (#1631).**

Amends DECISIONS 227. `serial` is still not a type: what changed is that the
loader no longer passes it to the dialect as one. In the model it is one more
exclusive value source, `ValueSource::Sequence`, beside a default, an identity
and a generation expression, so a `serial` with any of those is a second
source, refused by name. `type: serial`, `serial4`,
`bigserial`, `serial8`, `smallserial` and `serial2`, as the column's whole
bare type, load as `integer`, `bigint` or `smallint` with an `OwnedSequence
{start, increment, name}`, and that is what the reader builds from the
catalog. So the declared column and the read-back one are the same value, and
DECISIONS 227's phantom change cannot arise. A `serial` reaching the dialect
as a type (`serial[]`) is still refused.

Measured on 16.15 and 18.6:

- `serial` makes the column `NOT NULL`, a sequence `AS` the column's type in
  the table's schema and persistence, with cache 1, no cycle and the
  type's positive bounds, a default exactly `nextval('<seq>'::regclass)`, and
  an `a` dependency of the sequence on the column. So the model's column is
  `NOT NULL`, with `nullable:` left out or `false`; `nullable: true` is
  refused, since a NULL in it is a row the sequence was never asked for. The
  reader holds a column as a `serial` only where every one of those holds,
  its sequence is used by no other default, and the table is not
  partitioned (a partition
  carries its own copy of the parent's default, so the parent's sequence is
  called twice; #1893). Anything else,
  a shared sequence, one the column does not own, or another schema, stays
  the raw default it is, with the sequence named, as before. A cache, bounds
  and a cycle were named too, and are held since DEC-1921.1.
- `ADD COLUMN` with a `nextval` default rewrites the table and numbers the
  stored rows from the sequence's start by its increment. The emitter creates
  the sequence by name with `START WITH` and `INCREMENT BY` first, then the
  column with that default, then `ALTER SEQUENCE … OWNED BY`, all in one
  statement. Writing `serial` in the DDL could not carry the start, which an
  added column numbers its rows from. `OWNED BY` needs the sequence and the
  table to have one owner, and `CREATE SEQUENCE` gives the sequence to the
  running role, so for a table that already exists the sequence is given to
  the table's owner first, read from the catalog at apply time, as the
  engine's own `serial` does. Measured on 16 and 18: without it, a superuser
  or a member of the owning role was refused. The estimate is a rewrite, and the pre-flight treats the
  backfill as the identity's: a value no probe can evaluate.
- Dropping the table or the column drops an owned sequence with it, so the
  plan has nothing to drop.

**The name** is held only where it is not the generated `<table>_<column>_seq`,
and compared only where both sides give one. A rename keeps the sequence's
name, so the generated one stops matching without anything having changed.
That makes a missing name mean two things. In a read it is the name the
engine generated under the table and column read, so it is known, and a base
read from the database or a recorded snapshot is named in full before the
differ compares it. In a declaration, and so in a git baseline, it is not
known: the sequence may carry a name an earlier table generated, so a later
pull's name for it is no change. A declared name equal to the generated one
is refused as redundant. A declared name is claimed in the declarations'
namespace, after every claim the engine retries, since it never retries
this one. An unnamed sequence claims nothing there: the name its table and
column would generate may be no sequence's after a rename, and claiming it
refused a table declared under it. The name a plan creates one under is the
connected plan's to claim (#1899).

**Refused**, each by name:

- A start or increment outside an identity's bounds for the type, a nullable
  `serial`, one beside a `default:`, `identity:` or `generated:`, one on a
  partitioned table or partition, and a type no `serial` stands for.
- Adding, removing or changing the sequence of a kept column, and retyping a
  kept `serial`. These are #1889's: a sequence added to a column that holds
  values starts where it may meet them, and one left behind by a retype keeps
  its old type's bounds. Creating a table and adding a column are supported.

  *Amended by [DEC-1889.1](#dec-1889-1): each is planned now, as one
  change that continues past the column's values.*
- A `serial` added to an `UNLOGGED` table, whose persistence the change does
  not carry.
- A `data:` block keyed by a `serial`, for DECISIONS 321's reason: a pinned
  key leaves the sequence behind, and the application's next insert fails.
  A `serial` beside the key is the engine's to number, as an identity is
  (DECISIONS 94): a row that sets it is refused, every row leaves it out, and
  the row reader never reads it. Read and held to an omission instead, an
  inserted row is held to NULL where the sequence wrote a number, and the
  apply rolls back (`a_data_block_beside_a_serial_leaves_it_to_the_sequence`).
- A `serial` on SQL Server, whose form is `identity:`.

**Kept distinct from identity.** A role with `INSERT` alone cannot insert
into a `serial` column (ADR-0010 §7), and a column with a default cannot be
given an identity in place, so a pulled `serial` is never rewritten as an
identity. A role's `INSERT` on the table does not yet carry the sequence
grant it needs, and a pulled sequence grant is still reported (#1892). The
CDC effect of numbering a populated table's rows, which logical decoding does
not see, is #1890.

The live `a_serial_round_trips_and_numbers_the_rows_it_is_added_to` pins the
round trip on both versions, the numbering of an added column, and the
shared and unowned sequences as negative cases.

<a id="dec-1775-1"></a>

**DEC-1775.1. Preflight projects the prefix before each statement; the shared
walk records facts and the dialect interprets them.** The checksum-pinned
change list supplies the boundary, rather than a second copy of the planner's
sort classes. `PlanFacts` in `pbps-dialect` borrows `PlanNames` and classifies
every `Change` exhaustively once. `before(k)` contains steps `[0, k)`;
`before(len)` is the whole-plan endpoint, including for an empty plan. A
removal keeps the stored identity resolved at its own step (DEC-1770.1).
Column additions and retypes remain separate events: retaining only the latest
one would lose a backfill followed by a conversion.

Row writes share tuple bookkeeping, unknown assignments, gone-key unions and
omission classification. SQL literal readers, assignment conversion,
collation, added-column backfill and PostgreSQL partition reach remain in the
dialects. In particular, PostgreSQL backfills a nullable added column's default;
SQL Server does not (decision 171). Each probe materializes its prefix only
when it needs engine state, so changes with no probe do not repeatedly build
row projections and no plan-sized snapshots are retained at every boundary.

Measured on SQL Server and PostgreSQL 18/16: a NOT NULL statement before the
update that fills a NULL must count that NULL; the reverse order counts zero
and succeeds. A PostgreSQL parent tightening before an attach must not count
the unattached child's NULL, while a tightening after it must. The old
whole-plan projection gave the opposite answers in these cases. The live
`tightening_reads_prior_writes_and_never_future_writes` and
`tightening_sees_an_attached_child_only_after_the_attach` fail with the
whole-plan projection restored and pass with positional reads.
`an_attach_cannot_borrow_a_later_detachs_empty_range` also measures that a
DEFAULT partition's rows remain range blockers until its detach has run.

The current statement still owns its simultaneous effects: a DELETE removes
its target's self-reference, and a CREATE's inline foreign keys see the
columns it defines. Neither requires making later statements visible.
A foreign key added after a row deletion validates that deletion at the key's
own step. Its current definition is explicit input to the dialect's planned-key
checks; it is not inserted into the prefix as if already installed. This keeps
the existing converted-value, backfill, survivor and unreadable-child guards
without making a future key visible to an earlier DELETE. Measured on
PostgreSQL 18/16, repairing the child between DELETE and ADD FOREIGN KEY makes
the key succeed, while the same repair after ADD does not:
`a_new_key_validates_writes_before_its_own_step_and_never_after_it`.

The extraction was first checked against 192 existing preflight reports with
byte-identical SQL and diagnostics before changing the read boundaries.

*Amended by [DEC-3439.1](data/pre-delete.md#dec-3439-1): on PostgreSQL the delete probe
takes no key the plan adds, and
`a_new_key_validates_writes_before_its_own_step_and_never_after_it` was removed
with that simulation.*

<a id="dec-1977-1"></a>

**DEC-1977.1. A delete owns its row's removal at its probe boundary.**

`PlanFacts::before(step)` excludes the current statement. Keep that boundary
for names, columns, defaults and preceding writes; overlay the current DELETE
on the row projection used by its probes. The target cannot remain a surviving
parent or a referencing child, including a reference introduced by an earlier
update to that same row. `RowWrites::delete` records the removal and discards
that row's earlier assignments and unknown-value evidence. Both dialects use
the same operation for preceding deletes and for the current delete, replacing
the separate SQL fragments that excluded only the stored self-reference.
Other rows' assignments and unknowns remain visible.

Measured on PostgreSQL 18/16, adding a NO ACTION key and then deleting its
referenced parent counted zero while the engine refused: the target was still
its own surviving parent. A preceding repair permits the delete; the same
repair after it does not. Planned keys are also retired when their own DROP
runs. Keeping an already dropped key after fixing the survivor projection
would refuse a valid delete; a later key with the same name must participate
again. Constraint names therefore remain raw facts on `Event::AddForeignKey`.

Measured on SQL Server and PostgreSQL 18/16, updating a row from a reference to
another row into a self-reference and then deleting it counted one while the
engine accepted. A second referencing row counted two instead of one. Clearing
the deleted row's earlier writes makes these counts zero and one respectively.
`a_catalog_key_counts_only_references_that_survive_the_current_delete` runs the
same cases against both dialects; PostgreSQL also checks planned keys in
`a_planned_key_counts_only_references_that_survive_the_current_delete`.
`a_new_key_validates_writes_before_its_own_step_and_never_after_it` retains the
before/after key controls and checks the DELETE boundary and retired keys.
Name reads never move past the current statement, and later repairs remain
invisible. Conversion, collation, backfill and key comparison stay engine-owned.

*Amended by [DEC-3439.1](data/pre-delete.md#dec-3439-1): the two PostgreSQL planned-key
tests named here,
`a_planned_key_counts_only_references_that_survive_the_current_delete` and
`a_new_key_validates_writes_before_its_own_step_and_never_after_it`, were
removed with the simulation.
`a_catalog_key_counts_only_references_that_survive_the_current_delete` still
pins the rule for stored keys on both engines.*

<a id="dec-1634-1"></a>

**DEC-1634.1. `inet`, `cidr`, `macaddr`, `tsvector` and `xml` are PostgreSQL
column types: `cidr -> inet` is `Safe`, `inet -> cidr` narrows and has a probe,
each of the five into a string narrows, every other pair is `Incompatible`, and
every write and the read scope pin `xmloption = content` (#1634).**

Before this a column of one of them was read as opaque with a limitation, and
the emitter then raised `postgres has no type inet` (`UnknownType`) for the
table, which stopped the GitLab measurement of #1616. It was a catalogue gap and
nothing else: row values are read with `CAST(… AS text)`, defaults through any
`::type`, generated expressions are carried verbatim, and the resolver already
listed all five output functions. Everything is in `types.rs`, modelled on
`uuid`, plus one pair in `estimate.rs` and the pin.

**The catalogue.** Five rows, `ArgShape::None`. Measured on 16.15 and 18.6:
none takes a modifier or has an alias, and `format_type` spells each by its bare
name. They are also in `CATALOG_NAMES`, so `NULL::pg_catalog.inet` is the
default the engine keeps, and the routine-argument fold now reads `_inet` as
`inet[]` as the catalog does. `Family` gets `Inet { cidr }`, `MacAddr`,
`TsVector` and `Xml`; none may be `Unknown`, because both the to-text arm of
`change_risk` and the length probe's allow-list key on that.

**The classes**, from `pg_cast` on both versions and a 25-by-25 matrix of
`ALTER … TYPE` on an empty table (the live matrix now holds them):

| Change | Engine | Class |
|---|---|---|
| `cidr -> inet` | implicit, binary-coercible | `Safe` |
| `inet -> cidr` | assignment, function | `Narrowing`, with a probe |
| any of the five -> `text`, `varchar(n)`, `char(n)` | assignment (the string casts every type has) | `Narrowing` |
| `text`, `varchar`, `char` -> any of the five | none, or explicit only | `Incompatible` |
| every other pair | none | `Incompatible` |

`macaddr` and `tsvector` appear in `pg_cast` not at all, and `xml` only to
strings; the strings are reached by I/O conversion, which is an assignment
cast. A change between two of them is therefore never "no change": the diff
compares normalized types, they are different types, and `change_risk`
short-circuits only on equality.

**`inet -> cidr` has a probe although it does not raise.** Measured, the
`ALTER` succeeds and `10.0.0.1/8` becomes `10.0.0.0/8`, `2001:db8::1/64`
becomes `2001:db8::/64`: the host bits are cleared and nothing says so, and two
addresses of one network become one value, which a key or a join then treats as
the same. The narrowings `preflight` leaves without a probe (a `numeric`
scale, a float into an integer) have no row to point at, only a precision lost
on nearly every row; here the rows that change are exactly the rows one
comparison names, `a <> a::cidr::inet`
(measured: false for `10.0.0.0/8`, a `/32`, `::1` and `NULL`, true for the two
above). So `cannot_become` answers it, the apply stops before the first
statement on a count, and the class stays `Narrowing` so the gate still asks.
It is the one narrowing that does not raise which is counted, and only because
the predicate is exact. `cidr -> inet` has none: nothing moves.

**The length probe is accurate for all five**, so they enter
`renders_alike_under_the_pins`. Measured, `ALTER … TYPE varchar(n)` stores the
same string as `::text` (`10.0.0.1` is `10.0.0.1/32`, a `tsvector` is its sorted,
quoted lexemes), `varchar(L)` is accepted and `varchar(L - 1)` refused at the
rendered length `L` for each. None of their output functions reads a pinned
setting; in particular `xml_out` ignores `xmloption`, which decides what
*input* is read as.

**Rewrites.** Measured with `relfilenode`, `cidr -> inet`, `xml -> text` and
`xml -> character varying` rewrite nothing, and `xml -> character varying(n)`,
`xml -> character(n)`, `inet -> cidr` and every other string target do. The
first two are binary-coercible casts with no length check; all three are on
`estimate.rs`'s free list. The issue's assessment named only the first, and the live
estimate matrix refused the estimate for the other two until they were listed.

**`xmloption = content` is a pin.** It is the parser class of DECISIONS 267: a
setting that decides what declared text means. Measured, `'abc'::xml` and
`'<a/><b/>'::xml` are accepted under `content` and are `invalid XML document`
under `document`, so the same `DEFAULT` or row is a valid plan from one session
and a refusal from another; a fragment is the ordinary case. `content` reads
every document and every fragment, so it never refuses what `document` takes,
and a text both accept is stored as the same value: `xml` is therefore not on
`emit::SETTING_SENSITIVE`, whose rule is that the same characters mean
different values.
The server's default is already `content`, which is why nothing failed before:
only a database or role that set the other would. It is in the write pins
(`session_pins`, so the framing, staged and resumed writes and every rendered
script) and in the canonical read scope, because the spelling check
`pg_input_is_valid(v.s, 'xml')` runs there and must judge a cell as the apply
will store it. `flow_pg`'s hostile-session script and its staged variant now set
`xmloption=document` and declare an `xml` default of a fragment.

**Left out, and reported.** `macaddr8` stays opaque with its limitation (its
casts to and from `macaddr` are implicit, and `macaddr8 -> macaddr` can fail at
run time, so it needs its own arms and a probe). A GIN index over a `tsvector`
stays a limitation, because it changes the published index text (DEC-1169.1):
#1984. `gist` over `inet` is left out too. `xml` has no `=`, so a key or a btree
over it is refused by the engine (42704) exactly as `json` is, and pbps's own
key probes are reached only in that refused case; the live key test now holds
`xml` beside `json`. A generated `tsvector`
(`to_tsvector('english'::regconfig, body)`) already works: created under the
empty `search_path` it reads back as exactly that, and the one-argument
`to_tsvector(body)` is refused by the engine as not immutable, so pbps adds no
rule for it.

Pinned by `the_five_added_types_are_classified_by_the_casts_the_engine_has`,
`only_inet_into_cidr_counts_the_rows_whose_host_bits_would_be_cleared`, the
live `inet_into_cidr_is_a_narrowing_whose_probe_counts_the_rows_with_host_bits`,
`inet_cidr_macaddr_tsvector_and_xml_columns_pull_recreate_and_repull_to_an_empty_plan`,
`a_declared_xml_or_network_value_is_read_under_the_pins_and_not_the_sessions_xmloption`
and the extended matrix, spelling, estimate and key tests.


<a id="dec-1889-1"></a>

**DEC-1889.1. A PostgreSQL column's numbering source, an identity or an owned
sequence, is put on, taken off, retuned or converted in place by one change,
and one put on continues past the values the column holds (#1889).**

Amends DECISIONS 5 and DEC-1631.1 on PostgreSQL. SQL Server has no `ALTER`
for an identity, and there DECISIONS 5 stands.

`AlterColumnNumbering` carries the column's source before and after: an
identity or an owned sequence on at least one side, and on the other one of
them or nothing. A plain default given up for a number, or taken in place of
one, is an `AlterColumnDefault` beside it, so it is ordered as every default
is: set after a retype to a type only the new one holds, and after the
functions it calls (#1930 review). To or from generated still has no
in-place form (DEC-1168.1). Neither has a kept source whose increment changes
sign: its sequence keeps the bounds of the direction it was made for, which
a start in the other refuses, and is refused by name
(`NumberingDirectionChange`). The change is one statement, a `DO` block, because a
staged apply checkpoints between statements, and a checkpoint between giving
up the old source and installing the new one, or between installing it and
moving it past the column's values, leaves a column that numbers into the
rows it holds.

**Where it continues.** Measured on 16 and 18, a source put on a column that
holds values starts at its declared start, where it meets them; and neither
`RESTART`-free form of a retune moves the counter. So a source put on, alone
or by conversion, is set (`setval`) to the greatest of the declared start,
the column's greatest value plus the increment, and for a conversion that
counts the same way the old source's next number; for a negative increment,
the least of the mirror values. An old source counting the other way says
nothing of where the new one goes, and one step past its exhausted counter
is past its type (#1930 review). The declared start stays the sequence's `START WITH`, so the next
plan reads the start it declared and is empty: the start is a floor, and a
start above the column's values is honoured exactly. Moving the sequence by
hand after the change, as the obvious alternative leaves it, has a gap in
which a row can arrive and collide, and a step that can be forgotten.

This is not what ADR-0013 §2 refused. DECISIONS 321 found six obstacles to
advancing a sequence past rows a plan pinned, and they are the obstacles of
a sequence that outlives the statement: a `nextval` walks past any lock, an
allocation cannot be recalled, an advance survives a rollback. Here the
table is locked `ACCESS EXCLUSIVE` first, so every value read is in the
table or rolled back, and the sequence moved is always one the block itself
created, so a rollback takes the move with it. A sequence that cycles is
held since DEC-1921.1, but never under a key, so its wrap cannot reach a
value the block continued past.

**The plan text does not depend on the data.** The block computes the
continuation at apply time, so an offline `plan` and `plan --db` give the
same plan. A connected plan's cost report says where numbering continues
where a b-tree index leads with the column, in one index probe (a hash or
BRIN index gives no ordered probe); without one it
says the apply reads it, since the read would scan every row. The pre-flight
counts the values too near the type's bound for numbering to continue past
them, which would otherwise refuse the `setval` mid-apply. For a conversion
that counts the same way it also reads the old counter: called, its next
number is `last_value + increment`, computed in `numeric`, and past the new
source's bound it leaves nothing to continue at. A counter this login cannot
read is counted as exhausted, as for a bound moved in place, and a retype the
plan makes first leaves the change unchecked (#2005). Pinned by the live
`a_conversion_past_an_exhausted_counter_is_refused_before_apply`, on 16 and
18.

**The gate**, `numbering`, asks only for the changes that can make a writer
working today fail:

| Change | Gated | Why |
|---|---|---|
| An owned sequence put on | no | A writer supplying its own value still can, and the sequence starts past it. A writer leaving the column out needs `USAGE` on the new sequence (ADR-0010 §7). On a column with no source, no such writer works today. One relying on a plain default the sequence replaces is that default's change, ungated as every default dropped is, and its grant is #1892's. |
| An identity put on | yes | pbps's identity is `GENERATED ALWAYS`: an insert supplying a value is refused (measured: "cannot insert a non-DEFAULT value"). |
| Owned sequence → identity | yes | The same refusal, and the sequence's name goes, so `nextval('<seq>')` and a grant on it break. |
| Identity → owned sequence | yes | A writer leaving the column to the identity needed no privilege. The sequence is a grantable object the identity was not, and without `USAGE` on it that insert fails (ADR-0010 §7, #1930 review). |
| A source given up | yes | An insert relying on the source fails `NOT NULL`. |
| Start or increment changed | no | Without `RESTART`, no number already issued is issued again; a changed start affects only a rebuilt table. |
| A known sequence name changed | `rename` | The default reaches it by oid, but a caller by name loses it, as a renamed table's do. |

A conversion is one change, not a removal and an addition: the counter has
to cross from the old source to the new inside one statement.

An identity put on always follows its column's tightening, which the engine
requires. Where the plan inserts rows into the table, both stay in class 9,
ahead of the inserts, instead of the tightening following the rows as it
otherwise would (#1367): a declared row never writes an identity column, so
it takes its number once the identity is on. Where the plan only updates or
deletes the table's rows, both follow them, at the end of the deletes'
class, because a delete may remove the rows holding NULL (#1930 review).
Where it both deletes and inserts them, the deletes, the tightening, the
identity and then the table's inserts run in that order, all at the end of
the deletes' class. Another table's rows referencing that table would then
be written before the rows they may reference, so they are refused by name
(`RowsReferenceLateIdentityRows`), and the row changes go in a plan of
their own first. A key the plan adds itself, a created table's among them,
is added after every row, so it refuses nothing.

An owned sequence given up, renamed, or turned into an identity on a column
the plan neither tightens (so already `NOT NULL`) nor retypes (the identity
takes the column's type when added), goes at the end of class 6, before the
tables and columns this plan creates, one of which may take its name; none
needs a class-9 change first. Among them, a rename to a name another frees
follows it, down the chain. A cycle of renames has no such order and is
refused by name at diff time (`SequenceRenameCycle`), as a table or column
rename cycle is (DEC-541.1, DEC-1966.1), not left to the engine mid-apply
(#1930 review).

A `serial` put on follows the table's deletes as an identity does, without
the tightening: it continues past the values left, and the greatest may be
one a delete removes (#1930 review). The bound probe is reported unchecked for a table whose
rows the plan deletes, since the values stored now are not all the ones
the numbering reads.

**Order.** In class 9, a source given up, and an identity turned into a
sequence, go first, at −3: measured, `DROP NOT NULL` on an identity column
is refused ("is an identity column"), and a plain default taking a
sequence's place is set at 0, after the statement that drops the old one.
Every other numbering change goes last, at +2: an identity is put only on a
column already `NOT NULL` ("must be declared NOT NULL before identity can be
added"), and a sequence is created or moved `AS` the type the column ends
with, so after the tightening and the retype (ORDERING.md).

**A retype under a kept `serial`** moves its sequence with `ALTER SEQUENCE
… AS`: measured, the engine moves an identity's sequence with its column and
leaves an owned sequence's at the old type, which the reader then no longer
holds as a `serial`.

**Found, not named.** The sequence a column has is found by its dependency on
the column (`pg_get_serial_sequence`), not by a name the plan holds, which a
base that never saw the sequence renamed does not know (DEC-1631.1). A name
changes only where both sides give one. Every read of pbps's own runs on the
empty path under the catalog's operators (DEC-1564.1), and a sequence put on
a table another role owns is given to that role first, as an added `serial`'s
is (DEC-1631.1).

**Refused, each by name:** a numbering change on a partitioned table or a
partition, whose partitions each carry their parent's source (#1681, #1893);
an owned sequence put on an `UNLOGGED` table, since it is created logged
(DEC-1631.1); and a nullable identity or `serial`, by validation. A
sequence's min, max, cycle and cache, named limitations here, are held since
DEC-1921.1.

The live `numbering_sources_change_in_place_and_continue_past_the_rows`
pins every kind on 16 and 18, the continuation from values, from a
conversion's counter and counting down, the gate, and the cost report;
`a_serial_added_to_another_roles_table_is_that_roles` pins the owner and
the operators.

<a id="dec-1921-1"></a>

**DEC-1921.1. A PostgreSQL identity's or owned sequence's bounds, cycle and
cache are declared, read back and changed in place, and only a change that
ends the numbers sooner is gated (#1921).**

Amends DEC-1631.1 and DEC-1889.1, which left them named limitations: a
column whose sequence had any of them pulled as a raw default, or as an
identity that read back with the engine's defaults, and could not be
declared at all.

**Declared.** `identity:` takes the `[seed, increment]` pair or a mapping
`{seed, increment, min, max, cycle, cache}`; a `serial`'s `sequence:` takes
`min`, `max`, `cycle` and `cache` beside `start`, `increment` and `name`.
The pair stays the spelling of an identity with none of them, and the
writer keeps it. Each option left out is the engine's own, so the model
holds `None`, not a number: measured on 16 and 18, a retype moves a default
bound with the type and keeps an explicit one, which `None` reproduces and a
stored number would not. Spelling the default (`min: 1` counting up, a
`cache: 1`) is refused with "leave out", so one sequence has one
declaration and a pull of it plans to nothing.

**Read** only where the engine made the sequence: an identity's sequence
altered `AS` another type than its column's has that type's bounds, which
read as declared would let a retune through that the engine refuses. It is
named, and reads back with the engine's defaults, as before.

**Validated** against what the engine refuses or reads back otherwise: a
bound outside the type, bounds that do not cross (`min < max`), a start
outside the declared bounds (the engine's `START value … cannot be less than
MINVALUE`, against the bounds the declaration sets rather than the type's),
and a cache below 2. **A cycle under a key is refused,** naming the primary
key, unique constraint or unique index: measured, once a cycling sequence
wraps, the next insert fails as a duplicate key, so on a key a cycle only
trades "reached maximum value" for a later and less clear failure. A unique
index whose key is an expression naming the column, such as `(id + 0)`, is
sometimes a key too. Measured on 18: under `(id + 0)` the wrap fails as a
duplicate key, and under `NULLIF(id, id)`, which is always NULL and so never
a duplicate under the default `NULLS DISTINCT`, it does not. Which one an
expression is takes reading it, and the model does not parse expressions.
So such an index refuses nothing: `validate` notes it as not checked, naming
the column and the index. The expression names the column by the rules a
stored body is read with (literals and comments are not names). Refusing it
would refuse a valid plan (#2014, maintainer's choice on its review).
On a column under no key it is accepted. SQL Server's `IDENTITY` has only a seed
and an increment, and refuses every option by name.

**Changed in place.** A create, an added column and a source put on write
the options into the `CREATE SEQUENCE` or the identity clause. A source
that cycles, continued past its bound by the values or the old counter,
starts at its other bound, as `nextval` would, rather than having `setval`
refused; nothing it reaches again can collide, since a cycle is never under
a key. The continuation is computed in `numeric`, so a step past
the end of `bigint` is a number to wrap, not an overflow. A retune
writes only the options that change, a returning one as `NO MINVALUE`, `NO
MAXVALUE`, `NO CYCLE` or `CACHE 1`, which measured reset each to the
engine's own; a retune of start or increment alone reads as before. No new
change kind or pass: options travel on `CreateTable`, `AddColumn` and
`AlterColumnNumbering` (#1776). One rank: a kept identity on a column this
plan narrows is retuned first in class 9, before the retype. Measured on 16
and 18, the engine moves an identity's sequence with its column and refuses
the retype while a bound set for the wider type stands; an identity's
column is an integer, so a retype that is not safe narrows, and bounds
declared for the narrower type fit the wider. A widening keeps the retype
first, where the old bounds fit (ORDERING.md).

**Gated** (maintainer, 2026-10-14) as `numbering` only where a writer
working today fails sooner: with a non-cycling destination, the bound the
sequence counts toward set or lowered (raised, counting down), or its cycle
turned off. A tightened bound with a cycling destination only wraps sooner
and is not gated. A bound raised or removed, the other bound, a cycle turned
on, and a cache changed are not gated either: none can fail an insert that
succeeds now. The counter probe below still checks a bound moved while
cycling, since the engine refuses one its counter is already past.

**Probed.** Measured, the engine refuses a bound the counter is already
past (`RESTART value (10) cannot be greater than MAXVALUE (5)`), mid-apply.
The pre-flight counts a kept source whose bounds move with its counter
outside them. The counter the engine checks is the stored `last_value`,
called or not: `setval(…, false)`, which a source put on by this tool
leaves, moves it with no call, so `pg_sequence_last_value` (NULL until
called) and the start are both wrong readings. The probe reads the sequence
itself through `query_to_xml`, as the other counts do, and one this session
may not `SELECT` counts as in the way (DECISIONS 335). A source put on now
continues up to its declared bound, not the type's, and the values probe
counts against that; one that cycles has nothing in its way.
Both read the counter or the values before apply, which no earlier change
in a plan moves: a column has one numbering change, and no statement a plan
runs before it calls the sequence.

Plan format 40, state 24 and schema set 46 carry the options; an older
build would read them and drop them.

Pinned by `sequence_options_round_trip_and_a_counter_past_a_new_bound_is_counted`
(live, 16 and 18: read back, created, put on and retuned, the gate, the
counter probe, an unreadable counter, the engine's refusal, the next plan
empty), `what_the_model_cannot_hold_is_named_and_never_silently_dropped`,
`sequence_options_the_engine_refuses_or_reads_back_otherwise_are_refused`,
`a_cycling_sequence_under_a_key_is_refused_naming_the_key`,
`a_retune_is_gated_only_where_its_numbers_end_sooner`,
`sequence_options_are_created_and_retuned_only_where_they_change`,
`sequence_options_round_trip_and_an_identity_keeps_its_pair_without_them`,
`an_identity_holds_its_sequences_bounds_cycle_and_cache` and
`an_identity_with_sequence_options_is_refused_on_sql_server`.

<a id="dec-2217-1"></a>

**DEC-2217.1. A partitioned parent's owned sequence is held as a serial when
its other callers are only same-column, same-text partition defaults.**
(#2217; extends DEC-1631.1)

Measured on PostgreSQL 16 and 18: `CREATE TABLE p (id bigserial, v integer)
PARTITION BY RANGE (v)` owns one sequence. Each `CREATE TABLE ... PARTITION
OF p` copies the parent's default into its own `pg_attrdef`, with its own
normal dependency on that sequence. Inserts through the parent and directly
into a partition created this way number from the same sequence. Attaching
an ordinary table whose column has no default does not give it one: inserts
through the parent still number, but direct inserts into that partition fail
its NOT NULL. `ALTER TABLE p ADD COLUMN n serial` gives every partition the
new default, including that attached table.

The catalog's serial-user count excludes only defaults on partitions in the
owning parent's tree, for the same column name and with exactly the parent's
`pg_get_expr` text. Every other DEC-1631.1 shape check stays. A shared call
from an ordinary table, another column, or different text still counts; a
partition's default on another sequence stays a limitation. Matching copies
stay the parent's under DEC-1578.1 and produce no limitation: otherwise
DEC-2072.1 would leave the whole tree out of a pull. A partition declares no
serial or columns of its own. Validation admits a serial on a partitioned
parent; creation uses the ordinary table's sequence-before-table and
`OWNED BY`-after-table statement, before the engine copies the default into
its partitions. No model or saved-format change is needed.

A partition may override that serial's default with an ordinary default of
its own, held on `PartitionOf::columns` under DEC-1578.1. Measured on 16.15
and 18.6, both `PARTITION OF p (id DEFAULT 0)` at create and `ALTER TABLE p1
ALTER COLUMN id SET DEFAULT 0` afterward are accepted. A direct insert takes
0 without advancing the parent's sequence; an insert through the parent
still takes its next sequence value, even when routed to that partition.
Validation therefore allows an own default under a serial parent, and the
partition emitter's existing post-create `SET DEFAULT` recreates it. The
identity refusal stays: on 18 that post-create `SET DEFAULT` is refused for
an identity column; an inline default is accepted but direct inserts still
take the identity's value instead. A serial's ordinary default has neither
restriction.

This is #1893 part A, read and create. Part B (#2218) leaves attaching a
table without the parent's serial default for its own change. DEC-2219.1
extends this to adding or dropping a serial column on an existing
partitioned parent, retuning it, and changing between a serial and no source
or a plain default. Identity changes retain the #1681 refusal.

Pinned by `a_partitioned_parents_serial_holds_only_its_same_column_same_text_copies`,
`a_serial_that_is_nullable_defaulted_on_a_partition_or_misnamed_is_refused`,
`a_created_partitioned_parent_owns_its_serial_and_its_partition_owns_none`,
`a_standing_parents_serial_changes_plan_but_identity_conversions_are_refused`,
`a_partitions_own_default_can_override_a_serial_but_not_an_identity`
and, live on 16 and 18,
`a_partitioned_parents_serial_round_trips_without_partition_drift` (SQL-created
tree, connected create into an empty database, empty next plan, byte-identical
re-pull, numbered inserts, a partition's own non-sequence default used only
by direct inserts, shared and differing-default limitations, and the
measured attach/add behavior). Restoring the old reader restriction makes
the live test fail.

<a id="dec-2218-1"></a>

**DEC-2218.1. Attaching a table without its serial parent's default restores
the same fallback as a plain-default parent.** (#2218; #1893 part B)

Measured on PostgreSQL 16 and 18: `PARTITION OF` copies a `bigserial`
parent's `nextval` default, but `ATTACH PARTITION` of an ordinary table
without a default does not. Inserts through the parent still number from
its sequence; direct inserts into the attached partition fail NOT NULL.
So pbps's attach sets that missing copy, unless the partition declares an
own default. Removing an own default later restores the same fallback.
An identity keeps its existing rules, and a table owning a sequence of its
own is not treated as an unnumbered table to attach.

The differ asks the dialect for an owned sequence's default. PostgreSQL's
emitter computes the name through `owned_sequence` and `generated_name`,
including truncation or an explicit `sequence: {name: ...}`, and quotes the
qualified sequence in `pg_catalog.nextval(...::regclass)`. The concrete
expression travels in the existing `SetPartitionDefault::fallback` string,
as a plain default does. Neither the Change shape nor any saved format
changes; the dialect-neutral differ computes no PostgreSQL name or SQL.

Pull keeps DEC-1578.1's tree predicate unchanged. A live partition without
its parent's default leaves the whole tree out, naming the parent and
every partition, for serial and plain-default parents alike. External
partitions remain unmanaged under DEC-1533.1: pbps sets nothing on them.
The reader applies that same predicate before external handover, so
`pull --partitions-external` naming either missing-copy parent refuses it
as no partitioned parent by that name that pull keeps. External does not
bypass the existing plain-default limitation.

Pinned by
`an_attached_partition_takes_its_serial_parents_default_unless_it_declares_its_own`
(dialect-supplied attach and restored fallback, own-default and identity
negatives),
`a_partitions_serial_fallback_calls_its_parents_generated_or_explicit_sequence`
(generated, truncated and explicit names, quoting, own-default precedence
and default removal), and, live on 16 and 18,
`an_attached_partition_takes_its_serial_parents_default_on_both_servers`
(managed parent creation, SQL-created table attached by a plan, numbered
direct inserts, empty next plan, clean verify, own-default removal, and
whole-tree pull and external refusals for serial and plain defaults).

<a id="dec-2219-1"></a>

**DEC-2219.1. A standing partitioned parent's serial changes recurse into
all its partitions, and declared own defaults are restored afterward.**
(#2219; #1893 part C; extends DEC-2217.1)

Measured on PostgreSQL 16 and 18 with populated partitions, one created by
`PARTITION OF` and one ordinary table attached afterward: `ADD COLUMN n
bigserial` gives both the parent's `nextval` default and numbers their
existing rows. Retuning that sequence with `MAXVALUE 1000` keeps numbering.
The parent's `DROP DEFAULT` and `SET DEFAULT nextval(...)` recurse into both
partitions, overwriting an own default (DEC-1578.1). `DROP COLUMN` takes the
owned sequence with it. Identity inheritance differs: adding an identity
after giving up a serial reaches the partitions on 18, restarting below
existing values, but does not reach them on 16, where direct inserts fail
NOT NULL.

The differ therefore admits adding a serial column, retuning its options,
giving it up for no source or a plain default, putting it on a column with
no source or a plain default, and dropping its column. The existing
`AddColumn`, `AlterColumnNumbering`, `AlterColumnDefault` and `DropColumn`
carry these changes; there is no new change kind, sort class or reordering
pass. A source put on retains DEC-1889.1's locked continuation past the
column's MAX (MIN counting down), whose parent read includes every
partition's rows. Engine recursion covers external partitions as well
(DEC-1533.1); pbps declares and changes none of their own defaults. The
drop-blocker probe likewise counts the defaults that recursive `DROP COLUMN`
or a serial's `DROP DEFAULT` removes before `DROP SEQUENCE`, matching
partition columns by name rather than attribute number. Dependencies outside
the tree still block the drop.

`diff_partition_columns` restores a declared partition's own default after
the parent's change, including a new serial column and numbering changes.
The existing parent-column classification includes numbering changes, both
for that ordering and for the unchanged #1692 refusal of a parent's column
change beside an attach, detach or partition drop. The existing later rank
for a partition's own default follows numbering changes as it follows plain
default changes. A serial on a partition itself stays refused. Every
identity change on a partitioned table or partition, including either
direction of serial/identity conversion, retains
`NumberingChangeOnPartitionedTable`, naming #1681. No producer of
`SerialChangeOnPartitionedParent` remains, so that variant is removed.

Tests: `a_standing_parents_serial_changes_restore_its_partitions_own_default`
covers every admitted change, external parents, restored own defaults,
unchanged declarations, identity conversions and the attach/detach/drop
same-plan negatives.
`a_standing_parents_serial_changes_plan_but_identity_conversions_are_refused`
covers the PostgreSQL plans and named conversion refusals. Live on 16 and
18, `a_standing_parents_serial_changes_reach_every_partition_on_both_servers`
applies every change to declared, plan-attached and external partitions,
re-plans to nothing and verifies cleanly after each apply, checks direct and
parent-routed writers, restores own defaults, continues beyond rows in the
attached and external partitions, confirms source and column removal, and
refuses an identity conversion by name and a sequence dependency outside
the partition tree.

<a id="dec-1172-3"></a>

**DEC-1172.3. A row count filtered by active row security is unchecked.**
(#1172 PR C.) PostgreSQL counting probes ask `row_security_active` in the
executing session for every relation they read; a foreign-key count asks both
ends. An active filter returns a NULL count, which the existing pre-flight
reader reports as unchecked, never passed. The count SQL stays text until the
guard permits it: a plain CASE subquery is still planned and can constant-fold
an immutable policy function even when its count is skipped. Measured on both
versions, the plain form advanced a sequence from such a function; delayed
compilation through query_to_xml did not. Catalog compatibility questions
remain checkable. Existing hidden-child delete refusals remain stronger than
this fallback. pbps never sets `row_security = off` or changes principal to
make a count look complete. Measured on PostgreSQL 16.15 and 18.6: a hidden
NULL gave a zero count, while SET NOT NULL still refused it; a hidden primary
key duplicate still refused INSERT. Owner bypass, FORCE and NOINHERIT owner
membership make the session's effective answer necessary, rather than the
catalog's enabled flag. The engine enforces constraints transactionally when
pre-flight cannot prove them (SPEC §7.5).

<a id="dec-1523-1"></a>

**DEC-1523.1. PostgreSQL columns reference existing enums, domains and standalone composites, scalar or array.** pbps manages no type lifecycle and refuses retypes, row data and partition keys over references. Measured on 16 and 18, ADD COLUMN evaluates domain CHECKs on NULL but no attributes, elements or bounds of a NULL container. Its gate judges potential input code and requires trusted owners throughout the path, including code-free enums; `trusted_roles` extends owner trust only (#2046).

<a id="dec-1523-4"></a>

**DEC-1523.4. Added reference columns are checked regardless of row presence.** Measured on 16 and 18, ADD COLUMN evaluates a non-volatile domain default even on an empty table and stores its value in `attmissingval`. Planning, apply, staged steps and resume therefore validate the input path without an emptiness exemption. An empty table whose added column has no default anywhere would run no type code, but the gate refuses it anyway for one rule independent of row presence; `trusted_roles` admits an untrusted owner when the input code is built in.


<a id="dec-2181-1"></a>

**DEC-2181.1. Eligibility belongs to every referenced type's potential input path.** Check construction and the declared type's own DEFAULT for every reference in the baseline, desired schema and carried change types, including inherited partition columns. This covers every change kind, probes, rewrites, generated-expression changes, rebuilds, staged execution and settle without a per-kind execution list. On PostgreSQL 16 and 18 fast defaults evaluate even without rows; PostgreSQL 18 also evaluates domain CHECKs when a generated expression is replaced. Fill shape, row presence and a no-op plan grant no exemption; code-free paths still require trusted owners (DEC-2181.3). Apply requires each recorded baseline reference's pin even when its change carries no type; an omitted pin list cannot erase that reference. `bootstrap --sql` refuses declarations containing references, connected or offline: generation cannot certify the replay target; use connected bootstrap or target-specific plan/apply. This deliberately refuses safe NULL and empty-container cases unless their potential path is eligible; #2155 still classifies fills for default erasure, not admission.

Pinned by `potential_type_paths_are_checked_even_without_an_added_column`, `an_existing_reference_cannot_be_unpinned_from_a_saved_default_change`, `bootstrap_scripts_refuse_type_references_on_postgres_16`, `bootstrap_scripts_refuse_type_references_on_postgres_18` and the live type-reference regressions on 16 and 18.

<a id="dec-2181-4"></a>

**DEC-2181.4. An input-path node needs an execution proof as well as a known layout.** The semantic node match refuses by default. Measured on 16 and 18, I/O coercions reconstruct the target's nested domains, while stored typed constants and relabels do not; array coercions execute their explicit element expression. PostgreSQL 18 SQL/JSON return coercions also run domain checks without an explicit coercion child and remain unreadable until qualified.

Pinned by `io_coercions_execute_nested_checks_and_require_trust_on_postgres_16`, `io_coercions_execute_nested_checks_and_require_trust_on_postgres_18`, `json_return_coercion_runs_a_domain_check_and_is_unreadable_on_postgres_18` and `a_known_node_layout_without_an_execution_proof_is_refused`.

<a id="dec-1898-1"></a>

**DEC-1898.1. A serial's explicitly declared sequence name is a fixed
relation claim in its schema, and an omitted name claims nothing offline.**
Amends DEC-1631.1's namespace implementation: two names created by
`CREATE SEQUENCE` cannot be treated as two implicit first choices that the
engine resolves by suffixing the later one.

Measured on PostgreSQL 16.15 and 18.6: `CREATE SEQUENCE` fails with `42P07`,
`relation "..." already exists`, when its name belongs to another sequence,
a table, a view, an index, or the index backing a named primary key or unique
constraint. The same sequence name in two schemas succeeds. With serial-owned
sequences already taking `t_id_seq` and `t_id_seq1`, creating an identity on
`t.id` instead chooses `t_id_seq2`: its implicit name and fallbacks yield to
existing relations.

`check_index_names_with_sources` claims each explicit `sequence: {name: ...}`
against tables, views, declared indexes, constraint-backed indexes and other
explicit sequence names in that schema, naming both owners on refusal. It
also retains sources beside a rejected column for diagnostic validation.
These fixed names are outside the implicit claimant list: an identity's
first choice or fallback may equal one without refusing the declaration,
while fallback reach still accounts for a fixed name already being taken.
The existing checks for other declared relations meeting generated names
remain in force. Connected `plan --db` already runs the full declaration
check through `deploy::refuse_invalid_declarations`, `declaration_problems`
and `check_index_names_with_sources`. Offline `plan` previously ran none of
these relation-namespace checks. It now calls only `check_fixed_sequence_names`
before resolving identities or writing artifacts, so this change adds only
fixed sequence-name refusals there. Ordinary index collisions remain
previewable offline and refused by connected planning. Both entry points
share the fixed-claim implementation and report the same text once.

An unnamed serial stays unclaimed offline. Renaming its table or column
keeps its old sequence name, so generating a new name from the declaration
would claim a name that may belong to no sequence. A declared serial name
equal to another serial's generated name, including its 63-byte truncation,
therefore remains accepted here. The generated-name collision test from
this issue belongs to #1899's connected check, which knows which columns
the plan actually creates; it is deliberately not implemented offline.

Tests: `declared_serial_sequence_names_are_unique_per_schema_and_name_both_columns`
covers same-table and cross-table duplicates, with different schemas,
different case and omitted names as negatives.
`declared_serial_sequence_names_collide_with_each_declared_relation_kind`
covers tables, views, indexes and both constraint-backed indexes, with checks
and an unnamed serial's generated spelling as negatives.
`diagnostic_serial_sequence_claims_keep_rejected_column_sources` covers
diagnostic recovery. `a_declared_serial_sequence_can_take_an_identitys_first_choice_or_fallback`
covers implicit first choices and fallbacks, plus an unnamed serial's
truncated spelling and a declared table still blocking an identity fallback.
Live on both supported servers,
`duplicate_declared_serial_sequence_names_are_refused_before_planning_on_both_servers`
requires offline and connected `plan` to name both columns, write no plan or
SQL artifact and create no relation, with the same single diagnostic as
`validate`; distinct explicit names still plan. It also keeps ordinary
duplicate indexes previewable offline and refused by connected planning.
`fixed_sequence_checks_exclude_other_collisions_and_share_each_refusal_once`
covers mixed index/sequence collisions and identical, unduplicated diagnostics.
`two_tables_with_one_index_name_are_refused` keeps the offline-preview boundary
covered without a live server.

<a id="dec-1899-1"></a>

**DEC-1899.1. A connected plan claims every serial sequence it creates or
renames at its exact emitted name, without fallback.** An unnamed serial
claims nothing in the declarations (DEC-1631.1, DEC-1898.1), since a kept
column can still own a sequence named before its table or column was
renamed. A `CreateTable` or `AddColumn`, however, always emits a new
`CREATE SEQUENCE`, so its name is known and fixed.

Measured on PostgreSQL 16 and 18: both `CREATE SEQUENCE` and
`ALTER SEQUENCE ... RENAME TO` fail with `42P07` when a sequence, table or
index holds the target name. A table rename followed by a column rename
leaves the owned sequence's name unchanged. Native `serial` creation agrees
with the emitter's generated name at the 63-byte limit, including UTF-8
character boundaries. Once a held target is freed, the same serial creation,
sequence installation or rename plans and applies; a differently named
loose sequence and an explicit alternative sequence name also succeed.

`sequence_names_claimed` uses the existing PostgreSQL
`Dialect::owned_sequence_name`, which calls `emit::owned_sequence`: an
explicit name or the generated name, in the change's table schema, using
the table and column names at that step. `AlterColumnNumbering` claims a
sequence it puts on, including a conversion from identity, and a rename
whose old and new sequence names are both known and differ. A retune, an
omitted name on either side of a kept sequence, a removal and a conversion
to identity claim no fixed sequence target, matching the emitter.

The connected inventory asks for these names among sequences, indexes and
composite types, and separately among tables and views, managed or not.
The namespace replay checks each fixed claim against the occupants still
present and names earlier steps created, naming the sequence and its column.
Later table and index creations meet an earlier sequence claim too. Drops
and moves that already release a name in the replay keep releasing it
before the claim is checked. No new change kind, sort class or reordering
pass is introduced.

The callers retain distinct responsibilities:

- `created_relation_names` combines `relation_names_created` with fixed
  sequence claims for `engine::refuse_created_name_occupants`'s `asked`
  inventory. The existing rebuilt-view exclusion still applies.
- The identity-release loop in `order_carried_moves` keeps using
  `relation_names_created` without sequences: adding them would introduce
  new explicit identity handover edges beyond DEC-1986.1's existing callers.
- The detach effect-closure selection in `order_carried_moves` also keeps
  the existing relation creations; numbering changes and added serial
  columns do not become new participants in that ordering rule.
- `name_clashes` retains those relation creations and separately replays
  fixed sequence claims, including collisions within one plan. Its result
  remains the existing ordering pass's refusal evidence, not a new edge rule.
- The `DetachPartition`-filtered `at_names` call in
  `engine::refuse_created_name_occupants` keeps its existing clone targets.
  A separate extension adds fixed sequence targets to `at_names`, so a
  loose table or view at a sequence target is read even when no schema
  move or detach occurs.

Tests: `serial_claims_use_the_emitted_name_and_leave_ordering_names_unchanged`
compares create/add claims with emitted SQL, including long ASCII and UTF-8
names and renamed spellings; identity is a negative.
`fixed_sequence_claims_meet_catalog_and_planned_relations_after_releases`
covers create/add, installation, identity conversion and rename targets,
catalog and planned occupants, both creation orders, releases, different
schemas, explicit alternatives and kept-source negatives.
`connected_serial_sequence_claims_refuse_occupants_before_ddl_on_both_servers`
measures both servers, requires create/add refusals against loose sequences
and declared generated-name tables before artifacts or DDL, checks numbering
rename/installation against a loose table, and applies the free-name,
alternative-name and same-plan release cases.

<a id="dec-1635-1"></a>

**DEC-1635.1. Enums and domains are shared declared objects with type files and identities.**
A column's qualified `TypeRef` remains the reference spelling; membership in
`Schema.types` distinguishes a managed definition from an external reference.
`ManagedType` holds an enum's ordered values or a domain's column-style base,
NOT NULL, default, named checks and explicit non-base collation. Collations
share qualified identifier parsing with references but retain their own name
type: an underscore prefix is legal for a collation and reserved on a type
reference. Names belong to the containing map. `schema/<schema>.<name>.type.yml` follows the module
file's leading-key rule and the ordinary scalar formatter. The optional
`types` map adds `y_` uids under identity-file version 1, as `roles` did.
State 30 records the definitions; states 6–29 remain readable. Saved plan 48 carries the `types` map in its identity file. Published schema
set 54 adds the two declaration shapes.

PostgreSQL's catalog batch reuses `user_types`' label and constraint readers
inside its existing statement snapshot, excluding extension members and engine
schemas. Definition state excludes OIDs, owners and constraint validation;
the existing reference pin retains those facts. A domain's inherited base
collation is absent, an override is qualified. Per-type definition decode
failures are named type limitations, leaving unrelated objects readable while
a declared counterpart is refused as unrepresentable rather than absent.
Undeclared type limitations remain in the unreadable catalog inventory for connected commands' unmanaged policy, while declared ones belong only to managed limitations.
A catalog base outside the column type catalog, such as `int4range` or
`int4multirange`, is preserved as a
qualified reference, including its array marker. This does not admit range
columns or add range definitions to the model. SQL Server refuses declarations
by name. Composite definitions and ranges stay outside the managed model;
standalone composite references remain admitted, range references refused.
#1523 already lifted the enum/domain column omissions in the catalog and pure
assembler: slice one preserves that admission and adds the type files beside
the tables. Pull preserves existing type identities across recreation. Type
files use the same encoding and pre-write case-collision refusal as other
declarations (DECISIONS 135); diagnostics retain both original file spellings.

Declared definitions now supply checksum-pinned evidence across plan, apply,
staged execution, resume and bootstrap, with bound domain code vetted inside
the applying transaction; see DEC-1635.4. External reference rules are unchanged.

Tests: `declared_types_round_trip_ordered_labels_and_verbatim_domain_text`,
`invalid_type_shapes_and_duplicate_labels_are_refused`,
`two_type_files_cannot_declare_the_same_identity`,
`type_ids_are_optional_under_version_one_and_validate_their_own_namespace`,
`collation_names_keep_sql_identity_without_type_only_restrictions`,
`type_declaration_schema_and_loader_agree_on_kinds_and_unique_labels`,
`missing_type_inventory_is_not_an_empty_catalog`,
`domain_bases_outside_the_column_catalog_remain_qualified_references`,
`a_sql_server_project_refuses_a_declared_type_by_name`, and
`managed_types_and_their_columns_survive_pull_recreation_and_repull` cover the
format, compatibility, negative shapes and catalog projection on 16 and 18.
`existing_enum_domain_and_composite_columns_round_trip_as_scalars_and_arrays`
keeps distinct quoted type identities and pins when one is managed and one is
external. `type_files_differing_only_in_case_refuse_pull_before_any_project_write`
checks DECISIONS 135 on both servers, preserving an empty or existing project.

<a id="dec-1635-2"></a>

**DEC-1635.2. Slice one refuses every managed type difference before emitting a plan.**
A definition added, removed, replaced in kind, or changed in any attribute is
a named refusal saying that lifecycle support arrives in later slices of
#1635. No `Change`, rank, reordering pass or type DDL is introduced. Connected
planning checks type definitions before reference prerequisites, so a missing
declared enum does not become merely a missing column-type error. An equal
definition plans no operation. A retained type uid without a declaration also
refuses: a manual drop followed by a baseline must not let an empty plan
record an identity the database does not hold. A recorded type missing from a
pull's read is a named blocker before any project write, with a catalog
limitation reported as unrepresentable and its reason rather than as absence.
Newly managed live types enter the pinned baseline by their actual definition;
already recorded ones still participate
in drift and read-back movement checks. An undeclared, unrecorded live type
stays unmanaged under the existing ignore/warn/error policy. Offline planning
can compare a git/file baseline, but cannot obtain live proof; a declared type
absent from that baseline is refused, and reference prerequisite restrictions
remain unchanged.

Tests in slice one: `every_type_lifecycle_difference_refuses_a_plan_by_name` covered enum
addition, removal, reorder and rename, domain base, collation, NOT NULL,
default and named-check differences, kind replacement, missing and removed
definitions, and equal-definition negatives.
`type_scope_leaves_unknown_types_to_the_unmanaged_policy` pins ownership scope.
`an_empty_plan_cannot_keep_an_undeclared_type_identity` covers a retained uid
after both the declaration and live definition have disappeared.
`pulled_type_files_converge_and_each_type_change_is_refused_without_sql` runs
pull/recreate/re-pull, equal plans, first-time type adoption through an
unrelated staged column change, and each refusal through the CLI on 16 and
18, requiring that no rejected plan artifact is written.

Lifecycle refusals are superseded by DEC-1635.3. The retained attribute refusals
are now pinned by `type_attribute_changes_remain_refused_by_name` and
`pulled_type_files_converge_and_type_attribute_changes_are_refused_without_sql`.


<a id="dec-1635-3"></a>

**DEC-1635.3. Whole declared types use uid identity, ordinary drop intent and two overlapping PostgreSQL name namespaces.**
CreateType creates an enum or domain, DropType removes it without CASCADE, and
RenameType preserves the uid and dependent columns, including SET SCHEMA before
RENAME. Explicit annotations or recorded intent supply identity. Formatting
retains a pending renamed_from annotation and strips it only after identity
absorption, as for tables and roles. A type drop
requires the same nonblank reason, tombstone and destructive risk approval as a
table drop. Swaps refuse by name. Existing enum label, domain attribute, base
and collation differences still refuse by name with their slice 3/4 boundary.
An unrecorded, undeclared type remains unmanaged. Offline git/file comparison
can preview lifecycle changes and mint identities, but has no target evidence
and cannot make an applicable plan.

Measured on PostgreSQL 16.15 and 18.6, `pg_class.reltype <> 0` is:

| relkind | row type |
|---|---|
| table r, partitioned table p, view v, materialized view m, composite c | yes |
| index i, sequence S | no |

CREATE TYPE beside a same-named index or sequence succeeds; beside a table it
fails. Therefore a type cannot share Relations(schema), which already contains
indexes and sequences. A new Types(schema) slot holds declared types; tables
and views hold both slots, while indexes/sequences hold only Relations.
Catalog composites occupy Types. Live pg_type occupants are checked even when
pg_class has no counterpart; generated array names retain #1503's behavior.
The existing slot machinery orders release/claim handovers, including a dropped
table followed by a same-named type, and checks intermediate move names.

Creation is class 7 before tables, ranked by domain-base depth. Rename is
class 1 with domain-base depth rank; drop is class 18 after defaults, checks and modules, ranked by reverse
baseline domain-base depth so dependent domains disappear first. Typed columns and
domains require their declared type's final incarnation. Drops require the
last dependent table/column/domain to disappear, or the column's final retype.
Those effects and name-slot edges join the existing schedule and shadow
verifier. Type handovers join after_the_rebuilds, including a class-18 type drop
before a class-7 table; type changes do not inherit the old table-less blanket
dependency on every table. No new ordering pass is introduced. ORDERING.md
records all pairs.

Tests: `type_identity_drives_creation_removal_and_rename_while_swaps_refuse`,
`fmt_keeps_a_pending_type_rename_and_removes_only_absorbed_intent`,
`a_created_type_precedes_its_table_in_the_schedule_and_shadow_verifier`,
`a_dropped_type_follows_its_last_table_in_the_schedule_and_shadow_verifier`,
`domain_bases_are_created_first_and_dropped_last_even_when_names_sort_the_other_way`,
`a_type_meets_table_and_view_row_types_but_not_indexes_or_sequences`,
`a_table_to_type_handoff_is_an_existing_slot_edge_and_the_reverse_is_rejected`,
`pg_type_names_refuse_row_types_and_admit_indexes_and_sequences_before_emission`,
and `type_drops_follow_the_last_table_and_table_names_can_handoff_to_types`
cover emission-independent names, both verifier orders and real 16/18 plans.

<a id="dec-1635-4"></a>

**DEC-1635.4. Declared definitions are approved evidence; a domain's bound code is vetted in its creating transaction.**
A saved plan carries each desired type's uid and definition, and the actual
before-definition/name when it exists. The checksum pins this evidence; rename
follows the uid. External references keep DEC-2181's live OID/definition/routine
pins and every existing negative case. Existing declared types keep the same
owner rule, and a newly created type is naturally owned by the deployer; no
owner-trust exception is added. Saved plan 49, state 32 (declared type expression
provenance), and schema set 56 carry these additions.

Plan seals declarations without creating scratch objects or scanning SQL for
code. An enum executes no code. Human and JSON output explicitly defer domain
checks/defaults to apply. Before statements, existing declarations must equal
the recorded before-definition, and new names must be absent after any planned
slot predecessor releases them. Right after each CREATE/ALTER, apply re-reads
the live type in the same transaction. Enum labels and their order compare
exactly. A domain's normalized base type, collation, NOT NULL and CHECK-name
set compare exactly; the default and each check expression compare by presence,
not text, following SPEC §7.6's read-back rule. The statement that ran is the
checksum-pinned plan's text, and another session cannot replace this uncommitted
creation. Security is checked on what was actually bound: the existing
input-path reader vets conbin/typdefaultbin with its built-in-only decoder.
The catalog's deparsed spelling is retained in snapshots and the original in
Declared provenance, as for table expressions. Before-statement drift compares
catalog evidence against the recorded catalog evidence, including expression
text; expression presence is only the declared-versus-read-back comparison.

Domain convergence follows decisions 207 and 208: `Declared.types`, keyed by
qualified type name, retains the applied default and named CHECK texts.
CreateType records its declaration, RenameType moves an existing record, and
DropType forgets it. Rename never invents provenance for an adopted domain.
Bootstrap records authored text; pull/baseline adopt the engine's text without
claiming it was authored. `Declared::overlay` restores only expressions still
present in the verified read-back before type differences are computed. It
does not restore missing defaults/checks or overwrite base, collation, NOT NULL
or names. Layout-only declaration edits remain differences (domain edits are
DEC-1635.8's). The checksum compares unmodified catalog readings
before overlay, so real CHECK/default drift cannot be hidden by provenance.
State 31 adds this record to state 30; older readable states have no domain
record and fall back to engine text, with no migration.

The existing built-in-only decoder and owner check are reused, not copied.
A domain calling a non-built-in function refuses at apply and rolls back the
whole transaction, before dependent statements. This accepted limitation is
explicit; scratch-based plan-time vetting belongs to #2309. Staged type DDL
always opens a transaction and vets before commit; checkpoints record its uid
and current name. Resume checks the checkpoint and re-vets the already-created
type. Immediate bootstrap uses the same executor and trusted roles. Offline
bootstrap SQL admits enums and code-free domains but retains DEC-2181.1's
refusal for domains with checks/defaults, since there is no connection to vet
their bound code. Slices 3/4 can reuse the statement metadata and declared pins.

Tests: `declared_evidence_follows_the_uid_and_records_absence_without_a_catalog_pin`,
`readback_expressions_compare_by_presence_while_structural_fields_compare_exactly`,
`declared_type_bootstrap_scripts_admit_enums_and_refuse_unvetted_domain_code`,
`staged_type_creation_vets_before_commit_and_resume_accepts_a_vetted_step`,
and `declared_type_lifecycles_converge_and_vetting_is_atomic` pin checksum
identity, missing versus existing evidence, full enum/domain/table creation,
convergence, rename/data preservation, before-definition drift and transactional
refusal on PostgreSQL 16/18. DEC-2181's external-reference tests retain their
existing assertions.

Tests: `domain_expression_records_follow_creation_rename_and_drop_without_adopting_text`,
`domain_overlay_restores_only_existing_expressions_and_preserves_catalog_structure`,
`a_version_30_state_keeps_catalog_domain_text_without_a_declaration_record`,
`domain_expression_records_converge_without_masking_layout_changes_or_live_drift`,
and `adopted_domains_and_older_states_keep_engine_expression_text` pin the
declaration record, serialized round-trip and old-state fallback. On both
PostgreSQL 16 and 18, handwritten `VALUE > 0`, `VALUE IN ('a','b')`, and default
`'a'` converge after apply, layout changes remain differences, rename preserves
the authored spelling, and hand-altered CHECKs refuse as drift. Disabling the
domain overlay makes the convergence test fail before the next plan can seal.


<a id="dec-2321-1"></a>

**DEC-2321.1. Type references resolve through the identity map of their own side.**
`pbps-diff::identity::type_refs::TypeResolver` resolves a base reference through
base ids and a desired reference through declared ids. Its explicit
ExternalOrUnrecorded result carries no managed identity and never means absent.
Both execution engines and the CLI may use diff under the existing crate
boundaries; no model or saved-plan field is added. Domain-base remapping,
retained column comparison, executed pin positions and movement guards share
this resolver. Remapping resolves each source once, so rename-chain output
cannot be mistaken for another original name.

A retained dependent must exist on both sides by its own table or type uid,
and its base reference must resolve to the retiring uid. New tables/domains
resolve on the desired side. Retained columns keep their original binding when
a different uid takes the same spelling; an explicit retype to a different
reference can release it. Column identity follows a recorded column rename.
External pin requirements retain their side-specific classification even if a
lifecycle operation on the other side uses the same name. Connected planning
supplies both uid maps to pin collection; carried before/after operation types
retain their source side, and replay reconstructs those maps from approved pins
and uid-bearing operations. CREATE establishes desired identity even when a
bootstrap or per-statement check has no declared pin bundle; an absent type
cannot supply a catalog pin. Row keys resolve in the desired map because their
comparisons run after structural changes. Kept and renamed identities still
require their declared evidence, and a drop carries its checksum-pinned
before-definition under the retiring uid. A missing declaration cannot borrow another uid's
same-named baseline definition. Required declared pins match the uid or an
explicit drop of that uid, including on no-op and resumed paths. The Types name-slot layer and every
scheduling/handover rule remain unchanged (DEC-1964.2, DEC-1635.3).

A DropType and CreateType of different uids at one name produce the advisory
`plan.type-replacement` finding, warning severity, in connected and offline
plan output. Human output uses stderr; JSON carries it in the findings envelope.
It names the type and both uids, explains that identity history does not carry
over, and suggests keeping the original declaration file and uid, editing its
definition there, and using renamed_from for a rename. It also explains what
changes in place under a kept uid: enum labels (#1635 slice 3) and a domain's
NOT NULL, default and checks (slice 4a, DEC-1635.8); a domain's base type and
collation wait for the rebuild (slice 4b).
Rename alone, drop alone and create alone produce no replacement warning.
This never supplies identity intent (SPEC 14.3).

Unit and PostgreSQL 16/18 tests distinguish new and retained table/domain
references, including arrays, preserve rename chains and intermediate-holder
handoffs, and refuse changed live definitions. Warning tests cover both
report channels and all three warning negatives. Each repaired site is checked
by temporarily reverting its behavior with a copy of the file retained aside.

<a id="dec-1635-6"></a>

**DEC-1635.6. Slice 3a adds and explicitly renames enum labels; reference-data and partition-key admission stays in #2346.**
`AddEnumValue` emits ALTER TYPE ADD VALUE, and `RenameEnumValue` emits
ALTER TYPE RENAME VALUE. A label accepts a string or `{name, renamed_from}`;
one-shot intent stays beside Schema, never in its equality. Adding a label
carries no intrinsic risk, as CreateType does. Renaming carries Rename, as
RenameType does, because existing stored values return a different spelling.
With no base definition for its uid, a type is created with its final labels
and ignores label rename hints, like `identity::intent_is_absorbed`; loader
validation still applies.
Both operations use the existing class-7 type subrank and approved ordinal;
whole-type rename stays class 1. Exists/final-type rewrite effects and the
existing schedule place labels before their dependents; no pass is added.

Renames execute while the target is free. PostgreSQL 16.15 and 18.6 accept a
chain with the last destination freed first and reject a direct swap with
"enum label already exists". As for type names, chains work and cycles or
occupied targets refuse by name. After renames, retained labels keep their
relative order. Additions walk the declared order from left to right: AFTER
the previous desired label, BEFORE the first existing label at the start, or
no neighbour for the first label of an empty enum. Each operation carries its
exact intermediate after-definition for per-statement checks, staging and
resume through the side-specific resolver (DEC-2321.1).

The measured BEGIN/ADD VALUE/use results are the same on PG 16.15 and 18.6:

| Use | enum | enum array | domain over enum | Declaration scope |
|---|---|---|---|---|
| Column default | unsafe use refused | unsafe use refused | unsafe use refused | declarable |
| CHECK | unsafe use refused | unsafe use refused | unsafe use refused | declarable |
| Row insert | unsafe use refused | unsafe use refused | unsafe use refused | not declarable today (DEC-1523.1, #2346) |
| LIST partition bound | unsafe use refused | unsafe use refused | unsafe use refused | not declarable today (DEC-1523.1, #2346) |

Creating a domain with its own default or CHECK over an enum or enum array
also refuses, measured on both versions. Views, SQL string-body functions
and SQL BEGIN ATOMIC functions also refuse
same-transaction evaluation. Only the bodies of PL/pgSQL functions and
procedures are deferred until invocation. Their parameter defaults bind at
creation: both cast and uncast defaults using a newly added label refuse with
unsafe use on PG 16.15 and 18.6, including procedure defaults. A PL/pgSQL body
containing the new label with an existing-label parameter default is accepted.
Planning therefore exempts only the AS string or dollar-quoted body, located
with the existing lexicon; quoted labels elsewhere in the definition remain
subject to the same conservative use check, including DEFAULT and = defaults.
Planning refuses the still-declarable uses: column defaults/CHECKs over the
enum, arrays or domains, a domain's own default/CHECK, and created/altered views
or SQL-bodied routines containing the quoted label, plus function/procedure
parameter defaults even when the language is PL/pgSQL. The named remedy is
"apply the label first, then the rest". The ordinary table validation rejects
`data:` on every user-defined reference or array, and rejects reference-valued
partition keys, before this use check can arise. DEC-1523.1 is unchanged;
admitting those surfaces belongs to #2346, not slice 3a.

PostgreSQL stores enum constants by oid, but pbps does not rewrite SQL text
through a label rename. An updated CHECK or default differs from its recorded
declaration and the ordinary diff lists its rebuild or alteration. DropCheck
(class 2) precedes the label rename (class 7); defaults follow in class 9 and
AddCheck in class 13. These statements succeed in one transaction on PG 16.15
and 18.6: renamed labels, unlike newly added values, are usable immediately.
The cost is explicit: AddCheck scans its table under ACCESS EXCLUSIVE until
commit. An engine-typed, scan-free alternative is tracked in #2354.

Connected spelling probes defer defaults and CHECKs by the resolved identity
of an enum whose label this plan renames, including arrays and domains over
it, without reading or reversing their SQL text. The probe view never changes
the declaration used for diffing or recording. The engine enforces statements
at apply; existing post-statement declared-type vetting and closing readback
checks remain in force. No expression provenance is forwarded or invented.
A retained expression that still uses the old label must surface a named
error rather than silently recording a guessed new spelling.

Unannotated label removal and retained-label reordering stay named refusals
with the #1635 slice 3b remedy. Domain alterations stay slice 4. Saved plan 52
is retained because its checksum-pinned change payload now includes the two
label operations and their intermediate definitions. Published schema set 59
admits the YAML label intent. No row codec, contextual table-validation
exception, speculative type inventory, absent-type value deferral, transient
uid or connected value-probe reversal is introduced by this slice.

<a id="dec-2331-1"></a>

**DEC-2331.1. A type change the engine cannot make by itself is made with a
conversion a person recorded, kept in the identity file and pruned by the tool;
pbps never chooses the cast (#2331).** ADR-0012 section 5 refuses `text` to
`integer`, because a cast pbps chose is a transformation nobody declared, and
left the user a two-step remedy that turns one routine change into several
commits and applies. It said the replacement is a declared transformation, not
a flag. This is it, and it is recorded the way a rename is rather than written
in the declarations, because a conversion is one-time per environment: kept in
the YAML it would have to be deleted by hand once every environment moved.

- **The record** is `conversions` in `schema.ids.json`, keyed by the column's
  uid: `from` and `to` as the dialect spells them, `using` verbatim, and the
  `operator` and `allowed_at` of `move-rows`. It follows the column through a
  rename, is reviewed in the merge request, and is in the plan's checksum twice:
  as the identities the plan carries and as `using` on the change.
- **Supplied** by `pbps convert <column> --using <expr>|- [--from <type>]`:
  offline, `from` read from the declarations at `HEAD` unless named, `to` the
  declared type. `-` reads standard input the way #2332 makes `drop --reason -` do:
  UTF-8, one final line ending removed, blank refused before discovery. With a
  terminal `plan` asks for the expression of each change that needs one; the
  example on the prompt is a hint and a blank answer records nothing. Without
  one, and under `plan --check`, it is the error finding
  `plan.conversion-required` carrying the command. No flag of `plan` or `apply`
  can supply it (SPEC 14.3).
- **Consumed** by the differ, and only for a change of that column that is
  exactly `from` to `to`. An environment already on `to` has no such change and
  never reads the record, so each environment applies it once and nothing marks
  it consumed. An environment on another type that needs an expression to get
  there is refused by name with the command to record one for its start; one
  whose engine converts the change itself ignores the record, so an expression
  written for one source type is never applied to another. A column renamed in
  the same plan is refused, because the expression names the column once. One
  record per column: recording another replaces it.
- **Pruned** when identities are written, by `plan` (and `plan --db`, which
  insists the file already says so) and the intent commands: the column's
  declared type is no longer `to`, or the column is gone. `integer` to `text` to
  `integer` therefore never revives an old expression, and an environment still
  on the old type needs a record for the new pair.
- **Vetted, then evaluated, then applied.** The expression runs as the deploying
  role, so it is judged before anything runs it, in the apply, ahead of the
  pre-flight. It is bound against a temporary table holding only the old column,
  wrapped as `CHECK (((<using>) IS NULL) OR true)`, in a transaction that is
  rolled back. The engine keeps the whole tree unsimplified in `conbin` (the user
  function's `funcid` stays, measured on 16 and 18 by the live test), and
  refuses any name but the column's own as a binding error, so `using` may
  reference only the column and the result cannot depend on another column's
  retype. The tree then goes through DEC-2181.1's decoder: no function, operator
  or cast that a role wrote, none on `RUNS_SQL`, no user-defined or domain type.
  DEC-2378.1 adds a pre-binding literal-input check; the bound-tree audit
  stays authoritative for execution (DEC-1635.4). A refusal names the code and
  the SQLSTATE and never the server's text.
- **Applied.** The change is classified `destructive` in addition to whatever
  its pair of types says, through the ordinary `--allow`. The whole expression
  is in the plan, `--sql` and `explain`. The pre-flight evaluates it over every
  stored row, read-only, before the first statement, and a row it cannot convert
  refuses the plan by name with the SQLSTATE and without the server's text,
  which quotes the value; for this probe a failing query is the finding, where
  for every other it is "unchecked". `ALTER COLUMN ... TYPE ... USING` is emitted
  from the record and from nothing else, and the emitter's three refusals (no
  automatic cast, the session zone, an array's elements) do not apply to a
  change that has one. A user-defined type reference still cannot be retyped
  (DEC-1523.1). A column default is taken down and put back around the
  conversion even when its text is unchanged, because the engine cannot cast the
  old default to the result (measured: see the live test).
- **The session zone** (DEC-1916.1) is unchanged. `timestamp` to `timestamptz`
  is allowed with a record; the expression can say `AT TIME ZONE '...'`, and
  without a record the refusal stays, with #1919 open for that case.
- **SQL Server** has no `USING` and converts implicitly, so it records nothing:
  `convert` refuses and a file holding `conversions` is refused by the differ.
  Partition-key columns keep their existing refusal; #2298's rebuild takes the
  expression as its copy projection.

Not decided here and not done: the same conversion for a domain's base type.
The foreign keys on either side of a converted column are DEC-2359.1.

<a id="dec-1635-7"></a>

**DEC-1635.7. Slice 3b removes and reorders enum labels by rebuilding the enum under its uid.**
PostgreSQL has no `DROP VALUE` and no reorder, so a declaration that removes a
label, or changes the relative order of retained ones, plans one
`Change::EnumRebuild` per step instead of refusing (DEC-1635.6 kept its
refusals for this slice). Label renames of the same uid run first as
`RENAME VALUE` on the old type, so every label maps by its final name.
Additions need no step of their own: the replacement is created with the
declared labels.

The sequence, in one transaction or one staged step per statement:

1. `Create`: `CREATE TYPE <tmp> AS ENUM (<declared labels>)`, class 7 after the
   renames. `<tmp>` is `pbps_rebuild_<uid>`, moved on to a suffix when a
   declaration holds the name; a live occupant refuses by name. The Types name
   slot is claimed here and released by the swap.
2. DropCheck, DropForeignKey and DropIndex for what names a retyped column,
   by `Dialect::enum_rebuild_dependents` and the differ's
   `recreate_retyped_dependents` (checks, foreign keys, filtered and
   expression indexes; a partition's own checks and indexes are included),
   and a drop of each default, all from the declaration. Views, SQL bodies and
   triggers over a moved column come down and go back through the existing
   module rebuild (`diff_rebuilding`, `weave`), found by the catalog census.
3. `Retype`: one `ALTER COLUMN .. TYPE <tmp> USING col::text::<tmp>` per
   column, ranked with a retype in class 9 (after the default drops at −2,
   before the restored defaults at 0). A partitioned table is retyped at its
   root once.
4. `Swap`: `DROP TYPE <name>`, `ALTER TYPE <tmp> RENAME TO <name>`, then
   `COMMENT ON TYPE` when the type had one. Class 9 beside the retypes, after
   every retype of its type. The type's comment is read at plan time, carried
   in the plan payload, and written after the rename. The uid in
   `schema.ids.json` never changes.
5. The differ's ordinary AddCheck, AddForeignKey, AddIndex, CreateModule and
   default sets restore everything from the **declaration**, never from catalog
   text; no SQL is rewritten lexically.

`::text::` is the only `USING` pbps writes (ADR-0012 Amendment 5). Each label
maps by name and no value changes.

Measured on PostgreSQL 16.15 and 18.6 (`docs/measurements/enum-rebuild-1635.md`): the retype is refused beside a default, a check, a foreign key between
two enum columns, a partial or expression index, a view or rule, a
`BEGIN ATOMIC` or `RETURN` routine body, a trigger `WHEN` or `UPDATE OF`, a
policy, a generated column reading it, a generated column of the type, a
publication row filter or column list, and a partition's own default; it is
accepted beside plain, unique, primary-key, exclusion, INCLUDE and GIN
indexes, extended statistics, string-bodied SQL routines and PL/pgSQL bodies,
and recurses through partitions and inheritance children. `DROP TYPE` is
refused while a domain, a routine signature, a range type or a composite
attribute uses the type.

| Dependent | Handling |
|---|---|
| default, check, foreign key, partial or expression index | dropped and restored from the declaration |
| view, `BEGIN ATOMIC` or `RETURN` routine, trigger | module rebuild |
| plain index, unique, key, exclusion, statistics, string-bodied routine, PL/pgSQL | the engine |
| policy, generated column, materialized view, rule, publication, composite attribute, domain, routine signature, range, cast, undeclared table | refused by name before any SQL |

Census: every `pg_depend` edge on the type and its array, and every column of
either, is read in the planning transaction and classified. A dependent that is
not in the table above refuses by name, so the engine never aborts mid-plan on
a kind the table does not list. A non-default owner or a non-empty `typacl`
refuses, because the replacement would not keep it. A same-plan table, column
or routine that uses the type, a type renamed in the same plan, and a
partition with its own default for a moved column also refuse by name.

Rows holding a removed label refuse at plan time. Each `Retype` carries the
removed labels as the database stores them, and its probe counts the rows (the
elements, for an array) per table and column; the plan stops with the counts
and nothing runs.

Risk: the new class `type-rebuild`, gated like the others, on every step. The
plan lists each table it rewrites and says each takes an ACCESS EXCLUSIVE lock
and a full rewrite, even for a pure reorder. Cost is not folded into a class
(ADR-0012 §3).

Pins and guards: the create statement certifies no declared type; the swap's
two statements certify the uid at the temporary name and then at its own, as
`SET SCHEMA` and `RENAME` do, so a per-statement check, a staged step or a
resume accepts every intermediate state through the side-specific resolver
(DEC-2321.1). The movement guard allows the temporary type between creation and
swap and requires it absent at the close. Saved plan 53 carries the steps;
published schema set 59 is unchanged (the risk class is a string in every envelope).

Still refused, by name: a domain over the enum (slice 4), a routine signature
using the type (a follow-up issue), `data:` rows and partition keys of the enum
(DEC-1523.1, #2346), and everything the table sends to refusal.

Pull and re-pull keep the live label order; an unchanged type plans nothing.

A dependent module the same plan restates (`AlterModule`) is not handled by that:
restated in place it would run after the retype with the old text still
standing. The census puts it in the rebuilt set like an unchanged one, the plan
is made again, and the differ turns its restatement into a drop before the
retypes and a create from the desired text after the swap; at apply a module
the plan still only restates is refused. A module the plan drops already comes
down in class 0, and a module it creates, or a default, check, key or index it
adds or changes, already runs after the swap (classes 9, 13, 14), so none of
those needed a change. Pinned by
`a_module_the_plan_also_changes_comes_down_before_the_retypes_and_returns_with_its_new_text`
and the live `enum_rebuild_applies_with_*` tests.

The census reads the database before the plan runs, so a table or column the
same plan renames is still under its old name there while the plan's drops of
its default, check and index are written for the names the declarations leave.
Every match of a catalog name against the plan goes through the plan's own
renames first (`Renamed`). A partitioned or inherited column moves with its
root, so what stands on every such column is read, not only on the root's: a
view of a partition's column that shows no enum is still one the retype
aborts on. Pinned by `a_default_the_plan_drops_under_the_names_it_renames_to_is_the_one_the_catalog_has`,
`a_partitions_column_follows_its_root_and_a_plain_table_does_not` and the live
`enum_rebuild_applies_beside_a_table_and_column_rename_*` and
`enum_rebuild_rebuilds_a_view_over_a_partitions_column_*` tests.

A moved column's type is exempt from the checkpoint comparison while the
rebuild runs, since it holds the replacement until the swap names it back. The
exemption is paired with a promise (SPEC §7.6), as every excluded field is:
each `Retype` carries the type the declaration gives the column, and the
closing read holds the column to it, so a session that retypes it in between
leaves the swap finished and the success unrecorded, with the column named.
The restored default, check, key and index are plain `AlterColumnDefault`,
`AddCheck`, `AddForeignKey` and `AddIndex` changes and are held by the
promises and part checks those already carry; a partition's column is its
root's and is moved only with it. Pinned by
`a_rebuilds_retype_promises_its_column_the_final_type_and_no_other_step_promises`,
`a_rebuilds_moved_column_is_held_to_its_final_type_at_the_closing_read` and the
live `enum_rebuild_staged_closing_read_refuses_*` test.

Plan-time probes: each `Retype` is also an event of its column in the preflight
stream (`RebuildEnumColumn`), and the existing retype exemption (`retypes_in`)
covers it. The engine judges a CHECK or an index predicate added beside a
reorder against the replacement's label order, and a stored `happy` fails
`m <= 'ok'` under `[sad, ok, happy]` and passes under `[happy, ok]`, so a probe
over the old order refused a valid plan. The check is skipped as unchecked, as
after any retype, and the engine decides it at apply: a check the stored data
really violates under the new order is refused there, in the apply's
transaction, with the old type standing and no applied state recorded. The event
is not an `AlterColumnType`: the stored labels do not change, so key and
foreign-key probes (equality, order-free) keep running, and the replacement may
carry a name that a rename in the same plan has not yet given the catalog. The
removed-label row count is the `Retype` change's own probe and still runs first,
against the old type. The NOT NULL and unique probes read null-ness and
equality, which the rebuild preserves, and a DEFAULT has no row probe, so none
of them shares the assumption. Pinned by
`an_enum_rebuilds_retype_step_is_an_event_of_its_column_and_no_other_step_is`,
`a_check_beside_an_enum_rebuild_is_not_probed_against_the_old_label_order` and
the live `enum_rebuild_adds_an_order_sensitive_check_*` test.

A column the plan removes is handled, not retyped and not refused: its own
`DropColumn` (class 5) or the `DropTable` of its table (class 6) runs before the
replacement is created (7) and the swap (9), so by the swap nothing of it holds
the old type. The census reads this from the plan's `changes` alone, like
`module_verdict`'s "the plan drops it", through the same `Renamed` names, so
planning and apply, which both pass the same `changes`, give one verdict. A
default on the dropped column or any part of a dropped table goes with it and is
not restored; a check or index on a dropped column is dropped by the plan's own
`DropCheck`/`DropIndex`, which `drops` already reads. A column the plan
retypes away from the enum is still refused: the emitter does not render an
`AlterColumnType` off a user-defined type reference ("retyping a user-defined
type reference is not supported"), and nothing orders such a retype before the
swap, so excusing it would only move the refusal. A partitioned table cannot be
dropped by a plan yet, so a dropped table's partitions reach the census only
through the ancestor walk the unit test pins. Pinned by
`a_column_the_plan_drops_before_the_swap_is_not_a_blocker_and_another_is`,
`a_table_the_plan_drops_takes_its_columns_and_its_partitions_with_it`,
`a_default_check_or_index_goes_with_its_dropped_column_or_table` and the live
`enum_rebuild_drops_a_column_*` and `enum_rebuild_drops_a_table_*` tests.

Census at apply: the same census runs again where the plan runs, in the apply's
own transaction after the lock and before the first statement. A staged run
reads it in a transaction it rolls back, at its start and at every resume (a
run past `DROP TYPE` has only the replacement left and skips it). Nothing is
declared there, so a view, body, trigger, check, key, index, default or any
other dependent that the plan does not already drop and restore appeared after
the plan was made, and is refused by name before the first statement. The live
test `enum_rebuild_apply_refuses_a_dependent_created_after_the_plan_by_name_and_applies_nothing`
plans, creates an undeclared view over the column in another session, and
applies transactionally and staged on 16 and 18: refused, the type untouched.
A refusal inside the transaction is recorded as the failed attempt, like any
other; no applied state follows it.

Risk: restoring a check, key or index asks for `constraint` or `destructive`
beside `type-rebuild`, as it does in any plan that drops and re-adds them;
`--staged` counts the rebuild's steps as one change, so it admits a rebuild
with no companion to restore and refuses one that has any.

Tests: `removing_a_label_rebuilds_under_the_uid_in_the_order_create_retypes_swap`,
`reordering_retained_labels_rebuilds_with_nothing_removed_and_equal_labels_plan_nothing`,
`renames_run_first_and_the_rebuild_maps_by_final_names_and_counts_stored_ones`,
`what_a_rebuild_cannot_do_is_refused_by_name_with_no_step`,
`a_saved_rebuild_replays_against_its_pins_and_no_step_can_certify_itself` and
`the_whole_plan_drops_and_restores_what_names_a_moved_column_and_orders_the_steps`
pin the differ and the saved-plan replay;
`enum_rebuild_steps_write_the_replacement_the_one_using_cast_and_a_certified_swap`,
`a_rebuilds_retype_counts_rows_and_array_elements_holding_a_removed_label`,
`a_rebuilds_swap_is_accepted_at_every_boundary_and_each_drift_or_skip_is_refused`
and the census verdict tests pin emission, the row probe and the guards; the
`enum_rebuild_*` live tests in `managed_types` run the rebuild on PostgreSQL 16
and 18: removal and reorder with comment, defaults, checks, keys, indexes and
partitions; the per-column row counts; each refused dependent; views, bodies and
triggers; a rename in the same plan; and staged apply with resume across the
steps. Each repaired site was checked by temporarily reverting its behavior
with a copy of the file retained aside.

<a id="dec-2359-1"></a>

**DEC-2359.1. A type change that leaves the types a key can join takes the
foreign key down around it, a recorded conversion and an ordinary retype alike;
a key the plan would leave between types the engine cannot join is refused at
plan time (#2359).** DEC-2331.1 left the keys on either side of a converted
column undecided, and the maintainer decided (2026-10-26) to apply, not refuse:
a recorded conversion takes the path an ordinary retype takes.

- **Measured, PostgreSQL 16 and 18.** The dialect answered nothing for
  `retype_dependents`, so the differ's drop-and-add of a key around a retype
  (`recreate_retyped_dependents`, written for SQL Server) never ran here. A
  `text` column converted to `integer` with `USING`, as the referencing column,
  as the referenced one or both, planned and then failed on the first `ALTER`:
  `foreign key constraint "fk_c_p" cannot be implemented`, the apply rolled
  back whole. An ordinary `integer` to `text` on both ends of a key fails the
  same way, so it is not a property of conversions. Inside one group of types
  (`integer` to `bigint`, `varchar(5)` to `varchar(9)`, on either or both ends)
  the engine rebuilds the key itself and checks it against the rows, and
  nothing is needed.
- **One answer for both.** `types::retype_dependents` names the foreign keys
  when the change leaves the group of types a key can join, in either
  direction. The differ then does what it does for any dialect that names them:
  the key is dropped before the first of the retypes, added after the last, and
  the engine's effects order the rest (DEC-1998.1). There is no path of its own
  for a conversion. A pair the table cannot place (an array, a user-defined
  type, `json`, `tsvector`, `xml`) keeps the engine's handling, as before. The
  re-added key is a `constraint` change, gated like any added key; the drop
  carries no class.
- **The table is measured, and directional.** A key was created between every
  pair of 22 types on both versions (484 pairs, the same answer on both,
  SQLSTATE 42804 for each refusal): whole numbers reference whole numbers,
  `numeric` and floats, never the other way round; `text`, `varchar` and `char`
  join one another; `date`, `timestamp` and `timestamptz` join one another;
  `time` also references `timetz` and `interval`; `inet` and `cidr` join; the
  rest join only themselves. `foreign_key_type_compatibility_matches_the_engine`
  re-measures it. `Some(false)` is the engine's refusal, and `None` is "not in
  the table", which refuses nothing.
- **The one-sided case is refused by name where the plan is built.** A key
  whose columns the plan retypes and whose declared types the dialect knows it
  cannot join is `DiffError::ForeignKeyTypesDiffer`, raised by `diff` itself, so
  `plan`, `plan --db` and every planner that diffs refuse it before any
  statement. The message names the constraint and its table, both columns with
  their declared types, and the next step: change the other end in the same
  plan (recording its conversion where the dialect records them), declare the
  column with the type it has today, or remove the key; with both ends retyped
  it asks the declarations to agree. A dialect with no table says nothing.
- **The pre-flight is unchanged.** The NULL probe, the key probes and the vet
  read the column and never a key, so a dropped and re-added key changes none of
  them. The key's own probe counts orphans through the cast on both sides for an
  ordinary retype, as it did. For a recorded conversion it stays "unchecked",
  named in the report, because the converted value is the expression's over the
  table's own row and the probe's alias cannot carry it (DEC-2331.1); the engine
  validates the key when it is added, and a converted value that has no parent
  rolls the whole apply back (pinned by
  `a_converted_value_that_breaks_the_reference_rolls_the_whole_plan_back`).
  `--staged` takes one logical change and is not offered this plan.
- **Not done.** A key declared between types the engine cannot join, with no type
  change in the plan (a new key or table), still reaches the apply; an
  expression-aware orphan probe for a recorded column would turn the rolled-back
  apply into a refusal by name.

<a id="dec-2346-1"></a>

**DEC-2346.1. A scalar declared enum may be a LIST or RANGE partition key; every other reference keeps DEC-1523.1's refusal (#2346 part 1, #2112).**
Maintainer, 2026-10-24: the first of two PRs, partition keys with the staged
attach's key rule; `data:` rows over an enum are the second. It narrows
DEC-1523.1 and nothing else of it.

- **Admission is a lookup by name.** A partition key column whose type is a
  scalar reference to a key of `Schema.types` that is a `ManagedType::Enum`,
  on the same side, is admitted for a LIST or RANGE parent. A domain (over an
  enum or over anything), a composite, an external or unknown name and every
  array keep DEC-1523.1's message, as does a HASH key, which the engine
  computes from the enum's oid, a number a rebuild or a restore changes. The
  dialect hook is `Dialect::validate_table_in_schema`, defaulted to
  `validate_table_sources`; `validate_table_sources` and `validate_table`
  call it with no declared types, so a table seen alone admits nothing. SQL
  Server does not override it.
- **A bound is a declared label.** A bound datum of a partition of such a key
  must be one of the enum's `values`; `MINVALUE`, `MAXVALUE` and `NULL` name
  none. Anything else is refused where the declarations are read, naming the
  partition, the label and the declared labels. No engine is asked, so a
  type created in the same plan is judged as a standing one is, and the
  plan-time reads that cast a bound to the key type (the spelling and the
  LIST collision queries) skip an enum key: its label has one spelling, and
  the type may not exist yet.
- **A label added in the plan cannot bound a partition in it** (measured on
  16 and 18: `FOR VALUES IN ('new')` after `ADD VALUE` in one transaction is
  "unsafe use of new value"). The refusal is DEC-1635.6's, with its remedy
  "apply the label first, then the rest": the partition's bound, in a create
  or an attach, joins the surfaces `unsafe_uses` reads.
- **A rename carries the bounds.** The engine renames a label inside the
  bounds that hold it (measured on 16 and 18: `pg_get_expr(relpartbound)`
  follows `RENAME VALUE`). The observed bound is carried through the plan's
  own `RenameEnumValue` pairs, in the order they run and by exact label,
  before it is compared with the declared one, by the differ and by the
  apply's movement check; a plan that renames the label and no more holds no
  detach, attach or recreate.
- **The probes ask the rows in the labels the rows hold.** A bound is declared
  in the labels the plan leaves, and the pre-flight counts rows before any
  statement has run. For an enum key every probe that evaluates a bound of a
  partition the plan creates or attaches (the move and reference counts beside
  a DEFAULT, the range counts of a create or an attach, the rows of an attached
  DEFAULT against the partitions made beside it) is given the bound with its
  labels carried back through the plan's own renames of that enum, once and by
  exact match, so `b→c` then `a→b` takes a declared `b` back to `a`. The
  parent's key types ride on `Partitions`. Post-rename statements (the staged
  attach's CHECK, the move itself) keep the final labels.
- **A removal or reorder is refused by name** when the enum keys a
  partitioned table, because a partition key cannot be retyped: the remedy
  is to rebuild the partitioned table (#2298). Labels can still be added and
  renamed.
- **#2112: the staged attach keeps its key where its CHECK is valid.**
  `Dialect::attach_scan_key` receives the key columns' types and the declared
  types. PostgreSQL carries the key for a built-in type, scalar or array, and
  for a declared scalar enum, whose bare operators and untyped literals
  resolve to the type's own (measured: the CHECK is created, validated, and
  the attach logs `partition constraint … is implied by existing
  constraints`, for LIST and RANGE); it carries none for any other reference,
  since a domain over an enum has no operator at all (`operator does not
  exist: dmood = unknown`) and a cast to its base type creates a CHECK that
  does not imply the bound. DEC-2126.1's held-name rule is unchanged, and an
  empty key is the single `ATTACH`, so no plan format changes.
<a id="dec-1635-8"></a>

**DEC-1635.8. Slice 4a alters a declared domain's checks, default and NOT NULL in place, in two halves.**
A retained domain whose declaration differs plans one `Change::AlterDomain
{ uid, name, from, to, half }` per half that has a statement, and the emitter
derives every statement from `(from, to, half)` alone. A changed check is a drop
and an add under its name, as a table's is, and a check whose text differs only
in layout is changed too: the text recorded is the text applied (DEC-1635.4).
No `renamed_from` is added for checks. Maintainer decisions of 2026-10-24: a
tightening uses `ADD … NOT VALID`, the vet, then `VALIDATE`; a standing `NOT
VALID` check compares equal; the base type and collation wait for 4b.

- **Loosen**, ordered as `DropCheck` (class 2, after the type's rename):
  `DROP CONSTRAINT` for each check removed or changed, `DROP NOT NULL`, and
  `SET DEFAULT` or `DROP DEFAULT`. The default is here and not with the
  tightening because it has to be in force before the plan's inserts that omit
  the column. It carries no risk class, as `DropCheck` carries none (DECISIONS
  486).
- **Tighten**, ordered as `AddCheck` (class 13, after the plan's rows): `SET NOT
  NULL`, then `ADD CONSTRAINT … NOT VALID` for each check added or changed, one
  statement. Measured on 16 and 18: a plain `ADD CONSTRAINT` calls the check
  over every existing row inside the `ALTER`, as the deployer, so the vet could
  only follow code that had already run; `NOT VALID` binds the expression and
  evaluates nothing. The statement's `DeclaredTypeStatement` carries the final
  definition and `after_vet`, the `VALIDATE CONSTRAINT` of each added check,
  which the vet runs in the same transaction after it has read the bound code
  with the built-in-only decoder (DEC-1635.4). A check that calls a function of
  the project is refused there, the function never run, and nothing is left
  behind. In a staged apply the half is one statement and so one step: it adds,
  vets and validates in that step's transaction, and a resume past it finds the
  domain as the step left it. A tightening is `constraint` for an added or
  changed check and `not-null` for NOT NULL; the plan lists, as a connected
  check, the tables whose rows the validation scans under a lock held to
  commit.
- **Evidence.** The sealed final definition is the pin, and the half's
  statement states what stands after it: the re-read compares the base,
  collation, NOT NULL and check names exactly and the default and check texts by
  presence (DEC-1635.4). An executed alteration replaces the baseline's catalog
  text as the thing the live domain is held to; before any statement the
  baseline still is. A saved plan's alterations replay against the approved
  before-definition and the sealed one, so a payload cannot say another
  difference or a half with nothing to do. `Declared.types` records `to`, as
  creation does. A rename of the domain in the same plan carries the definition
  before the alteration.
- **Refused by name.** A tightening while an array or a composite of the domain
  (or of a domain built on it) is a column of a table: PostgreSQL answers
  `cannot alter type "d" because column "t.x" uses it`, over an empty table too,
  at `ADD` and at `VALIDATE`; `NOT VALID` alone passes. The census is read from
  the catalog at plan time and again inside the apply's transaction before the
  first statement, so a column that appeared in between is refused too. A
  composite that no column uses does not block (measured). A base type or
  collation change is refused, with a pointer to the domain rebuild (slice 4b),
  and so is a domain whose identity is not recorded. A domain the plan rebuilds
  gets no `AlterDomain`: its replacement is created from the final declaration.
- **A standing `NOT VALID` check** compares equal to its declaration, as the
  model holds no validation (DECISIONS 251). `plan --db` reports it as
  `plan.domain-check-not-valid`, a warning, naming the check and the statement
  a person runs: `ALTER DOMAIN … VALIDATE CONSTRAINT …`.
- **Not done.** A domain an external composite holds as an attribute is planned,
  and the apply refuses it as `the referenced type … changed since planning`:
  the composite's pin digests its attributes' domains, and the alteration
  changes that digest between the plan and the statements. Plan format 55.

Labels of the enum a domain is built on (round 2 of the PR). The same-plan
new-label check (slice 3a) reads what each half introduces: the default
`Loosen` sets and each check `Tighten` adds or changes, by the lexical test
that reads a created domain's; what a half drops or leaves is no use of the
label. A default naming a label the plan renames must run after the rename, so
a `Loosen` that sets a default is ordered in class 7 after every label change
(the one that drops a default or only drops checks stays in class 2), and the
apply's per-statement check holds a domain the plan has yet to alter to its
structure once an enum statement has run, since the engine then spells the
renamed label in the unaltered default and checks. That holds for a domain
the plan has *yet to alter*, whatever renames of it have run: the domain's own
rename changes only its name, which the uid resolves, so it does not end the
allowance. A domain's `RenameType` therefore requires nothing of the incarnation
of the enum it is built on (only its creation does), which let the order
effects contradict the plan's own order for a domain renamed beside a rename of
its base enum's label.

What a reviewer approves shows the validation. `render_script` (the one
renderer under `plan --sql`, a bootstrap script and a staged listing) prints a
statement's post-vet SQL (`after_vet`) after the statement and before the
next, behind a line saying that pbps vets the bound code at that point; the
executor keeps its order and runs it, not the text. The tail is derived from
the change (`from`, `to`, `half`), which the plan checksum covers through the
change payload (the checksum is over the saved plan, not over the rendered
script), so the validation shown is the one the checksum approves. A loosening
and a `SET NOT NULL` alone have no tail and show none. Tests:
`a_statements_post_vet_sql_is_rendered_after_it_and_before_the_next` and
`the_rendered_script_shows_the_validation_after_the_not_valid_add`.

Tests: `a_renamed_domain_is_still_one_the_plan_has_yet_to_alter` and
`a_renamed_domain_over_a_renamed_label_takes_the_default_that_uses_it` (the
domain's rename, the label's rename and the default in one plan),
`an_altered_domain_refuses_a_new_label_in_what_its_halves_introduce`,
`a_new_label_in_what_a_domain_alteration_introduces_is_refused_until_the_label_is_applied`,
`a_domain_default_or_check_naming_a_renamed_label_runs_after_the_rename`, and
`domain_alterations_converge_in_place_keep_the_uid_and_record_the_authored_text`,
`a_tightening_over_a_violating_row_rolls_the_apply_back_and_keeps_the_old_check`,
`a_check_calling_a_project_function_is_vetted_before_it_runs_and_leaves_nothing`
(the pinned negative: emitted as a plain `ADD CONSTRAINT`, it fails because the
function ran), `a_tightening_is_rebuilt_for_an_array_of_the_domain_and_refused_for_a_composite`,
`a_staged_domain_tightening_is_one_step_and_a_resume_accepts_it` and
`a_loosening_comes_before_the_columns_the_plan_adds_and_a_tightening_after` pin
it on 16 and 18, with unit tests for the delta, the emitter, the sort, the
replay and the per-statement checks.

<a id="dec-2346-2"></a>

**DEC-2346.2. A scalar declared enum may carry `data:` rows; every other reference keeps DEC-1523.1's refusal (#2346 part 2).**
Maintainer, 2026-10-24: the second of two PRs, after the partition keys
(DEC-2346.1). It narrows DEC-1523.1 and nothing else of it.

- **Admission** is DEC-2346.1's lookup by name: a column whose type is a
  scalar reference to a declared enum, on the same side, may carry rows as a
  data column or as the primary key. A domain (over an enum or over anything),
  a composite, an external or unknown name and every array keep the refusal
  and its text, and the row reader refuses any array column whatever its type
  (#1167). `Dialect::validate_table_in_schema` carries the declared types to
  the validation, and `pull --data` calls it with the pulled ones; the row
  reader takes them as `query_in_schema`, `query` seeing none.
- **A cell is a declared label.** A cell, or the row key of an enum key, is one
  of the enum's `values`, or NULL where the column is nullable. Anything else
  is refused where the declarations are read, naming the table, the row, the
  column and the label, beside the check of a partition bound. No engine is
  asked: the spelling probes skip these cells and keys, so a type created in
  the same plan is judged as a standing one.
- **A read by key compares an enum key as text** (design M1, measured on 16
  and 18): `k IN ('nonesuch')` over an enum is the error `invalid input value
  for enum`, and the plan's read runs before the plan's `ADD VALUE` or `RENAME
  VALUE`, so a declared key naming a label this plan adds or renames would
  abort the plan with the engine's message. `CAST(k AS text) IN (…)` is no
  row, and the same for the key aliases. Writes run after the type's changes
  and keep the native comparison.
- **A label added in the plan cannot be used by a row of it** (the label is
  unusable in the transaction that adds it: `unsafe use of new value`). The
  key or a changed cell of an `InsertRow` or `UpdateRow` naming it joins the
  surfaces `unsafe_uses` reads, with its message and remedy, "apply the label
  first, then the rest"; a cell an update leaves, and a text column holding the
  same string, are no use.
- **A rename carries the rows.** The engine renames a label in the rows that
  hold it (measured on 16 and 18), and the declarations spell the final
  label. The observed rows are therefore carried through the plan's own
  `RenameEnumValue` pairs, by exact label and in the order they run (a chain
  `b→c`, `a→b` takes `b` to `c` and `a` to `b`), the key and the cells of
  columns over the renamed enum, before they are compared with the declared
  ones: the differ plans no `UpdateRow`, delete or insert for a rename, and
  the apply's movement check carries the baseline the same way
  (`forwarded_rows`, beside `forwarded_bound`; the single label walk is
  `carried_label`, which `carried_bound` uses too). The rows a scoped read
  must find are named by the labels they hold: the apply asks the declared
  keys and the labels they had before the plan's renames
  (`scopes_before_the_plan`), and the plan's own read, taken before any plan
  exists, asks for the labels a declared key was renamed from
  (`read_before_the_renames`, from `renamed_from`). An `ensure` table whose
  recorded key set is replaced records it as a `SetEnsureKeys`, which is
  bookkeeping and not a row change.
- **Every apply asks the held keys, staged or not** (`held_before_the_plan`):
  the transactional baseline, the staged baseline of a fresh run and of a
  resume, and the checkpoint read name the declared keys and the labels they
  held before the plan's renames, so a row is found whichever side of the
  rename statement the read falls on. The rename of the label an `ensure`
  table's row is keyed by also replaces the table's recorded key set
  (`SetEnsureKeys`), a second logical change, so such a plan is not a staged
  one (measured); a staged plan can rename a label that rows hold in a
  cell, or that no declared row names, and those apply and resume.
- **The checksum pins the row a takeover under a renamed key depends on**
  (`pinned_baseline_scopes`): the plan's baseline checksum is taken over the
  recorded scopes and the planned ones, and the planned ones are widened by the
  labels their keys hold before the plan's renames, on the side that pins
  (`plan`) and the side that verifies (`apply`, transactional and staged,
  fresh) through the one function. Without it the row `sad` that a takeover
  renames to `blue` was in the comparison but not in the checksum, and a change
  or a delete of it between `plan` and `apply` passed unseen into the baseline
  the apply recorded (SPEC 7.6). A plan that renames no label a key holds pins
  exactly `pinned_scopes`, so its checksum does not change. The resume of a
  staged run is checked against the checkpoint's own recorded rows and needs
  nothing; the plan's read is widened from the `renamed_from` hints, which name
  the same pairs the plan's renames do.
- **No staged plan holds a chain of renames** (measured on 16 and 18): each
  `RenameEnumValue` is a logical change, so a chain is two or more, and
  `plan --staged` and the apply of an artifact edited into a staged one both
  refuse it ("a staged plan must contain exactly one logical change"), alone
  or beside an `ensure` table's rows. The per-step reads of a staged run need
  no scope derived from the renames still ahead: the one rename a staged plan
  can hold is the statement before the read.
- **The widened baseline is trimmed to what the plan still manages**
  (`trim_to_the_final_scope`): the baseline of an `ensure` table is read under
  the declared keys and the labels they held, and a chain (`b→c`, `a→b`) over
  a table that declares only `b` reads the rows `a` and `b`, which the plan
  leaves as `b` and `c`. The closing read asks for `b` alone, so `c` still
  exists but is not managed, and the baseline keeps a row only when its key,
  carried forward through the renames, is a key of the plan's scope; the
  rows keep their labels and the comparison carries them. The per-step reads
  of a staged run ask the plan's own keys, as the closing read does, since
  a widened one would read an unmanaged row that a swap of labels leaves
  under a held name.
- **Slice 3b needs nothing**: a rebuild converts a column of the enum, a key
  among them, through `col::text::tmp`, and its row probe counts the live
  rows that hold a label the plan removes, a declared row of an `exact` table
  that is no longer declared included; the declared-label check refuses a
  declared row that names a removed label before that.
- **Limits.** A row that omits a column whose default names a label the plan
  renames is restated by the default's changed text, and its guard names the
  old label in the engine, which no longer has it: the apply is rolled back.
  Writing the cell explicitly (`m: blue`) is the remedy. Rows under an
  enum array or a domain stay refused until #1167's array codec exists and
  the domain's operators do (a domain over an enum has no `=`).

A type this plan renames or moves (ready round 2). The rename runs before any
row change, and the recorded cells are held by casting through the column's
type, so a guard that named the type the rename retires failed at apply and
rolled a valid plan back. The row changes keep `types` on the base side and
`after_types` on the desired side, which the type pins depend on; the emitter's
`Held::of` decides: a declared type read as one type and held as another reads
the recorded text as `text` and goes to the type the column then has, never
through the retired name. A rename is thereby no conversion; a retype to a
built-in type goes through text the same way; a built-in retype keeps its
cast chain. Verdict per row statement: an insert carries the declared types
(execution-time names); an update's set values use `after_types` before
`types`, its guard is fixed here; a delete's guard is fixed here; the key is
held by the declared `key_type`; `ensure` keys emit no SQL and compare by
`key_type` at read; the label-rename forwarding rewrites recorded text only and
casts nothing. A schema move of the enum is the same case.

Rebase review: a default. A row that omits an enum cell is held to the default
the column then gives, and the recorded default is text the catalog deparsed
with its type welded on (`'sad'::app.mood`), which the guard embedded as it
stood; the type is renamed before the row statement runs, so the cast named a
type that no longer exists. One rule for every site that embeds recorded
default text (the update's and the delete's guard, the unchanged cells and the
insert's postcondition all go through `defaulted_cell`): when every cast a
default ends in is to a declared, schema-qualified type, array or not, the
guard holds the literal alone and the column's own cast, the engine's, reads
it; any other default keeps its text and its built-in cast. Measured, identical
on 16 and 18: after the rename the catalog spells the default
`'sad'::feeling`, and `column::text = CAST(CAST('sad' AS text) AS feeling)::text`
is true for an untouched row, false for one changed outside pbps, and holds for
`'{sad,ok}'::mood[]`, a domain over the enum and a `numeric(5,2)` default (which
keeps its cast). Sites: explicit cells carry no type text; default cells in
guards and the postcondition are this rule; keys are compared with the declared
`key_type`; `SET … = DEFAULT` is the keyword; the label-rename forwarding
rewrites recorded values and casts nothing. A default naming a label the plan
renames stays the limit above. Mixed cast chains and historical authored type
names use DEC-2456.1's catalog-backed guard expectations; they are no longer
a type-name forwarding limit.
`rows_that_omit_an_enum_cell_with_a_default_are_guarded_under_the_renamed_type`
pins it on 16 and 18, including a row changed outside pbps still refused.

Tests: `only_a_scalar_declared_enum_carries_data_rows`,
`a_cell_over_an_enum_column_names_declared_labels_only` and
`a_declared_enum_is_read_and_its_key_is_compared_as_text` (pbps-pg),
`a_row_using_a_label_added_in_the_same_plan_is_refused`,
`observed_rows_are_carried_through_the_plans_label_renames`,
`a_scope_names_the_labels_its_keys_have_before_the_plan` and
`rows_that_follow_a_label_rename_are_no_change_of_rows` (pbps-diff), and, on 16
and 18, `a_lookup_table_over_enums_converges_updates_and_deletes_its_rows`,
`pulled_enum_rows_recreate_and_re_pull_the_same`,
`a_label_rename_under_rows_plans_no_row_change_and_finds_the_renamed_key`,
`a_cell_that_is_not_a_declared_label_or_uses_a_new_one_is_refused_and_the_split_applies`,
`rows_taken_over_under_a_renamed_key_are_found_by_the_label_they_hold`,
`a_default_naming_a_renamed_label_does_not_abort_the_read_of_the_rows`,
`a_staged_label_rename_under_ensure_rows_applies_and_resumes`,
`a_staged_plan_cannot_hold_the_rename_of_an_ensure_tables_key`,
`a_chain_of_label_renames_leaves_an_unmanaged_row_alone_in_a_narrow_ensure_table`,
`a_takeover_under_a_renamed_key_pins_the_row_it_depends_on`,
`a_staged_plan_cannot_hold_a_chain_of_label_renames`,
`rows_of_a_renamed_enum_type_are_inserted_updated_and_deleted_under_its_new_name`
(a rename and a schema move; pbps-pg `row_guards_cast_a_renamed_declared_type_by_its_new_name_only`) and
`a_rebuilt_enum_keeps_the_rows_over_it_and_a_removed_label_a_row_holds_is_refused`,
with `every_other_reference_keeps_the_data_refusal_beside_a_declared_enum`
for the refusals.

<a id="dec-1635-9"></a>

**DEC-1635.9. Slice 4b rebuilds a declared domain under its uid, with the enum rebuild's mechanism.**
PostgreSQL has no `ALTER DOMAIN … SET DATA TYPE` or `COLLATE`, cannot repoint a
domain at another type, and refuses a new check or NOT NULL in place while an
array of the domain is a column. The keep-uid rebuild of DEC-1635.7 is
generalised, not repeated: `Change::EnumRebuild` carries a domain's definition
as it carries an enum's, with the same three steps (`Create`, a `Retype` per
dependent column, `Swap`), the same temporary-name chooser, the same
`type-rebuild` class, the same dependent drop and restore and the same module
rebuild. A domain is rebuilt when one of four things holds, and the plan says
which in the `Create` line (`Create.why`):

- **Its base type changed.** Each column moves with a plain `ALTER COLUMN … TYPE
  <replacement>`, no `USING`, on the engine's own assignment cast, exactly when
  `change_risk(old base, new base)` is not `Incompatible` and both bases are
  built-in. Any other base change is refused by name, pointing at #2331
  (ADR-0012 Amendment 6). A base change that narrows carries `Narrowing`
  beside `type-rebuild`, and the plan counts the rows that do not fit with the
  existing `cannot_become` probe, per column (an array's elements are reported
  unchecked). The new domain's checks are not probed at plan time (DEC-1635.4);
  a row appearing between plan and apply, or failing the checks, rolls the whole
  apply back with the old domain standing. Plan format 56.
- **Its collation changed.** The same, with no narrowing pair.
- **The enum or domain it is built on is rebuilt**, transitively, in base-depth
  order (`Why::Derived`). The replacement is created over the base's
  replacement (`Create.over`, `Swap.over`) and each column moves with 3b's
  `::text::<replacement>` (arrays `::text[]::<replacement>[]`); rows holding a
  label the base drops are counted by 3b's probe through the domain's columns.
  The swaps run deepest first, so the old base is dropped last. A domain created
  in the same plan over a type the plan rebuilds is refused (it would hold the
  type the swap drops); 3b's refusal of a declared domain over a rebuilt enum is
  removed.
- **A check or NOT NULL is added while an array of the domain is a column**
  (`Hints.domain_array_holders`, read from the catalog at plan time), which
  slice 4a refused. The replacement is created from the final declaration, so
  moving the columns validates the arrays. A composite attribute of the domain
  stays refused.

Issue #2461 replaces the rebuild's independent value judgement with
`ValueChange`: `Cast` carries the old and new leaf types, every array level
through the domain chain and column, and any stated conversion; `Relabel`
carries the removed labels of a replaced enum. `Retype.values` replaces
`conversion`, `base_change`, `value_arrays` and `removed` in unreleased plan
format 56. The dialect's shared verdict supplies admission, risk and probe
material to both column retypes and rebuilds, composing the existing rules.
A root base change that needs a stated conversion now refuses with #2331,
including gaining or losing the session time zone and narrowing an array's
elements. Derived domains inherit the root's value change; `Cast` uses
assignment and `Relabel` goes through text. Bounded-string probes use the
assignment refusal predicate too, so an explicit cast's truncation cannot
hide a row the assignment refuses. Label probes derive their array levels
from the rebuild's carried type definitions. Existing derived array links
retain their unchecked element report; the new refusal is at the root's
admission. Scalar/array crossings retain the column's full-type path because
a leaf pair with one common array count cannot describe different shapes.
The measured rewrite estimate stays separate: it also needs the column's
nullability, table layout and indexes, while a rebuild always rewrites its
holders under ACCESS EXCLUSIVE (ADR-0012).

**The conversion rule, measured on PG 16.15 and 18.6, identical on both.** A
castable retype to a text-based domain leaves the indexes (btree, expression,
unique), the primary key, extended statistics, the table `CHECK` (re-deparsed as
`((v)::text <> 'zz'::text)`), a castable column `DEFAULT`, a foreign key
between two columns converted in the same plan, an array column and a
partitioned table's non-key column working with no manual step. A retype to a
domain over integer has no assignment cast (`column "v" cannot be cast
automatically to type d_int`) and is refused before it is tried. A `varchar(20)`
value of 16 characters into `varchar(10)` fails with `value too long`. A
generated column, a view, an `UPDATE OF` trigger, a partition key, a function
signature, a domain over the domain and a composite attribute each block, with
the messages in the design. The replacement carries no ACL and no comment.

**Dependents.** For an `Assign` retype nothing is dropped and restored; the
`Text` retype of a derived rebuild drops and restores checks, filtered indexes
and foreign keys by the dialect's rebuild policy, as 3b does. Views and bodies
come down and go back through the module rebuild. The retained set is read from
the catalog at plan time (`type_rebuild::census`) and again before the first
statement: a dependent the plan cannot restore is refused by name, never
`CASCADE`d. The census skips the domains the plan itself rebuilds, and a check
that stands on one of them, which go with it.

**Decision 4, for domains and enums alike.** The comment is read before the
rebuild and set on the replacement. A non-default owner or privilege list on
the old type is refused by name. Nothing needed to change for the enum rebuild:
3b's census already refused both.

**Limits recorded.** A domain check with an explicit cast to a rebuilt enum
binds the old enum and blocks `DROP TYPE` at apply, which rolls back loudly. A
domain renamed in the same plan as its rebuild is refused. Every table that
holds the domain is rewritten under `ACCESS EXCLUSIVE`, even for `varchar(20)`
to `text`; the plan names the tables.

Tests: `a_domains_base_or_collation_change_is_rebuilt_under_its_uid_with_its_columns_converted`
(table, array, partitioned table, index, table check; `text`, `varchar(30)` and
`"C"`), `a_narrowed_domain_base_reports_the_rows_that_do_not_fit_and_rolls_back_a_late_one`,
`a_base_the_engine_cannot_convert_is_refused_by_name_and_points_at_the_author_stated_conversion`,
`an_enum_rebuild_rebuilds_the_domains_over_it_in_depth_order_and_says_why`,
`a_domain_rebuild_refuses_each_dependent_it_cannot_restore_by_name_before_any_sql`,
`a_domain_rebuild_carries_the_comment_to_the_replacement`,
`a_tightening_is_rebuilt_for_an_array_of_the_domain_and_refused_for_a_composite`
`a_domain_beside_an_enum_partition_key_is_tightened_or_rebuilt_like_any_other_holder`,
`a_chain_of_eleven_domains_over_a_rebuilt_enum_is_swapped_deepest_first` and
`a_domain_renamed_in_the_plan_that_rebuilds_it_is_refused_by_name_before_any_sql`
on 16 and 18, with unit tests in the model, differ, emitter, preflight, census
and report.

Round 1 of the PR. The swaps sort by `Swap.depth` reversed at a fixed width
(`usize::MAX - depth`, twenty digits), not by a one-digit complement that gave
every depth past nine the same value and left the order to the names; the
create order (`Create.ordinal`) and the drop order (`DropType` rank) are plain
integers and never had a cap. The planning passes over a chain are bounded by
the number of domains, not by 64, and a domain whose base could not be ordered
is reported instead of dropped. A domain renamed in the plan that rebuilds it is
refused by name (the rename guard compares the desired name, as the enum's
does), also when it is rebuilt only because its base is: rename it in one plan,
then change it in the next.

Round 2 of the PR. A domain rebuilt because the one it is built on is rebuilt
(`Why::Derived`) undergoes the change of its root's base, through every level
between, so its columns carry the same old and new base type
(`Replaced.effective` is inherited down the chain). The narrowing risk and the
`cannot_become` probe then see a column that only holds the derived domain,
exactly as for the root's own columns; the conversion stays `::text::<tmp>`.
A derived domain over a base the engine cannot convert is refused with the root
(#2331): the root is never planned, so nothing under it is. A collation change
carries no base pair on either path, as before.
`a_column_of_a_domain_built_on_a_narrowed_one_is_counted_and_needs_the_narrowing_allow`
pins it on 16 and 18.

Round 3 of the PR: one rule for both gaps. The base change a column undergoes
is derived from the chain under its type, not from why the type is rebuilt: a
domain takes its own base's pair if its base changed, else the pair it
inherits from the type it is built on, whatever its reason (a collation change
and an array fallback as much as the plain derivation). A link that is an
array of the type below it makes the pair one of arrays
(`varchar(20)[]` to `varchar(10)[]`), through any number of links; the dialect
keeps the element's risk, and preflight reports such a column's elements
unchecked, by the mechanism a direct array column already has, instead of
length-checking the array's text as a scalar. How the values reach the replacement
is the root's, see round 6. An enum below carries no pair.
`a_domain_over_an_array_of_a_narrowed_one_is_not_length_checked_as_a_scalar` and
`a_derived_collation_change_over_a_narrowed_root_still_counts_the_rows_that_do_not_fit`
pin it on 16 and 18.

Round 4 of the PR. A replacement domain over a type the plan does not rebuild
was created at operation ordinal 0, tied with the enum's first label statement
and ordered by name, so a default naming a renamed label could run before the
rename. It now takes the ordinal 3b's enum `Create` takes, the count of the
label operations of the enum it uses, directly or through the domains between
(rebuilt or not), so it follows every rename and addition; one over a rebuilt
type keeps its place after that type's creation. The effects say the same: a
domain's `Create` requires the type it is built on in its final incarnation,
unless it is created over a replacement. The same-plan new-label check now
reads a rebuilt domain's `Create` as it reads a new domain's, since a default
or check naming a label added in the same transaction is refused by the
engine. The domain's `Retype`, `Swap` and the restored defaults and checks are
classes 9 and 13, after the label statements of class 7.
`an_array_held_domain_rebuilt_beside_a_label_rename_is_created_after_it` pins it
on 16 and 18.

Round 5 of the PR. Whether a column's stored values are arrays is asked in one
place: `TypeResolver::values_shape` reads a column's type down every domain to
its leaf and returns the leaf (enum, built-in, or another type) and the levels
of array on the way, the column's own `[]` and each domain built on an array
included. The rebuild's `Retype` carries it as `value_arrays` (plan format 56,
omitted when zero), separate from `array`, which stays whether the target type
is spelled with `[]`. The label probe unnests once per level, so a column of a
domain over `e[]` is counted by its elements and not by the array's text; the
narrowing probe reports such a column's elements unchecked by the same field.
The base-change pair is of the element types always, replacing round 3's
array-typed pair. Other readers: the new-label use check asks only whether a
type reaches an enum, which is shape-free; the census reads the catalog for
the type and its array; the data-row checks and the label-rename forwarding
act on columns of the enum itself, and a column of a domain is refused rows
(the enum rows of #2346). A column of an array of a domain over `e[]` is an array of arrays
in the engine (two levels) and is counted level by level.
`a_column_of_a_domain_over_an_array_of_a_rebuilt_enum_is_counted_by_its_elements`
pins it on 16 and 18.

Round 6 of the PR. How a value reaches the replacement is a fact about the
chain under the column's type, found by the same walk that gives the base pair
(`Replaced.carried`: the conversion and the change, inherited from the root
through every collation, array or derived link), not a test on why the type is
rebuilt. An enum root has no cast to its replacement, so every domain built on
it moves its values through text. A built-in root, a changed base or only a
collation, is carried by the engine's assignment cast, which the columns of a
domain built on it take as well. Measured on 16 and 18, identical: over
`d2 AS d AS numeric(10,2)` a column with `1.00`, `ALTER COLUMN … TYPE <d2 over
integer>` with no `USING` gives `1` (`1.50` gives `2`, as the root's own column
does), `USING v::<d2>` also works, and `USING v::text::<d2>` fails with `invalid
input syntax for type integer: "1.00"`; the same through `d3 AS d[]`
(`{1.00,2.00}` becomes `{1,2}`). Round 3's rule, text for every domain with a
rebuilt type under it, failed that valid plan at apply; the probe could not see
it, since it checks only the rounded range.
`a_domain_built_on_a_narrowed_numeric_converts_by_the_assignment_cast_not_through_text`
pins it on 16 and 18. This supersedes the base and collation refusals of DEC-1635.8.

<a id="dec-2309-1"></a>

**DEC-2309.1. Advisory declared-domain code vetting uses an unsealed scratch goal.**

With a selected resolver, a target-aware plan creating or altering a declared
domain with a CHECK or DEFAULT runs a vet-only goal of the existing scratch
lifecycle. It creates declared types, including enum and domain dependencies,
in emitter order with the ordinary CREATE statements and `declared_type`
annotations. The shared input-path reader drops Owner and RoutineOwner reasons,
retains Routine reasons (NotBuiltin and RunsSql), refuses unreadable trees,
uses no trusted roles and never admits source-review pins. Target owner trust
remains apply-only. A refusal names its type, expression part and routine before
any plan file is written. Missing managed functions are explained in one
sentence; missing extension types retain the engine error.

The goal is unsealed: no project key, target publication recheck or saved-plan
format change. It leaves staged planning available and releases scratch on
every result. Enum-only and code-free plans, offline plans, check, dev and
explain never acquire scratch for this goal. Binding resolution and connected
rehearsal are independent; an unavailable advisory scratch is not retried by
the rehearsal.

An unavailable or incompatible scratch, or a compile failure that cannot prove
ineligible code, produces `plan.domain-vet-unavailable` at warning severity.
The project may raise that finding to error through policies. This deliberately
differs from DEC-1515.1: a binding question has no fallback because its answer
is needed for correctness; this code vet is advisory because apply still runs
unchanged in-transaction declared::vet and its owner and closing checks.

<a id="dec-2378-1"></a>

**DEC-2378.1. Judge parse-time input paths before binding a recorded conversion
(#2378).** PostgreSQL may call a base type's input routine while coercing an
unknown literal during parse analysis. Reading the bound tree is too late,
and rollback is not containment: measured on 16.15 and 18.6, an input routine
aliasing `pg_advisory_unlock_all` releases a session advisory lock while the
CHECK is bound, and rollback leaves it released.

Read the unsafe-type catalog closure once when the shared lexer finds a
string literal: base types whose input routine is outside `pg_catalog`, then
arrays, domains, composites, ranges and multiranges containing one of them.
No literal means no closure query; an empty closure means no literal guard.
B/X bit constants are typed already and are not replaced. The shared string
reader exposes complete spans, including E/U& prefixes, dollar delimiters,
continuations and UESCAPE clauses; it adds no second lexer.

Create an empty temporary table of the binding column and replace each
unknown string literal with its own `$n` parameter. Prepare exactly
`SELECT ((<rewritten>) IS NULL) OR true FROM <temporary table>` through
Parse/Describe, never executing it or supplying parameter values. PostgreSQL
itself decides each parameter type. A parameter in the unsafe closure refuses
before the original expression binds, naming that type with escaped prose.
The original CHECK statement, shape check and DEC-2181.1 bound-tree audit
remain authoritative afterwards. Literal types are not inferred by a local
SQL resolver, overload scan or grammar-keyword list.

A failed preparation refuses only when that closure is non-empty and a
string literal is present. The refusal carries its SQLSTATE and the remedy
`CAST('...' AS type)` or `'...'::type`. Measured, typed-literal syntax such as
`date '...'` becomes invalid as `date $1` (42601), and an unconstrained literal
in this wrapper leaves an undeterminable parameter (42P18). A function-style
type cast can also lose its unknown-constant special case and report 42883.
These are explicit limitations of this pre-binding check, not guesses about a type name.

Type modifiers need a separate guard: Parse itself calls `typmodin` even
without literals. Read the small set of type OIDs whose modifier-input routine
is outside `pg_catalog` before any bind or prepare. An empty set skips name
collection. Otherwise collect every identifier or qualified identifier chain
from the shared lexer's code-only header, independently of its grammar
position. Fold unquoted parts, preserve quoted parts, then quote every part
for a bound name-only `to_regtype` lookup: `"as"` is a name, not a keyword,
and `"app"."length"` cannot be confused with a builtin. No modifiers enter the
lookup, so it cannot call `typmodin`. Compare catalog OIDs, including the
normalized source type with its arguments removed structurally and its array
identity retained, before creating either temporary table.

Every lookup runs under the same empty search path as execution
(DEC-2378.2). A bare name can resolve in `pg_catalog` or `pg_temp`, but an
unrelated `app.length` or `app.numeric` cannot shadow builtin use. Only an
explicit reference resolving to a modifier-set type refuses, naming that
type and its non-built-in modifier routine. DEC-2181.1's bound-tree audit
already refuses such types: this changes when they are refused, not which
conversion it admits. SETOF, RETURNING and future type positions need no
special rule. Literal and comment contents contribute no names. Grammar
aliases such as `int` may yield no catalog name when quoted; builtins are
never in this unsafe set. An absent candidate is harmless; an absent source,
unreadable lookup or unreadable modifier catalog refuses. A failed modifier-set
read refuses every conversion, including those without literals.

Measured on 16.15 and 18.6, XMLSERIALIZE, SETOF and JSON_ARRAY RETURNING can
resolve the fixture's modifier before a later refusal: without the guard the
session lock has already been released. Name-only resolution retains that
lock. Builtin `length`, numeric modifiers and numeric source OIDs remain
admitted beside same-named app types.

This adds no scratch requirement and changes no saved format or offline
`convert` recording. Connected plan and apply share the same vetter. The
literal and modifier lock witnesses run on both supported majors; removing
either protection releases the lock. An unrelated unsafe type, sibling column
or name in literal/comment text adds no refusal to ordinary built-in use.


<a id="dec-2378-2"></a>

**DEC-2378.2. A recorded conversion has one empty resolution path from vetting
through execution (#2378).** The vetter pins `search_path` locally to empty
before either pre-binding guard or the original CHECK binds. Its rollback
restores the caller's path. Row pre-flight already pins the session to empty
before vetting and probe execution. The emitted recorded-conversion ALTER now
explicitly sets that same empty path; ordinary ALTERs keep their schema path.
A session SET before the ALTER also pins standalone `--sql` replay: unscoped
statements already assume the empty path, and scoped statements set their own.
The lowered statement is shared by apply, staged execution, connected/dev
rehearsal and `--sql` output, so none can reintroduce a schema-scoped resolution
of the approved expression. The plan-test preparation in this tree assembles
revisions and fixtures without binding or evaluating conversions; it has no
independent execution path to pin. Any replay of the lowered SQL retains the
statement-local pin.

Measured on PostgreSQL 16.15 and 18.6, with a custom `app.length` type using
`int8in`/`int8out`, `length('123')::text::integer` is admitted by the vetter
under an empty path and evaluates to 3. The old schema-scoped ALTER instead
resolves it as a cast to that type and stores 123, reaching an input routine
the vetter never judged. The empty-path ALTER stores 3. Unqualified user types
and functions that only bind on the session's app path now fail binding; their
non-built-in targets were already forbidden by the final audit. Qualified
references retain their ordinary guard/audit refusals. This does not pin
arbitrary declared expressions to empty or change formats or scratch policy.

Tests: `recorded_conversions_bind_probe_and_apply_on_one_empty_path` runs both
majors, checks caller-path restoration, session-only name refusals and row
pre-flight, then executes the real lowered SQL and requires 3. Reverting the
ALTER pin stores 123; reverting the vetter pin resolves a user function and
refuses valid builtin use. `modifiers_are_refused_before_parse_can_release_a_session_lock`
covers type-name OIDs, builtin collisions, quoted names, SETOF/RETURNING,
source arrays and unreadable name resolution on both supported majors.
<a id="dec-2392-1"></a>

**DEC-2392.1. A declared routine bound to a rebuilt type is rebuilt through the ordinary module path.**
A function or procedure whose input, output, array or argument default names
an enum or domain holds the old type's OID and blocks `DROP TYPE`. Measured on
PostgreSQL 16.15 and 18.6: dropping the routine before the replacement and
creating it after the swap preserves its signature spelling and makes it bind
the replacement. The type-rebuild census therefore classifies these `pg_proc`
edges as `Holds::Module`, using the shared dependent reader's `format_type`
identity arguments; it does not refuse them before classification. The same
rule covers domain rebuilds without another path, superseding the signature
refusals in DEC-1635.7 and DEC-1635.9.

The existing module rebuild drops the routine in class 0 and creates it in
class 14. Its dependency weave releases and restores views, defaults, checks
and triggers that call it. No ordering class, saved-plan field, SQL rewrite or
`CASCADE` is added. A routine the project does not declare still refuses by
name, as does a routine appearing after planning that the saved plan does not
drop. `before_a_rebuild` retains its owner, ACL and other carried-state checks;
this census admits no shortcut around them. A module rebuild still requires a
transaction and refuses staged planning. The declaration supplies the restored
body and parameter defaults, so their values must remain valid under the
replacement type.

<a id="dec-2456-1"></a>

**DEC-2456.1. Row guards use catalog defaults, forwarded through executed type renames, while the declaration record stays authored.**
A defaulted cell's guard expectation is the base snapshot's catalog read-back
spelling, not the authored expression installed over it for semantic diffing.
Enrichment follows that comparison, resolves columns by UID, and reuses the
existing `Cell::Default` and insert-default fields. A newly written default
keeps its after-side text; a retained one supplies the base catalog expression
for inserts, update before/unchanged cells and their postconditions, and deletes.
The transient planning hints carry catalog defaults through ordinary and
resolver re-derivations; neither Schema equality nor the authored record changes.

PostgreSQL's row emitter receives an explicit execution-position context.
Admitted lifecycle UIDs reconstruct the base and executed-prefix type maps;
`TypeRenames::resolved` and `TypeResolver` then forward each original cast once
through `TypeRenames::expression`. A new after-expression is not interpreted
as a base binding when a name is reused. Built-in conversions stay intact,
including mixed cast chains; quoted names and schema moves use the same adapter.
The emission prepares this context once for its certified input. Lifecycle
boundaries index the effective rename maps; first default-write positions
preserve the before/after distinction without scanning row-filled prefixes.
Transactional/staged lowering and staged statement-count loops reuse that
prepared position function. No plan cache is serialized or kept on the engine.
The literal-only gate remains: functions and other nonliteral defaults are
never evaluated as guard expectations. Enum label renames retain DEC-2346.2's
separate limit. The fields and loader shape are unchanged, so no format version
changes. This supersedes the mixed-cast default limitation of DEC-2346.2.

Live PG 16/18 tests cover rename/update/delete, a later row-only update/delete/
insert retaining old authored names byte for byte, outside edits (including
NULL) refusing and rolling back, changed/retained/unchanged defaults, quoted
schema moves, rename chains and a reused old name. Unit cases cover prefix
boundaries, built-in casts, source UID separation and nonliteral refusal.

<a id="dec-2400-1"></a>

**DEC-2400.1. A recorded drop's row requirement is vetted against the target
and checked under the lock held through its removal.** `Tombstone.require`
holds the owning table UID, verbatim predicate, recording operator and date; absence preserves
old ids/plan/state bytes. Connected recording refuses before the ids write,
unlike offline conversion recording (ADR-0020). Re-recording replaces the
requirement, omission preserves it and `--clear-require` removes it explicitly.
The UID selects intent; a table drop also selects its removed column UIDs.
Typed guard metadata travels with the certified drop and is rechecked against
the retained baseline before apply. It is never reconstructed from emitted SQL
or a tombstone's rendered address.
Recording resolves the selected retired UID through the target baseline, never
through the declaration's table address. The guard carries that table UID;
`PlanNames` resolves its holder and changed-column owners at each operation.
Referenced column UIDs are bound at Start, so table/column renames follow the
identity and an address reused by another holder cannot match. Missing identity
evidence refuses without an address fallback.

PostgreSQL extends the existing CHECK binding and DEC-2181.1 decoder, retaining
DEC-2378.1's Parse/Describe and modifier guards and DEC-2378.2's empty path.
The shared requirement vetter establishes apply's existing session pins before
binding, retaining the target's captured time zone, so recording, planning and
apply parse the predicate identically even under different session defaults.
`LIKE ... EXCLUDING ALL` copies the actual table's column type identities
without calling their modifier inputs; this was measured with an advisory-lock
witness on 16.15 and 18.6. The boolean CHECK retains the tree and its `conkey`
identifies referenced columns. Non-built-in code and volatile functions refuse;
subqueries, foreign-table references and non-boolean values fail binding.
Before binding, the shared lexer blanks literals and comments; parentheses
outside quoted identifiers must stay at nonnegative depth and finish at zero.
This keeps the predicate inside both the binding CHECK and the execution count,
whose different wrappers must never change its meaning.
Same-plan changes of referenced columns and rebuild-source identities require
separate plans, without expression substitution or another PostgreSQL parser.

Inside apply's READ COMMITTED transaction, ACCESS EXCLUSIVE is acquired directly,
without ONLY and without a weaker lock to upgrade. The vetter's rollback is a
savepoint after that acquisition, so it releases neither the table nor its
children. The count's fresh snapshot follows lock acquisition and the lock is
held through the drop and commit. Readers wait too. `count(*) WHERE (predicate)
IS NOT TRUE` fails on FALSE or NULL and returns the full bigint violation count.
Unreadable security/count evidence, a query error and missing privilege refuse;
ordinary probes' unchecked fallback cannot apply. No new timeout is introduced.
Every consumer executes the typed guard or refuses, including transactional
rehearsal, unframed/staged execution and standalone SQL export. SQL Server's
parser core and later integration remain separate PRs of #2400.

Pinned on PostgreSQL 16 and 18 by the guarded-drop recording/apply regressions,
the late-row rollback witness, the own-column/built-in audit tests, RLS and
privilege refusals, and the partition lock/writer-wait regression.

<a id="dec-2400-2"></a>

**DEC-2400.2. SQL Server connects the closed predicate tree to recorded drops.**

Recording, planning and apply reuse the UID-bound requirement, checksum,
dependency checks and consumer hooks of DEC-2400.1. SQL Server resolves only
columns of that holder through catalog collation, reads actual major/version
capabilities, and binds the regenerated PR 2a tree with Describe. The recorded
text never becomes executable SQL. Referenced computed and CLR columns refuse
in v1, with a stored-column/non-CLR-type remedy and the transition CHECK or
planned assertion alternatives; unreferenced columns do not refuse.

The `COUNT_BIG(*)` itself takes `TABLOCKX, HOLDLOCK` in the caller's active,
committable drop transaction. It counts CASE's FALSE and UNKNOWN branch, and
retains the table X lock across all partitions through DDL and commit. A
separate TOP query is unnecessary. The hints belong on the count too: measured
on 17.0.4075.5, a pre-existing SNAPSHOT saw zero late violations without the
hints and one with them. Writers wait; versioned readers may continue. Existing
lock-wait and timeout behavior applies without an upgrade or new knob.

One pin block scopes binding and counting inside `sp_executesql`: LANGUAGE
us_english, DATEFIRST 7, DATEFORMAT mdy, ANSI_NULLS ON, ANSI_WARNINGS ON,
ARITHABORT ON, ARITHIGNORE OFF, CONCAT_NULL_YIELDS_NULL ON and
NUMERIC_ROUNDABORT OFF. Dates, weekday/week calculations, NULL concatenation,
arithmetic errors and numeric rounding agree across record, plan and apply.
The caller's settings restore on success and error; transaction locks remain.
The AST brackets identifiers, ANSI_PADDING affects storage only, and collation
stays with the actual target.

An enabled RLS FILTER policy refuses even for dbo, with a disable-policy and
transition CHECK/assertion remedy. Disabled and block-only policies are safe
for counting. Complete policy visibility requires database VIEW DEFINITION
and no effective object/schema metadata DENY, reusing preflight's proof.
Unreadable catalog, missing privilege, query error and unreadable/negative
count never permit removal. Guard admission no longer depends on recorded-conversion support; SQL Server
conversions remain unsupported. Shared lowering attaches guards on prepared and
ordinary routes, refuses staged/empty guarded emission, and shares the count
refusal with PostgreSQL. Export and unframed consumers still refuse. The AST
is ephemeral: schema set 74, identity v1 and state v35 are unchanged.

<a id="dec-2563-1"></a>

**DEC-2563.1. A user function whose stored body provably reaches only built-in code is admitted by the built-in-only decoder (PostgreSQL, tier 1).**
(#2563, slice 1; the first of three tiers of the design that #2046 left for a
later issue. Tiers 2 and 3 follow in later slices.) DEC-1635.4's decoder refused
every function a role wrote, because it could run anything. A `LANGUAGE sql`
function written `BEGIN ATOMIC` or `RETURN` is different in kind: PostgreSQL
stores its body parsed, in `pg_proc.prosqlbody`, in the node format of `conbin`.
The same decoder therefore proves the body, and a body that calls another such
function is proven by recursion. A function it admits runs only built-in code,
which is what the proof already admitted, so nothing new is trusted, recorded or
pinned and no format changes.

One mechanism serves every vetting site. Both the type walk (domain CHECK and
DEFAULT at creation, an `ADD COLUMN`, an external reference) and the
table-expression sites (a conversion's `USING`, a row requirement, a copy
conversion) call the same step on the trees they decoded. It appends each
admitted function's body, under the use that reaches it, to the list those sites
already judge. The `RUNS_SQL` list, owner trust, volatility and user types then
apply to the bodies as to the expression; no second path judges a body.

A function is admitted only when all of these hold, and each refusal names the
function and the reason (string body, language, volatility, `SECURITY DEFINER`,
the shape or a type of the body or signature, a call cycle, depth, or a callee
refused for one of these, by name):

- `LANGUAGE sql` with a non-null `prosqlbody`. A string body (`AS $$...$$`) is
  text the catalog does not parse and stays refused, as plpgsql, C and every
  other language do;
- `IMMUTABLE`, a plain function, not `SECURITY DEFINER`, with no planner support
  function and no OUT parameter;
- its argument and return types, and every type its body names, are built in.
  The executor coerces the result to the declared return type and a user type
  would bring its casts and its domain CHECKs, which no node of the body names;
- its body is a list of plain `SELECT` target lists over no relation. A table,
  view, CTE or subquery brings row security, rules and view bodies that no node
  of the `Query` names, so every other part of a `Query` must be empty. The rule
  is "empty unless listed", so a field a later release adds can only refuse;
- everything its body calls, including the function an operator runs and the
  comparison function of a row comparison, is built in or proven the same way.

Recursion is bounded: a function whose longest call path has more than 16 user
functions is refused, and so is an expression that reaches more than 1,000. The
depth is computed over the call graph and never from the order functions were
read in, so naming every function of a chain in one expression cannot hide it:
the head of a 17-function chain is refused and the rest are admitted.
A cycle (`CREATE OR REPLACE` lets `a` call `b` and `b` call the old `a`, or a
function call itself) refuses every function on it and every caller of it.
Absent, empty and unreadable are three answers: a missing `pg_proc` row is a
failed read; an empty body (`BEGIN ATOMIC END`) calls nothing and is admitted; a
body the decoder cannot read is a refusal and never "no calls".

Every function is read in the caller's transaction, a level at a time, so a
function replaced between plan and apply is vetted as it is then. Tier 1 adds no
trust: whoever owns an admitted function can still replace it after the read,
which the existing owner rule covers for every routine on the path, so an
untrusted owner is named and a declared one is not. The table-expression sites
have no declared roles, so there the engine's own rule (a superuser, or a role
that can `SET ROLE` to the deployer or to a superuser) decides. A user function
still refused here keeps `Why::NotBuiltin`, so `pin_type_routines` still pins
it as a root, unchanged (DEC-2181.2).

Tests: `a_function_with_a_built_in_only_body_is_admitted_alone_and_in_a_chain`,
`a_function_that_cannot_be_proven_is_refused_by_name_and_by_reason`,
`the_owner_of_an_admitted_function_must_be_trusted`,
`a_function_replaced_between_two_reads_is_judged_by_its_current_body` and
`requirements_and_conversions_admit_a_function_with_a_built_in_only_body` on
16 and 18; `domains_over_built_in_only_function_bodies_are_vetted_and_applied`
and `a_function_replaced_between_plan_and_apply_is_vetted_as_replaced` through
plan and apply; and the unit tests over trees captured from both majors in
`resolver/capture/body_tests.rs` and `input_path/body.rs`. The `AS $$` form of
the earlier refusal fixtures stays refused.

<a id="dec-2520-1"></a>

**DEC-2520.1. Declaration execution outside the approved plan uses typed single-command boundaries.**
Scratch reconstruction and the types-only vet execute a separately lowered
program. Their typed tables/types/modules still contain verbatim SQL
expressions; typed outer structure does not make a statement tail safe. The
approved-plan execution path remains unchanged.

The emitter retains native-command boundaries alongside its rendered SQL.
Scope setup, each typed DDL item and cleanup are kept separately; domain
alteration commands are separated where the emitter builds them, never by
splitting SQL text. The original rendered plan SQL and checkpoint grouping are
unchanged, including serial sequence creation and ownership. The two scratch
callers share the PostgreSQL executor, using empty-parameter extended execution
so the server parses one command before executing it. Scope cleanup is attempted even after refusal; enclosing
transactions/savepoints still own rollback and scratch release.

A syntax/multiple-command refusal in type vetting names its declared type and
expression parts. Other advisory availability and managed-code rules remain.
Reconstruction retains its declaration-named failure and records the failed
native command so server positions and excerpts use the SQL actually submitted,
including after a scope prefix or earlier command. Literal semicolons and
dollar-quoted routine bodies remain one command. Unknown or invalid declaration
text is never repaired with a lexer. This in-memory emission metadata changes no saved plan, state or
published schema format.

The target rebuild probe remains unchanged: rebuild qualification permits only
plain copied columns (no value sources, computed columns or partition column
overrides), and the factory removes keys, CHECKs, indexes and foreign keys from
its temporary table specifications. Identifiers and partition bound values are
quoted, types are normalized, and storage values are literals. Thus declared
expressions do not reach the temporary DDL; the CHECK appears only in the
approved plan. Copy USING expressions are already vetted with extended
execution in input_path::vet_in_transaction (DEC-1635.4). Live cases pin both
early default refusal and CHECK exclusion without executing the plan. The apply-time probe consumes the verified saved plan.


<a id="dec-2394-1"></a>

**DEC-2394.1. A foreign key re-added around a recorded conversion counts
orphans over the converted stored rows on either side (#2394).** This amends
DEC-2359.1's unchecked orphan probe. The stored SELECT reads the unchanged,
vetted expression over its own table's row, with the exact assignment cast
shared with the conversion's own probe, including the target type modifier.
No SQL text is substituted and no guard for the old value's plain cast is
applied to the expression's result. Vetting still precedes pre-flight; the
empty search path and read-only framing are unchanged.

Only the foreign-key stored branch opts in. Planned inserted/updated key
values retain their unchecked policy where a recorded expression cannot be
projected, rather than evaluating the conversion twice. Unique, primary-key,
filtered-index and CHECK probes keep their existing policies; changing their
admission is outside this issue. A partition inherits its parent's conversion
expression and evaluates it against its own row. Live cases on PostgreSQL 16
and 18 pin matching transformed keys and orphan refusal on either end before
any ALTER TABLE, witnessed by a sequence that survives transaction rollback.


<a id="dec-2394-2"></a>

**DEC-2394.2. Recorded FK projections require apply-time immutability facts
for the complete assignment, shared by both key ends (#2394 ready review).**
A self-reference converted with `random()` always references its own stored
value, but two probe evaluations need not agree. Stable expressions also run
in a different transaction from apply. Thus DEC-2394.1's stored projection
requires all bound function/operator calls and assignment casts to be
IMMUTABLE. Conversion vetting reuses its existing routine-volatility read,
includes the exact assignment projection, and records one decision per
conversion. SQL value primitives are nonrepeatable even without a function
OID. Type-handler dispatch reuses the existing type reach and routine reads,
conservatively requiring all bound types' handlers, including unused ones, to
be immutable. This may leave a safe
expression unchecked; it cannot turn an unknown binding into a predicted value.

These facts are transient, never saved-plan data. The pure preflight consumes
the facts; absent or non-immutable conversions carry a distinct unchecked
reason naming the expression. Vetting remains mandatory, and ordinary
conversion probes still evaluate admitted stable/volatile expressions. PG16/18
cases pin `random()`, `now()`, SQL clock primitives, settings, assignment and
I/O casts beside the immutable orphan/matching controls.

<a id="dec-2354-1"></a>

**DEC-2354.1. Retained enum-label CHECKs advance their authored record only after target-bound equality.**
With a selected resolver, a separate unsealed scratch goal creates the before
type graph and empty carriers, binds the live CHECKs, emits the approved type
and label renames, and binds the declared expressions on those same carriers.
The complete covered node trees compare with constant values preserved and
only source locations ignored. Binding-only capture still discards Datum
bytes; its AST equality is never expression equality. Unsupported trees,
unavailable scratch or TEMP, changed bindings and absent routines retain the
ordinary rebuild. No SQL literal is forwarded through a label rename.

The differ consumes neutral answers before constructing its immutable plan.
A retained expression carries its logical target, exact before/after authored
text and rename anchors on RenameEnumValue. Plan 58 and schema set 83 carry
this contract, after master's published schema set 82. Admission validates the
target and anchors. Apply holds ACCESS SHARE on each retained table before
DDL, independently binds the saved new expression on an empty target TEMP
carrier after the rename, and compares it with the same validated local
CHECK's identity and tree. Only that verified expression loses closing byte
comparison; routine pins and every other field stay enforced. A failed
comparison rolls back without advancing the record. Staged checkpoints keep
the old declaration; closure rechecks in a transaction holding the relation
lock through recording, including a closing-only resume.

This first part retains CHECKs only. Defaults keep AlterColumnDefault and its
ordinary table lock. Offline and unproved plans keep DropCheck/AddCheck.
The ledger stores the actual read-back and advances only the approved
expression payload, so applying a saved plan needs no checkout or resolver.


<a id="dec-2354-2"></a>

**DEC-2354.2. Retention compares logical column identities across physical attribute layouts.**
A real table and an empty carrier assign attribute numbers independently.
Reordering and dropped-column holes must not turn a valid CHECK retention into
an apply refusal. Candidate admission matches the existing column names and
UIDs without requiring physical order. Each bound expression carries its
logical table and the live catalog's positive, non-dropped attribute-to-name
map. Equality maps both `varattno` and `varattnosyn` through these identities;
it never discards either field. Missing attributes, system/whole-row variables,
or another relation/query level cannot prove equality. Type, collation, value
and all other covered fields remain significant. Scratch rebinding and fresh
target verification share this mapping; the latter still pins the same CHECK
OID and raw tree while holding its relation lock. These transient observations
change neither the saved plan nor the authored record format.


<a id="dec-2354-3"></a>

**DEC-2354.3. Retained-expression binding executes exactly one statement.**
A retained CHECK is a declaration expression, not an approved SQL batch.
Embedding it in a simple-query batch can execute trailing statements or COMMIT
that the emitted plan never shows. Scratch and fresh apply verification share
the emitter's command boundaries and the shared PostgreSQL executor
(DEC-2520.1), using the extended protocol with an empty parameter list: the
server parses exactly one statement before executing any of it. The common
executor sets and restores the write search_path as separate commands and
attempts cleanup even after refusal; never send the wrapper through batch_execute. A refused bind names
its table, and apply names the retained CHECK. Failed scratch proof keeps the
ordinary named DropCheck/AddCheck plan or refuses; it cannot endorse retention.

A semicolon inside a string literal is ordinary expression text. A comment-only
tail is accepted only when it leaves a complete single wrapper statement;
a line comment that swallows the wrapper's closing syntax refuses. This uses
the engine's parser, without SQL splitting or a text blacklist. Apply rebinds
before recording and rolls back on refusal. Neither the payload nor any format
version changes.

<a id="dec-2395-1"></a>

**DEC-2395.1. The existing FK type-compatibility refusal also covers added
keys and keys carried by created tables (#2395).** This completes the new-key
case DEC-2359.1 left to apply. The same dialect fact and declared after-state
column lookup decide every pair; no second compatibility table or engine read
is introduced. A key with neither a retyped end nor an introducing change is
left alone, rather than revalidating the whole stored schema.

With neither end retyped, the existing diagnostic asks both declarations to
agree. Its endpoint flags select that neutral repair; retype findings retain
their directional flags and wording. This keeps the schema differ's sole
call site unchanged. Unknown type pairs (including the existing array/domain
policy) and dialects without a compatibility fact still refuse nothing.

<a id="dec-2354-4"></a>

**DEC-2354.4. Column defaults share retained-expression proof and verified writeback.**
A label rename preserves the enum value identity inside a column's bound
DEFAULT. Measured on PostgreSQL 16 and 18, `pg_attrdef` keeps both its OID and
`adbin`; `pg_get_expr` prints the new label for enum constants, including
arrays, while text-to-enum casts keep their original text. Binding does not
evaluate a volatile default. Text replacement therefore cannot prove equality.

Extend the same typed target with a column UID and column reference. The
paired scratch binder installs a DEFAULT on that column of the same empty
carrier, so PostgreSQL applies the actual target type's assignment coercion.
Both surfaces use the single-statement helper of DEC-2354.3. The existing
value-preserving decoder and verified column maps compare both surfaces.
Missing capabilities, unsupported shapes, unequal trees, unavailable resolvers
and offline planning keep the ordinary AlterColumnDefault.

Apply uses the same Held::verify and TEMP carrier, pins the observed default's
OID and raw tree across execution, and holds ACCESS SHARE through recording.
Only fresh equality permits the payload's authored default to advance and
relaxes that expression's closing byte comparison. A changed default or forged
payload cannot produce a false record. Staged checkpoints keep the old authored
expression until verified closure, including a closing-only resume. No default
is evaluated or altered on the real table for a proved retention.

Plan 59 adds the column-default target. Schema set 84 archives the complete
published set over PR 1's set 83. Existing archives remain unchanged. The state
format stays unchanged because declared defaults already have their own
expression and binding maps.

<a id="dec-2447-1"></a>

**DEC-2447.1. Exact installed extensions are read-only managed state.**

PR A adopts a database-global immutable extension name with an `e_` UID,
explicit schema and required nonempty quoted version. Version text is opaque
and exact. Rename annotations are refused. The neutral Schema owns definitions;
ids version 1 adds a default-empty, skip-empty extensions map. State version 36
records it, and supported older snapshots own none. Empty maps preserve older
serialized state/checksum shapes. Published schemas advance as a complete set;
this slice adds no executable Change and does not advance the plan format.

PostgreSQL reads every installed package, including system bootstrap plpgsql,
in the same catalog snapshot. Missing, malformed, duplicate and empty required
fields refuse; a read failure never becomes an absent package. Full pull writes
all installed packages and preserves existing identities. Connected comparison
and verify keep the recorded managed scope. An installed unheld package requires
explicit pull/baseline adoption; declaring it alone cannot claim ownership.

CREATE, DROP, UPDATE and SET SCHEMA differences use the differ's existing named
unexpressible-drift/refusal channel. No successful executable plan can discard
one of these differences. Extension code risk, required rehearsal, drop intent,
member evidence, lifecycle operations and provider-type support belong to the
remaining approved #2447 slices rather than placeholder executable operations.

The census carries extension notices by raw package identity beside ordinary
unheld notices. Full pull represents them as declarations; connected planning
reports packages outside recorded extension ids. Unsupported extension comments
remain notices. The existing system-OID and direct-e plus internal/automatic
member projection rules remain in force: plpgsql is pulled but does not become
an unheld-system advisory, while unrelated objects sharing a package schema
stay visible. Real PostgreSQL 16/18 tests pin adoption, no-op comparison, native
version/schema/missing-package drift, lifecycle refusals, old scope, members
and comments. Type-provider acceptance and executable extension transitions
are deliberately not claimed by this read-only contract.


Scratch bootstrap is not a requested lifecycle transition. Its comparison base
retains the exact adopted extension definitions and identities, but no ordinary
managed objects. Before compiling those objects, both resolver and rehearsal
require each package to be installed on the isolated scratch at the exact
version and schema. The operator provisions it through the existing externals
file on run-owned or supplied scratch; PR A never installs or alters a package
itself. An
absent or mismatching prerequisite refuses by name, without substituting a
server default or skipping the package. The existing environment compatibility
check still requires target versions to be available on scratch. This rule
keeps extension code execution/provider certification in the later slices;
real-target CREATE/DROP/UPDATE/SET SCHEMA differences keep their refusals.


<a id="dec-2447-2"></a>

**DEC-2447.2. Installed inventory is not ownership; bootstrap verifies package prerequisites.**

A raw PostgreSQL read includes all installed packages, while a programmatic
model or a managed-scope cut can omit unheld packages. Compare extension
lifecycle only for names held by an extension UID on either side. Inventory
alone cannot request CREATE or DROP, including when it appears only on the
read-back side. An explicit adoption, identity replacement, removal, version
change or relocation remains subject to DEC-2447.1's named refusal in an
ordinary plan. Neither a package name, a system schema, an OID nor an available
server-default version grants ownership or exempts a managed difference.

Measured on pinned PostgreSQL 16 and 18, template0 starts with plpgsql only.
The available default for citext differs across the two majors; hstore and
citext installed with their server defaults, including citext in pg_catalog,
are inherited exactly when their database is used as a template. Thus being
preinstalled is a property of the target, not a hard-coded package category.
Full pull continues to declare every installed package with exact metadata.

Connected bootstrap is an explicit adoption into an empty ordinary managed
set. As with standing cluster roles and scratch bootstrap, its declared
extensions must already exist. Form its ordinary-object plan over just the
adopted package prerequisites, then verify exact name/schema/version under
the deployment lock and again in the read-back being recorded. Record only
the declared package identities after those checks. Missing or mismatching
packages refuse before object creation; standing ordinary objects still refuse.
Bootstrap never installs, upgrades, moves or drops a package. A --sql script
checks the same exact metadata on its replay target before any managed DDL.
An initial offline authoring preview with no historical model carries only
assumed package prerequisites and says they are unverified; it does not mint
permission for lifecycle DDL or an executable deployment plan.
State, plan and published-schema formats do not change.


<a id="dec-2447-3"></a>

**DEC-2447.3. Extension management requires explicit selection before adoption.**

This amends the sentences in DEC-2447.1 and DEC-2447.2 that full pull declares
all installed packages. Pull still reads the complete installed inventory
strictly, but selects new packages only through repeatable `--extension NAME`.
Existing extension declarations and held identities remain selected and refresh
on later pulls, forced ones included. Unknown or uninstalled selections refuse
by name before any publication; unreadable declarations, identity history or
inventory cannot become an empty scope. `init --from` has no package selector
and leaves installed packages unselected as well.

Installed unselected packages gain neither declarations nor identities. Pull
prints their names and exact versions on one line, followed by a command to
opt one in; both lines are absent when every installed package is selected.
Pull has no JSON output. Selection writes desired files, not adoption into
database history: only explicit baseline or checked bootstrap records the
selected packages, after exact name/schema/version verification. Neither
operation discovers additional packages. Ordinary planning still refuses
unheld adoption before that recording.

Measured on PostgreSQL 16 and 18, stock plpgsql can be reinstalled with a new
OID, citext can occupy pg_catalog, and arbitrary packages can be inherited from
a template. Thus neither name, OID, namespace nor server-default version
expresses management intent. Already minted identities remain managed; there
is no reliable provenance that permits silently releasing earlier automatic
adoptions. Missing managed packages on scratch/reconstruction refuse by name:
provision the exact version/schema externally. Logical scope cuts must project
both definitions and identities together. PR A installs no package and infers
no default version; lifecycle and provider-code support remain later slices.

<a id="dec-2447-4"></a>

**DEC-2447.4. A package's provider manifest is logical, one snapshot, and carries no owner.**

The first half of #2447 PR B adds the reusable evidence a later pinned CREATE
needs, and no executable capability: no Change, no risk class and no format
change. `pbps_model::ExtensionProvider` records a package's schema, exact
version, prerequisite names and member closure. A member is the engine's own
rendering of an object address (class, name parts, argument types) for the
direct `e` members and their internal and automatic subsidiaries, the closure
the census already projects out of independent declarations. A user routine
that only `DEPENDS ON EXTENSION` (an `x` edge) and an ordinary object in the
package's schema are not members. Physical TOAST storage is not a member
either: a package-owned table with a toastable column reaches a TOAST table and
its index through an internal edge, and both are named after the owner's object
number (measured on PostgreSQL 16 and 18). They are excluded by what they are
(`relkind = 't'`, or an index on such a relation), not by name shape, and the
logical owner stays a member.

It holds no object number, no owner and no library path. A number means
nothing on the other server, an owner depends on who installed the package
(measured on PostgreSQL 16 and 18: a trusted install by a non-superuser leaves
the members owned by the bootstrap superuser), and a path is not a content
digest. Owner and relocation proof belong to the UPDATE and SET SCHEMA slices.
Differences are sentences naming the changed field or the missing and
unexpected members; a renamed member is a removal plus an addition.

One static statement reads every package with its prerequisites and members, so
the closure is one snapshot. Absent, empty and unreadable stay distinct: a
member the engine can no longer name is a refusal that asks for a rerun, never
a smaller closure. Installable versions come from
`pg_available_extension_versions`, not from update paths, whose endpoints can
lack an installation script. A pin is installable only when that exact
version is listed. A fixed control schema must equal the declared one, and a
prerequisite must be declared with a pin or already installed: the scratch and
the target never choose a default for it, as `CREATE EXTENSION ... CASCADE`
would. The same sentences serve the target and the scratch.

The scratch gains two functions that nothing executable calls yet: the
requirements a plan's new packages place on it, and the manifests read from it
after the plan's statements ran there. The existing exact-prerequisite check
now shares the inventory read with the catalog batch. Installer privileges are
not part of this slice because they decide a CREATE, not a comparison.

<a id="dec-2447-5"></a>

**DEC-2447.5. Catalog objects are one pattern macro, and the classifier is built from it.**

Roles and types are listed together in about forty exhaustive matches that treat
them alike ("no effect here"). A third database-global kind (a PostgreSQL
extension, #2447 PR B2) would have meant a new line in each. They now use
`catalog_change!()`, which expands to exactly the six Create/Drop/Rename
patterns they used to list, and `Change::catalog_object() -> Option<CatalogObject>`
is the total classifier built from the same macro and naming every other
variant. The refactor changes no output: the macro expands to the same
patterns, and every converted match is still exhaustive, so a pattern the
macro missed would not compile.

A method alone cannot do this. A guard such as
`c if c.catalog_object().is_some() => ..` does not count towards
exhaustiveness, so the match would need a `_ =>` arm, and a wildcard on `Change`
is what lets a new variant pass every consumer unseen (ORDERING, "Keeping this
current"). The macro keeps the matches exhaustive with no wildcard.

The cost is stated at the macro: a kind added to it joins every arm that uses
it, with no compile error, so adding a kind means reading each
`catalog_change!()` site and taking the kind out where it differs. Sites that
are not exhaustive matches (`matches!`, `if let`) and arms that differ per kind
or list one kind or one action were left as they were, so a new kind is
reported by the compiler wherever it has to be decided. Enum value and domain
edits, grants and revokes act on a catalog object and are not one.
`resolver/scope.rs` was left unconverted while #2614 changes it.

<a id="dec-2447-6"></a>

**DEC-2447.6. A package is created by a pinned `CREATE EXTENSION` that is rehearsed, sealed and vetted.**

A declaration that holds an `e_` identity for a package the target lacks is one
`Change::CreateExtension { uid, name, definition, requires }`, emitted as
`CREATE EXTENSION name SCHEMA schema VERSION 'v'` and nothing else. `IF NOT
EXISTS` would adopt a package that is already there, and `CASCADE` would
install a prerequisite at a version nobody approved. The install script is code
pbps did not write and the plan cannot show, so the change carries a new gated
risk class, `extension-code`, and the plan format is 60.

The statement runs only from a plan whose rehearsal read what the script
installs. The rehearsal replays the plan on the resolver scratch, which has no
copy of the package beforehand and is given the package's schema first (the
target was checked for it), and reads the package's manifest (DEC-2447.4)
from the scratch after the plan's own statements ran there. Packages the
project already manages are still provisioned on the scratch through its
externals file, as DEC-2447.2 requires. The plan seals
one manifest per create in `extension_pins`, in the checksum like every other
pin, and admission refuses a create with no pin, a pin with no create, and a pin
whose uid, name, definition or `requires` disagrees with its change. Without a
scratch, with the rehearsal turned off, with `--sql` or with `--dev` there is
nothing to pin, so each of those refuses by package name. An offline `plan`
shows the create as an unsealed preview instead, because the first plan is where
the `e_` identity is minted and a refusal there would leave `plan --db` refusing
`identity.stale` with no way to get one. The preview is never applyable: its
saved plan has the preview origin and is refused at apply, and even one edited
to claim a database origin holds a create with no pin, which admission refuses.

Planning asks the target before it writes: the exact version is listed, a fixed
control schema equals the declared one, each prerequisite is declared with a pin
or installed, the schema exists, the name is free, and the connected role can
install it. Measured on PostgreSQL 16.15 and 18.6: a superuser always can; any
other role can install a package whose control file does not ask for a
superuser with no further privilege, and one marked `trusted` only with `CREATE`
on the database; an untrusted package that asks for a superuser is refused;
`CREATE` on the schema is asked of none of them. The apply asks the same
questions again under the lock, before its first statement, and runs the
statement in its own transaction, where the vet holds what the engine now has
to the sealed manifest. A difference, an unreadable read or an absent package
rolls the install back and records nothing. The closing guard knows exactly the
plan's creates: a package may appear only in its pinned definition, and a
create that did not take effect fails it.

The published JSON schemas do not change: no risk class or change kind is an
enumeration in them, so the schema set stays where it was.

A create is answered `false` by the resolver assessment (`moves_bindings`), and
that is a stated limit, not a proof. Measured on PostgreSQL 16 and 18: a package
may add an operator or function that matches an argument type better than what
the path found before (intarray's `@>` on `int[]` beats the built-in `anyarray`
one). A stored view, a column default, a check and a `BEGIN ATOMIC` routine keep
the binding they were made with; a statement run later in the plan, a
string-bodied SQL routine and a plpgsql routine bind the package's operator at
call time; the same package in a schema off the search path changes nothing.
citext adds nothing that rebinds (its casts into citext are assignment-only, and
an unknown literal prefers `text`). DEC-1515.1 would make the answer `true`, but
`true` sends every kept surface to a resolver that cannot describe a package the
target lacks, so no package could be created in a project with a view. The
rehearsal and the read-back are faithful to what the engine did (the scratch has
the same package), so nothing is refused or recorded wrongly; only the
assessment's "unaffected" count does not cover a create, and answering it soundly
needs the resolver to hold the package, a later slice. A plan that creates a
package and also needs the resolver (a new table beside a kept view, say) is
refused by name before the resolver runs, with the two-plan remedy: plan the
package alone and apply it; once it is installed and managed, provision it on the
scratch through its externals file (DEC-2447.2) and plan the rest. It used to
fail late with an internal error. A plan with a create never carries resolver
evidence, so no saved plan, staged or transactional, reaches that sealing.

Order is a factual edge, not a class number. A create sorts in class 7 with the
type creates and waits for each package of the same plan its control file
requires (`Is(Extension, Final)`); a prerequisite already installed adds no
edge, and one neither installed nor created is refused with the target facts
before a plan exists. The `requires` list is in the change, so a saved plan
orders the same way. The resolver's bootstrap is still handed the declared
packages already installed, and refuses a create that reaches it.

Adding the kind to `catalog_change!()` made it join forty exhaustive arms
(DEC-2447.5), and each was read. All forty join: none asks about tables,
columns, rows, constraints, modules or an existing binding, or reaches a dialect
that cannot receive the change. Both pg preflight sites (`build`, `probes`) were
expected to carry the target facts and do not, because the planner and the
apply opening read them before any probe is built. The arms outside the macro
were decided one by one: the `subject` of the change names the package, and the
walks that rebuild the identity maps in `identity/type_refs.rs` rebuild the type
map only, so a package changes none of them.

Amended by DEC-3502.2 (#3502): planning and apply no longer ask whether the connected role can install the package; the engine refuses `CREATE EXTENSION` at `apply`.

<a id="dec-2447-7"></a>

**DEC-2447.7. Only the package's own name is claimed; its members are read back, not ordered.**

The members of a package are known only after the rehearsal, which is after the
order is decided, so they cannot be an input to ordering. The create claims the
package's own database-global name and no member name. A member that the
declarations also manage as their own object (a table, view, type or routine
matched exactly by schema, name and signature) would have two owners, and the
plan is refused by name after the rehearsal, before it is sealed. A collision
with an object the target holds and pbps does not manage is the engine's own
refusal inside the apply's transaction, rolled back, and the message names the
statement. Handing a name over between a package and another object belongs to
the DROP and UPDATE slices, and the use of a member by a declaration to the
slices after them.


<a id="dec-2447-8"></a>

**DEC-2447.8. A package is dropped by `DROP EXTENSION RESTRICT` that is sealed, vetted before and confirmed after.**

`Change::DropExtension` (`destructive`, class 18 with `DropType`) drops a package
that a recorded human intent retired (DEC-2447.9). `RESTRICT` alone is not the
contract. Measured on 16.15 and 18.6, it also deletes every object marked
`DEPENDS ON EXTENSION` (an `x` edge: function, procedure, trigger, materialized
view, index) and every member, including a table a user added with
`ALTER EXTENSION ADD TABLE`, rows and all; and a user index on a member table is
an `a` subsidiary of it. So the drop is judged against what the engine would
reach, read from `pg_depend` (`extension_provider::drop_facts`, one static
statement; an object the engine can no longer name is unreadable evidence, never
a smaller set): **members** (the manifest, TOAST excluded as in DEC-2447.4),
**outside** (the reach minus the members: the `x` objects and what hangs off
them) and **blockers** (normal dependents, which make the engine answer 2BP01: a
view or default using a member function, a package that requires this one, and
a member of such a package, reported as that package so that dropping both
clears it).

The differ (`extensions::drops`) carries an object only where this plan removes
it: an outside object or a blocker that is a managed module this plan drops
(a routine by signature, a view or materialized view by name, a view's `_RETURN`
rule as the view, a trigger by table and name; `ProviderMember::module`) becomes
an ordering edge, and a package that requires this one and is dropped by the
plan is a `requirers` edge (a package that stays is refused). Everything else is
refused by name with the remedy, because an `x` edge is a user's mark and never
permission to delete. Indexes, tables and defaults are not carried: they are
refused with a two-plan remedy. **Limit, stated:** carrying them needs a mapping
from a catalog address to a plan change for each kind, and no case measured needs
one yet.

The plan is **sealed** (`Plan::extension_drops`, plan format **61**): the
target's manifest at plan time and the outside set the plan accepted, covered by
the checksum; admission demands one pin per drop, a tombstone with a reason and
no live entry for the uid, and that a requirer is dropped by the same plan. State
and ids are unchanged: the tombstone is the generic one. The apply asks again in
the statement's own transaction (also for a staged run): **before** the statement
the manifest must equal the sealed one (a member added since the plan, a
removed one, refuse), nothing may block, and no outside object may be present
that the plan did not accept; the reach is remembered in a temporary table that
ends with the transaction; **after** it the package is gone and every
remembered object is (`pg_describe_object` of a vanished object is NULL, measured
on both). A difference rolls the drop back and records nothing. The opening
check also asks the role: measured, `DROP EXTENSION` needs ownership only (a
superuser, the owner, or a member that inherits the owner's privileges,
`pg_has_role(current_user, extowner, 'USAGE')`); `CREATE` on the database is not
asked, and a role that is not allowed is refused at planning and at apply with
the owner named. The closing guard expects the package standing as pinned until
its statement and gone from the close on.

Order is by facts, not a new class: the payload names the packages and modules to
wait for (`Absent` effects), the differ's draft ranks a package after its
requirers (`extensions::depths`, which counts drops the other way round), and the
name is released. A same-name drop and create in one plan is refused (the
identity-replacement refusal now names the two-plan remedy). The adoption of a
package is a drop's mirror and not a rename: names are immutable.

**`moves_bindings` stays `false` for a drop.** Answering `true` was tried and
measured: it sends every kept surface to a resolver whose scratch holds the
package through its externals file, and the closing evidence then omits a
prerequisite the plan removes ("resolver evidence omits a required prerequisite",
an internal error, on 16 and 18). What a drop does to a kept surface is bounded by
the engine: a stored view, default, check or SQL-bodied routine that uses a member
is a dependent (a blocker, refused first by name); only a body bound at call time,
plpgsql's, finds nothing once the member is gone, which is the resolver's
documented observation limit and is not refused lexically. A drop beside another change that does need the resolver is refused by name before it runs, as a create is (`resolution::package_changed`, measured: it failed late with an internal error), with the two-plan remedy: the drop alone first, then the rest.

All forty `catalog_change!()` arms were read again for a drop. All join: the drop
reads no table, column, row, constraint or existing binding, `drop_impact`'s
`drop_blockers` is the reader for table-like drops and a package has its own
(`drop_facts`), and SQL Server never receives the change (the differ refuses
extensions there, and its emitter says so by name). Two arms are pinned by tests
and not left to the macro: the closing guard, and `touches` (a package touches
no table, as a create does). A rehearsal is not required for a drop: when the
project rehearses, the drop replays on the scratch and converges, and its
evidence is the target's, not the scratch's.

Amended by DEC-3502.2 (#3502): the opening check no longer asks the role; the engine refuses a `DROP EXTENSION` of a package the role does not own.

<a id="dec-2447-9"></a>

**DEC-2447.9. A drop is a recorded human decision, through the mechanism every other drop uses.**

`pbps drop-extension NAME --reason R` (and `pbps intent --drop-extension NAME
REASON`) records `Intent::DropExtension`; identity resolution turns the uid into a
tombstone (`was`, `dropped_at`, `reason`, `operator`), and a removal with no intent
is `Blocker::DropExtensionNeedsReason` (from the baseline inventory, because a uid
the target never installed is simply forgotten), shown with the command to run
and asked as its own question by the prompt. The command's name is one constant
(`report::DROP_EXTENSION`) and a test ties the batch flag, the command and the
printed remedies to it. No `plan` or `apply` flag, environment variable or YAML
field supplies the intent, and `--allow destructive` never does: risk approval and
identity intent stay two gates. The design wrote `pbps drop extension`; `drop` is
already the column command, so the existing hyphenated grammar wins. A lexical
refusal of a module that names a member in an opaque body could be added later
without reshaping anything here: it would be one more finding in
`extensions::drops` over the sealed manifest.

<a id="dec-2537-1"></a>

**DEC-2537.1. A derived domain's omitted DEFAULT is a creation-time copy, while its declaration remains omitted.**
Measured on PostgreSQL 16.15 and 18.6: `CREATE DOMAIN outer AS inner` copies
`inner`'s current DEFAULT into `outer`'s own catalog row. Changing or dropping
`inner`'s DEFAULT does not change the existing copy. A new outer copies the
value current when it is created. An explicit outer DEFAULT wins, including
one equal in value to the copy; an explicit outer DROP removes it without
copying again. An array base copies nothing. Copied constant trees retain the
inner CONST while explicit constants carry COERCETODOMAIN; this observation is
not a SQL-text equality rule or a new catalog-tree parser.

The existing DomainParts boundary (DEC-2469.5) replays physical DEFAULT evidence
from approved catalog before-definitions and the executed type statements.
Managed bases resolve through their uid at that position; unchanged external
bases use the existing guarded catalog read. CREATE alone copies a missing
scalar-domain DEFAULT. Later facets preserve it unless the authored change
sets or drops DEFAULT. Authored DomainDelta/DomainHalf still supplies SQL:
physical equality must not erase an explicit SET DEFAULT equal to a copy.
The same replay supplies immediate vetting, executed-prefix and closing
expectations, including ordinary/staged execution and bootstrap. Closing evidence
is captured from the full guarded type read: a scoped snapshot omits external
bases, and a resumed checkpoint already has later names. Managed before-pins and
the typed CREATE/facet replay reconstruct the expected incarnation without
borrowing a new type's observed DEFAULT. Structural
checks and the bound-code audit remain required; missing or unreadable required
evidence is never an absent DEFAULT.

Catalog reads and snapshots retain the actual copied DEFAULT, so raw drift
checks and approved before-pins remain catalog-to-catalog. Only the semantic
declaration overlay restores an already-recorded scalar-derived omission;
otherwise every unchanged plan would drop the engine's valid copy. Saved-step
admission uses the same projection when comparing an authored `from` with its
raw before-pin; all other anchor fields and the applying raw drift check remain
required. Explicit outer declarations remain explicit; a baseline with no declaration record
retains its raw evidence. The copy's historical value does not come from the
base's current desired DEFAULT. Existing Declared.types and before-pins carry
both facts, so no persisted field or version changes.

<a id="dec-2563-2"></a>

**DEC-2563.2. One admission predicate decides every routine at every site that runs user-written code (PostgreSQL).**

(#2563, slice 2a.) Before this, the sites disagreed. Domain code, referenced
types, `USING` conversions, row requirements and copy conversions were judged:
built-in only, or a trusted owner and `pin_type_routines` together. A created
domain was built-in only (DEC-1635.4). The reference-data trigger guard had an
owner rule of its own. One predicate now answers for all of them
(`crates/pbps-pg/src/admission.rs`), and no site keeps a private one. A routine
is admitted when it is:

1. built in, or provably built-in-only (tier 1, DEC-2563.1);
2. managed by the project: the deployer created it, so rule 3 holds of it;
3. owned by a trusted role: a superuser, the deployer, a role that can `SET
   ROLE` to one of them, or a `trusted_roles` member, by the existing walk
   (DEC-1663.1);
4. otherwise, accepted through `pin_type_routines`: the plan shows the complete
   source and pins it (DEC-2181.2), and approving the plan accepts that code.

**Routines admitted by 2 to 4 must also** set a fixed `search_path` (a
`search_path` entry in `proconfig`, which the pin covers) and must not be
`SECURITY DEFINER` with an untrusted owner. A role with CREATE on a schema
searched earlier replaced an unqualified call inside a trusted function on both
16 and 18, and a function-level `SET` was immune (the survey of #2563). The
refusal gives the exact line, `ALTER FUNCTION app.f(integer) SET search_path =
pg_catalog, pg_temp`, and says to name before `pg_temp` any other schema the
body needs. The value is not judged: a fixed path that includes a schema anyone
can write to is the author's choice, as it is for the owner of any function.

**Which routines need it** (maintainer decision of 2026-11-03, measured on
16.15 and 18.6). The requirement is for code that resolves names when it runs:
every language but `c` and `internal`, which only a superuser can create. Every
extension routine measured (`uuid_generate_v4`, `crypt`, `gen_salt`,
`citext_eq`, `citextin`) is owned by the bootstrap superuser, has no
`proconfig`, and is `c` or `internal`; the literal rule would have refused
`DEFAULT uuid_generate_v4()` and every citext column. Owner trust still applies
to them. A tier 1 function has no names to resolve (its body is a parsed tree of
OIDs) and so needs none either.

**Owner trust.** A refusal names the untrusted role that can act as the owner,
and the three remedies: bring the routine into the project, add its owner to
`trusted_roles`, or enable `pin_type_routines`. Review replaces owner trust for
a routine and never for a type: a type's owner can still add code to its input
path after it is read (DEC-2181.3 stands for types, and for operators and type
handlers, which a pin on `pg_proc` cannot cover). A missing `search_path` has
its own fix and no trust remedy. A site that cannot review omits the third
remedy.

**What changes.** Supersedes DEC-1635.4's built-in-only rule for a created
domain: its CHECK and DEFAULT are vetted in the creating transaction by this
predicate, at rules 2 to 4 minus the review (a routine the plan has not yet
created cannot be read at plan time, so there is nothing to show or pin; a
routine that exists and is untrusted waits for plan-time binding, the next slice
of #2563). Widens DEC-2181.2: `pin_type_routines` admits a routine at every
judged site, not only a referenced type's. The conversions, row requirements and
copy conversions the plan holds are vetted at plan time and their reviewed
routines join `type_routines`. Apply's admission holds that set, and a site
refuses a reviewed routine outside it where it vets the expression, before
anything evaluates it (a name that binds to a new overload after planning never
runs). Supersedes two sentences of DEC-2181.3 for routines: "pinning never
replaces owner trust" and "do not require a function-level `search_path`".
DEC-2563.1's sentence that a refused user function "keeps `Why::NotBuiltin`" no
longer applies: a function that is not tier 1 is judged by this predicate, and
the reason a function could not be proven stays in the refusal as the other way
to need no `search_path`.

**Compatibility.** Refused now, admitted before: a trusted owner's routine that
sets no `search_path` and was admitted only because `pin_type_routines` pinned it
(it needs the `SET` first), a `SECURITY DEFINER` function of an untrusted
owner whose owner the reviewer had declared, and a recorded trigger whose
function sets no path (DEC-2563.3). Admitted now, refused before: a trusted
owner's routine with a fixed `search_path`, with no `pin_type_routines` and no
source review, at every judged site; and an untrusted owner's routine under
`pin_type_routines`. With the setting on, a trusted owner's routine is no longer
shown or pinned by the plan (it is not a reviewed root); DEC-319.1 still detects
its replacement when a role short of a superuser can replace it. The refusal
text changes: "is not built into PostgreSQL" is now the missing `search_path`
with its exact fix, or the owner with the three remedies. No plan format
changes: `type_routines` still holds the reviewed routines, and only what it
holds widens (plan and state versions and the schema set are unchanged). A later slice
judges the expressions of tables, indexes, policies and partition keys the plan
introduces, and the compatibility change that comes with it (untrusted-owner
helpers there are refused); they stay change-detected by DEC-319.1 until then.

It also supersedes DEC-2309.1's plan-time refusal of managed domain code: a CHECK
or DEFAULT that calls a function the project declares is no longer refused by
the types-only scratch vet, which cannot hold that function. The plan carries
the advisory warning, and apply judges the routine by this predicate in the
creating transaction (a missing fixed `search_path` is refused there with the
exact `ALTER FUNCTION` line). The one-statement and missing-type refusals stay.

Plan time evaluates nothing the review alone admits. `plan --db` still vets every
conversion, requirement and copy conversion, so the plan can show and pin the
routines (rule 4), but a site whose vet relied on the review does not evaluate
its expression before the human has read the source: the rebuild's copy
projection (`rebuild::observe`) is reported unchecked, and the pre-flight probes
of `run_probes_observed` are skipped with the notice that apply checks them
(`Admission::deferring`, `relied_since`). Apply evaluates them after the
approval, through the approved set. Expressions admitted by owner trust or tier 1
are evaluated at plan time as before.

<a id="dec-2447-10"></a>

**DEC-2447.10. A package is updated by an `ALTER EXTENSION UPDATE TO` that is rehearsed from the version the target holds, sealed before and after, and proven to lose nothing.**

A declaration that holds an `e_` identity at another version than the target, in
the same schema, is `Change::UpdateExtension { uid, name, from, to, requires,
releases }`, emitted as `ALTER EXTENSION name UPDATE TO 'v'` and nothing else:
the version is always named, so no default is chosen, and a version with no path
is the engine's refusal, not a downgrade pbps guesses or a drop and recreate. The
update scripts are code pbps did not write, and no version path is a promise
about the data they touch, so it carries `extension-code` **and** `destructive`
(a trusted package is not made additive by its flag). Plan format is **63**
(62 belongs to another change); state and ids are unchanged, because the schema
and version were already in the state and the identity is kept.

Measured on PostgreSQL 16.15 and 18.6 (identical on both): a real update keeps
the extension and every member function's identity in place for citext and
pgcrypto, but can **retire and add members**: hstore 1.4 to 1.8 adds three and
removes two, and citext 1.4 to 1.6 adds twelve, with a user table, a GIN index
and a view over it still standing. A path can end at a version that has no install
script (hstore 1.1 to 1.3), which is why installability is read from
`pg_available_extension_versions` and the path from `pg_extension_update_paths`,
which raises 0A000 for a package the server does not list at all (read as no
path). `UPDATE TO` needs ownership of the package ("must be owner of extension"
for a stranger and a member that does not inherit), and, for a control file that
asks for a superuser, what an install needs: `CREATE` on the database for a
trusted one, a superuser for an untrusted one (42501 otherwise); one rule serves
both statements. An update script that drops a member without `CASCADE` while a
default uses it fails inside the statement (2BP01); with `CASCADE` it silently
deletes the dependent default, which the engine does not refuse. A version whose
control file requires a package that is not installed fails ("required extension
is not installed") and passes once that package is created earlier in the same
transaction. A member the script adds under a name an object holds fails
(42723) and rolls back.

The plan is **rehearsed**, always, as a create is and for the same reason: the
members an update adds or retires are known only from an engine that ran the
scripts. The scratch must hold the package at the version the **target** holds
now, because installing the final version would not rehearse the transition: the
externals file installs it (DEC-2447.2), the apply of the update is followed by
raising the file to the new version, and until then every plan fails the exact
scratch check by name and says to provision exactly that version. pbps never
installs a package on the scratch itself. The replay runs the real update and
reads the manifest afterwards; an update with no scratch, with the rehearsal off,
or offline is refused by package name, and the scratch must also list the target
version. A package that also changes schema is refused (`together with SET
SCHEMA`: update in one plan, move in the next), and a schema change alone keeps
its refusal.

The plan **seals** (`Plan::extension_changes`, one `ExtensionChangePin { uid,
name, from, to, path, before, after }` per update, in the checksum): the target's
manifest at plan time, the rehearsal's manifest after the update, and the versions
the engine reports. Admission demands one pin per update and the converse, that
`from`, `to`, both manifests, the identity and the path (starting at `from`,
ending at `to`) agree, and that a prerequisite is created by the same plan. A
member that the declarations also manage is refused after the rehearsal, before
the seal (the create's rule, DEC-2447.7); a retired member that a **managed**
module uses fails the rehearsal itself, where the scratch holds the managed
objects, and an unmanaged dependent is covered by the apply below. Planning and
the apply's opening ask the role and the path with one set of sentences. In the
statement's own transaction (staged runs too): **before** it the package stands
as `from`, the live manifest equals the sealed `before`, the engine still walks
the sealed path, and what depends on the package from outside it (normal
dependents of any member, and `DEPENDS ON EXTENSION` marks) is remembered in a
temporary table that ends with the transaction; **after** it the manifest equals
the sealed `after` and **every remembered object still exists**
(`pg_describe_object` is NULL for a vanished one, measured), otherwise the update
is rolled back and nothing is recorded. The closing guard allows the package
only at `from` or `to` while the plan runs and at `to` at the close.

Order is by facts. An update shares class 7 with the creates, waits for each
package of the plan that **any version on its path** requires (measured on 16.15
and 18.6: the engine reads each version's control file, so a middle version's
prerequisite is needed although the last one's is not; `path_requires` is the one
function that feeds both the check and the edge), ranked as a create's
prerequisite (`Is(Extension, Final)`), and for **every** module the plan drops that depends
on a member of the package (`Absent`, mapped with the members' module addresses of
DEC-2447.8): a superset of what the script retires, which is known only after the
rehearsal, and dropping a consumer first is never wrong. It claims no member
name (DEC-2447.7): a collision with an unmanaged object is the engine's refusal
inside the rolled-back transaction. **`moves_bindings` stays `false`** and a plan
that also needs the resolver is refused by name before it runs, as for a create
and a drop (`resolution::package_changed`): the scratch holds the version the
target holds, not the one the plan leaves.

All 41 `catalog_change!()` arms (40, and `resolver/scope.rs`, converted by B2
after the refactor) were read for an update, and all join, as for a drop, none
reads a table, column, row, constraint or existing binding, and SQL Server never
receives the change (the differ refuses packages there and the emitter names the
extension). Limits, stated: an update that retires a member that a **kept**
managed object uses is refused by the rehearsal's own statement error, not a
named finding; carrying a name collision through an edge needs a rehearsal before
the order is decided; version strings are never ordered; relocation (SET SCHEMA)
and the combined plan are the next slice.

Amended by DEC-3502.2 (#3502): ownership of the package and what an install needs are no longer asked before the statement; the engine refuses `ALTER EXTENSION UPDATE`.

<a id="dec-2447-11"></a>

**DEC-2447.11. A package is moved by an `ALTER EXTENSION SET SCHEMA` that is rehearsed where the target holds it, sealed before and after, and refused by name for everything the engine would refuse.**

A declaration that holds an `e_` identity in another schema than the target, is
`Change::SetExtensionSchema { uid, name, from, to, releases }`, emitted as
`ALTER EXTENSION name SET SCHEMA s` and nothing else. It carries `rename` and not
`extension-code`: no script runs, every member keeps its object number (measured
on PostgreSQL 16.15 and 18.6: a table default, a GIN index and the members' own
dependents stand afterwards, bound by number), and what changes is the schema a
member is spelled in. A declaration, view body or routine text that spells a
member with the old schema stops finding it, which pbps does not rewrite (the
design forbids rewriting declarations; amended by DEC-3325.1, which carries
structured names on a rename and still never SQL text), so the label is the honest one. Plan
format is **64** (62 belongs to another change); state and ids are unchanged.

Measured on both engines, identically. A package that is not relocatable
(`plpgsql`, control `relocatable = false`) is refused by the engine
("does not support SET SCHEMA"), the flag is read from the control file of the
version the move runs at, and an update rewrites `extrelocatable` from the
version it goes to. The engine renders a moved member with the new schema as a
name part and as the front of a rendered type (`"My B".citext`, quoted when the
schema needs it), which `ProviderMember::relocated` predicts exactly for every
member of citext and of the fixture packages (a live test compares the prediction
with the engine). `SET SCHEMA` needs `CREATE` on the destination (checked first,
"permission denied for schema"), ownership of the package and ownership of
**every member** ("must be owner of type a.hstore"): a trusted install leaves
its members to the bootstrap superuser, so owning the package is not enough, and
the rule `move_problems` states is what the engine does for a superuser, the
owner, an inheriting member, a member that does not inherit and a stranger. A
destination that holds an object of a member's name and signature is refused
(42710 for a function) and passes once the same transaction has dropped the
occupant, which is the handover.

The plan is **rehearsed**, always, as an update is, on a scratch that holds the
package where the target does (the externals file installs it; after the apply
the file is raised to the new schema and until then every plan fails the exact
scratch check by name). The rehearsal creates the destination schema on the
scratch, runs the real move and reads the manifest after. The plan **seals** it
in the update's pin, `ExtensionChangePin`, which now covers a package's whole
chain: `from` is where the first statement starts and `to` where the last ends,
the path is empty for a move alone, and admission demands that the chain agree
(an update keeps its schema, a move keeps its version, the move starts where the
update ends). A destination name that an object holds and that the plan does not
drop is refused after the rehearsal, before the seal, from a catalog read of the
destination (the scratch cannot see an unmanaged object): the members the
rehearsal read, intersected with what the destination holds.

Order. Beside a version change **the update runs first**, and the move starts
from the version it leaves: the two rewrite one package, which the order settles
by the plan's own sequence, and the differ's draft ranks the move one behind the
update. That is admitted only when the target version is relocatable; a plan that
would update to a version that is not is refused with the remedy "move the package
in one plan and update it in the next" (a move first and then an update is a plan
of its own, which the second plan states). A move waits for the managed modules
the plan drops that hold a name a member takes in the destination (`releases`,
`Absent(Module)`, by the members' relocated names and `ProviderMember::module`;
measured live, a project with objects the resolver must answer for refuses that
plan by name, as it does any plan that moves a package, so the drop is planned
first and the move after it). It
claims no name slot: the package's own name does not change, the members have no
slot kind the order could use for operators, classes and casts, and an occupant
the plan does not manage is a refusal above. A managed module the plan *creates* at
a name the package vacates is the rehearsal's to catch, in order or not.

Apply. Each statement is its own vet: **before** it the package stands as `from`
(for a move after an update, the version the update leaves), the live manifest
equals the sealed `before` while it is the package's first statement, and an
update walks the sealed path; what depends on the package from outside is
remembered; **after** it the definition is the one the statement leaves, and after
the last statement the manifest equals the sealed `after` and every remembered
object still stands. The step between an update and a move is held to its
definition only, because the pin does not carry an intermediate manifest: a
member added there is caught by the end's manifest, in the same transaction for a
transactional run and after a committed update for a staged one, which the staged
checkpoint then refuses to continue from. The opening asks the planner's sentences
again. The closing guard allows the package at any definition its chain passes
through while the plan runs and at the last at the close. `moves_bindings` stays
`false` and a plan that also needs the resolver is refused by name before it runs
(`resolution::package_changed`: "this plan also moves extension"), for the update's
reason.

All 41 `catalog_change!()` arms were read for a move and all join, as for an
update: none reads a table, column, row or binding, and SQL Server never receives
the change. Limits, stated: a retired member that a kept managed object uses is
the rehearsal's statement error; a name an unmanaged object holds in the
destination is a refusal, and a collision of a member class the destination query
does not list (a text search object, a statistics object) is the engine's rollback;
declarations that spell a member with the old schema are the next plan's drift,
not rewritten.

Amended by DEC-3502.2 (#3502): ownership of the package and of its members and `CREATE` on the destination are no longer asked before the statement; `move_problems` asks only what is not a right.

<a id="dec-2563-4"></a>

**DEC-2563.4. The CHECK, DEFAULT and generated expressions a plan gives a table are judged by the one predicate (PostgreSQL).**

(#2563, slice 2b-1.) DEC-2563.2 judged every site that already had a vet; the
expressions of a table were still only change-detected (DEC-319.1), so a function
any role owned ran as the deployer at apply (measured, #2563 survey finding 2).
Each change that introduces one now binds it, in a transaction that is rolled
back, in a temporary table built from the table's own columns plus the one
expression (`CREATE TEMPORARY TABLE ... (LIKE t EXCLUDING ALL, ...)` for a table
that exists, the declared columns for one the plan creates), and reads the stored
trees from `pg_constraint.conbin` and `pg_attrdef.adbin`. The routines they call
are judged by `judge_trees`, the function `vet_in_transaction` now shares, so the
predicate, its causes, its remedies and the review are DEC-2563.2's. Two
differences from a conversion: a table expression is not held to built-in types
(the types of a column have their own input path, DEC-2181.1), and the extended
protocol refuses a text that closes its clause and adds a command, so nothing is
run before it is judged. The changes are `CreateTable` (checks, defaults and
generated columns; a partition is left to the next slice), `AddColumn`,
`AddCheck`, `AlterColumnDefault` and `AlterColumnExpression`. Indexes, policies
and partition keys are the next slice; `Change::AddComputedColumn` is SQL Server's.

When it is judged. (1) `plan` binds each change against the target to learn which
routines the review admits, so the plan shows and pins them (rule 4 roots join
`type_routines`; no plan format changes); a refusal there is not raised, because a
plan that replaces the routine it uses would be refused for the routine it is
about to fix, and the same predicate decides at apply. (2) Apply binds them again
before the pre-flight probes, which evaluate these expressions over the stored
rows; if any is not admitted or cannot be bound yet, every probe of the plan is
skipped with the notice, not run, and none is run later.
(3) Apply binds each change's expressions just before the statement that
introduces them (`Statement::introduces`, set on the change's first statement),
in the apply's own transaction, when everything the plan created earlier exists.
That last binding is the authority: an expression that does not bind there is
refused, never run unjudged.

The limitation accepted with Q3. An expression that uses a type, a routine or a
column the same plan creates cannot be bound at plan time or before the probes.
`plan` says so as a warning (`plan.table-expression-unbound`: the expression, and
that it is judged at apply only) and (3) judges it by rules 2 and 3, never by a
pin, since a routine that does not exist cannot be shown. Plan time evaluates
nothing the review alone admits (DEC-2563.2).

Compatibility change (a behaviour change). A routine called from one of these
expressions that was admitted at any owner is now refused unless it is built in or
tier 1, or its owner is trusted and it sets a fixed `search_path`, or
`pin_type_routines` admits it after review. An untrusted owner's helper, a trusted
owner's helper without a `search_path`, and an expression with a node the proof
has not audited (`bound_objects` refuses it) are refused at apply, before the
statement, with the exact `ALTER FUNCTION` line or the three remedies. Existing
expressions on tables the plan only writes rows to are the next slice.
<a id="dec-2447-12"></a>

**DEC-2447.12. A column of a type a package provides is pinned against its managed provider.**
A base type is admitted as a column type, an array of one, or the base of a managed
domain exactly when a package owns **the type row itself** (its own `pg_depend`
`e` edge to `pg_extension`), and never by schema, name or the support functions
alone: measured on 16.15 and 18.6, a superuser's base type built out of ordinary
support functions has no such edge. Every support function that is neither built
in nor a member of the same package refuses the type by name. The array type of a
member needs no case (it is the column's `[]`; it is an `i` dependency of the base
type on 16 and also a package member on 18, and both are projected out the same
way), and a composite attribute, a partition key, a range subtype and a `data:`
cell of a provided type keep their existing refusals.

The read is the pin of every other type (`Kind::Provided`): the package, its
installed version, the type's input and output functions and everything `ALTER
TYPE ... SET` can change. It **leaves the schema out**: the schema is the package's,
and a move changes it with the type's OID unchanged (measured: column, default,
CHECK, view and function trees follow, a text-bodied function's text does not).
The pin holds the support functions' OIDs, so an update that changes what the type
can do (`hstore` 1.4 to 1.8 adds its subscript handler) moves it; a plan therefore
does not update a package beside a use of its type, and says so.

**The provider must be managed** (DEC-2447.3): a column of a type whose package
the project does not declare is refused at plan by name, with `pbps pull
--extension NAME` and `pbps baseline`; the pull leaves such a table out with the
same command, and never adopts. A version that differs from the declared one is
refused.

**A package the plan itself brings.** Members are known only after the rehearsal
(DEC-2447.7), so the order cannot use them: a type the target lacks, in the schema
of exactly one declared package, is a placeholder pin (`kind: planned`, nothing to
read or digest), the package's create, update and move go first in their class,
and after the rehearsal the sealed manifest (the create's, or the change's
`after`) must list that exact type as a member, else the plan is refused. A type
of the same spelling from anywhere else does not stand in. Apply reads nothing for
a placeholder.

**A move carries its columns.** The differ forwards a recorded column of a moved
member (the connected read's members, spelled as the destination names them, read
back through `relocated`) to the new schema before comparing, so the column is
not retyped. Only a typed column reference is forwarded: a default, CHECK, index
key or module body that spells the old schema is a declared text change and is
planned as one, and the declarations are not rewritten (DEC-2447.11). A pin of
such a type names the schema it will have (`moved_to`), so the checks that read it
again, before each statement and at the end, find the type under either name; the
apply's read-back comparison carries a table the plan does not touch through the
plan's moves only where the read-back shows the type moved.

**Refused by name, each tested:** a retype to or from a provided type (`citext`
to `text` is binary-coercible and runs no package code, `boolean` to `citext`
calls a package function; which is safe is a separate decision); an update of a
package beside a use of its type; two declared packages in the schema of a type
the target lacks; a type of a package the plan neither creates nor changes after
the rehearsal. Calls to a package's functions in a default or CHECK are admitted
by the one admission predicate (DEC-2563.2): a member is owned by the installing
superuser and is a `c` or `internal` routine, so no new root category was needed;
a function a role wrote keeps its own rules. **Resolver limit, stated, not
chased:** with a resolver selected, a stored constant of a provided type (a
default `'Ab'::ext.citext`) is not coverable by the resolver capture ("unqualified
datum output"), so such a default is the resolver's named refusal; a column
without one is unaffected. A move of a `trusted` package needs the role that owns
its members, which a confined scratch role is not, so it is refused by the
rehearsal by name there and rehearsed on a superuser scratch.

Formats: saved plan **67** (`TypePin.provider`, with `moved_to`, skip-empty; an
older build would reject the field as malformed rather than as a newer plan; 65
and 66 belong to other changes). State, ids and the published schema set do not
move: a column of a provided type is an ordinary type reference (state 29), a
provided type has no uid, and no published schema carries a type pin (checked by
regenerating the set).

*Partly replaced by [DEC-2447.15](#dec-2447-15): an update beside a use that already stands is planned.*

<a id="dec-2563-5"></a>

**DEC-2563.5. Index expressions, policies and created domains are judged by the same predicate at the same three moments (PostgreSQL).**

(#2563, slice 2b-2.) DEC-2563.4 bound the expressions of a table in a temporary
table; this adds three placements on that one binder and reads their stored
trees. `AddIndex` whose keys or filter hold an expression (`CREATE INDEX` on the
binding table, read from `pg_index.indexprs` and `indpred`); `CreatePolicy`
(`CREATE POLICY` on it, `pg_policy.polqual` and `polwithcheck`); and the CHECK
and DEFAULT code of a domain the plan creates (`CreateType`), rebuilds
(`EnumRebuild` `Create`) or alters (the half of `AlterDomain` that adds it),
bound as a domain of the session's own `pg_temp` and read from
`pg_constraint.conbin` and `pg_type.typdefaultbin`. An index that is only
columns calls nothing, and is also the one built `CONCURRENTLY`, outside any
transaction; it is not bound. Every outcome is a `Vetted`, so a pre-flight or a
statement can no more read "could not bind" as "admitted" than for a table.

What changes. A created domain's code was vetted after its statement with no
review (DEC-2563.2, DEC-1635.4): a routine that only `pin_type_routines` admits
could not be shown, so it was refused. `plan` now binds the domain, so the
routine joins `type_routines` like any rule 4 root, and apply's admission, which
holds that set, is the one `declared::vet` and `declared::check` use; they take
an `Admission` where they took the trusted roles. The limitation DEC-2563.2
recorded for created domains is closed, except for a routine the same plan
creates: a domain is created before the plan's routines (ORDERING.md, class 7),
so it cannot call one, and `plan` notes it as judged at apply only, where the
statement stops at it. A policy or an index over a routine the same plan creates
is noted the same way and judged at its statement, by rules 2 and 3, never by a
pin. The refusal for an untrusted owner now offers `pin_type_routines` at a
domain, as it does at a table.

Not a site. A partition key is only columns (`PartitionBy.columns`), so a
declaration cannot hold an expression there, and no change carries one. A
partition key expression a live table has is read, not written (2c). Existing
indexes, policies and domains the plan only leaves alone, and the expressions a
type change re-evaluates, stay change-detected (DEC-319.1) and are the next
slice.

Compatibility. The same as DEC-2563.4, now also for an index key or filter, a
policy and a domain: a routine of an untrusted owner, or a trusted owner's
without a fixed `search_path`, is refused at the statement with the exact
`ALTER FUNCTION` line or the three remedies. A plan that creates a table and
gives it a policy or an expression index now says so as a plan note, since the
table does not exist to bind against; it is judged at apply. No plan format
changes.

<a id="dec-2563-6"></a>

**DEC-2563.6. Binding an expression never runs it, and the binding table is named for the table (PostgreSQL).** *The naming now holds only for a table the plan creates; see [DEC-2563.8](#dec-2563-8). The rule that binding never runs an expression stands.*

(#2563, review of #2705, round 1.) Two defects of the binder DEC-2563.4 and
DEC-2563.5 share, measured on 16.15 and 18.6.

Running. The engine folds a call of an IMMUTABLE function whose arguments are
constants while it prepares an index (`CREATE INDEX`, key and filter) and a
generated column (`CREATE TABLE` and `ADD COLUMN ... GENERATED`), even on an
empty table, so the routine ran before `judge_trees` read the tree; a CHECK, a
DEFAULT, a policy and a domain's CHECK and DEFAULT are stored as written and
ran nothing. An index key, an index filter and a generated expression are now
bound as CHECKs of the binding table: a key as `(key) IS NOT NULL`, a filter
as itself, and a generated expression cast to its column's type
(`(e)::type IS NOT NULL`), which puts any cast routine where the assignment
coercion would. The trees judged are the expressions' own; `IS NOT NULL` adds a
node and no routine. The shape check counts the constraints, so a text that
closes its clause and adds one is refused as more than declared, as before; a
key that adds a second key no longer parses as a check and is refused as
unbindable.

Names. A column an expression qualifies with its table (`CHECK (t.a > 0)`,
`USING (t.id > 0)`) did not resolve on a binding table with a name of its own,
so a valid expression was noted at plan time and refused at its statement. The
binding table is now `pg_temp."<the table's name>"`. A table of that name
already in the session's `pg_temp` makes the binding fail to build, which is an
unbindable expression, not a dropped table (the cleanup runs only after a
binding that stood). A reference qualified with the schema as well
(`app.t.a`) cannot resolve against a table of `pg_temp` (measured: "invalid
reference to FROM-clause entry"), so such an expression is noted at plan time
and refused at its statement; the fix is to drop the schema from the reference.

No plan format changes.

<a id="dec-2563-7"></a>

**DEC-2563.7. A bare table name in an expression binds as a column of the table's row type (PostgreSQL).** *Superseded by [DEC-2563.8](#dec-2563-8).*

(#2563, review of #2705, ready round 1.) `t` alone in an expression is the row
of the table, and PostgreSQL accepts it as the argument of a function that takes
the table's row type: a policy `USING (app.visible(t))`, a CHECK, an index key
and an index filter, on 16.15 and 18.6. A generated expression refuses a
whole-row reference itself ("cannot use whole-row variable in column generation
expression"), and a DEFAULT refuses any column reference, so those two stay as
the engine has them. On the binding table (DEC-2563.6) the same `t` was the row
of the binding table, a type no function takes, so a valid plan was noted at
plan time and refused at its statement.

The binding table now has one more column, named like the table, whose type is
the real table's row type. A column of that name is found before the row, so
`t` resolves to a value of the type the function takes, and `t.a` still resolves
on the binding table's own columns. The stored tree has a `VAR` of that column
where the real table has the whole-row `VAR`; the routines in it, which are what
is judged, are the same, and the column adds none. It is added only when some
function or operator takes the table's row type (`takes_row_type`), so a binding
that no such routine can reach is built exactly as before, and a table whose
owner has revoked USAGE on the row type from PUBLIC is not newly refused. It is
not added when the table, or the change, already has a column of that name: that
is what the name means on the real table too.

Measured and refused as designs, each on 16 and 18: a cast from the binding
table's type to the real one (`CREATE CAST ... WITHOUT FUNCTION` needs a
superuser, and `WITH FUNCTION` puts that function in the judged tree); a typed
table (`CREATE TABLE ... OF app.t` is refused, since `app.t` is the row type of
another table); a table that inherits from the real one (the deployer must own
it, and it sets `relhassubclass` on the real table).

Not covered: `t.*`. PostgreSQL accepts it where `t` is accepted, as the same
whole-row value, but it names the relation, which is found before any column, and
a relation's row type is always its own (measured: with the column present,
`app.visible(t.*)` still fails to resolve). Making it resolve needs a rewrite of
the expression text that finds the reference, which needs a parser, so it stays
noted at plan time and refused at its statement, with `t` as the equivalent
spelling in a function argument. A generated expression that spells the row as
`t` is now bound and then refused by the engine at its statement, where it was
refused as unbindable before.

No plan format changes.

<a id="dec-2563-8"></a>

**DEC-2563.8. The expressions of a table that stands are bound as a view over the real table (PostgreSQL).**

(#2563, #2705, after ready round 1 and its design question.) Supersedes the
column design of DEC-2563.7, and the table-name trick of DEC-2563.6 for every
table that exists. The two earlier rounds each fixed one spelling of the
table's own name inside an expression (`t.id`, then bare `t`) and left others
(`t.*`, `app.t.id`) refused at their statements, because a copy of the table is
a different relation, with a different name and a different row type. The
general fix is to bind on the relation itself.

Binding. The expressions of an `ADD CHECK`, an `ADD INDEX` (keys and filter), a
`CREATE POLICY` (USING and WITH CHECK) and a generated expression (`ADD COLUMN`
or `ALTER COLUMN`) are bound as one temporary view in the session's `pg_temp`:
`CREATE TEMPORARY VIEW ... AS SELECT e0 AS c0, e1 AS c1, ... FROM app.t`, with
no alias, one target entry per expression. A clause (a CHECK, a filter, a
policy's USING or WITH CHECK) is selected `(e) IS TRUE`, a key and a generated
expression keep the `IS NOT NULL` wrapper of DEC-2563.6. The engine resolves the
table's own name in them exactly as it does on the table, because it is the
table: `t`, `t.*`, `t.col`, `(t).col` and `app.t.col` all resolve, a whole row
has the table's own row type, and a column named like the table wins over the
row as on the real table. Measured on 16.15 and 18.6, spelling by spelling,
against a real policy, CHECK, index key, index filter and generated column: the
view accepts and refuses the same ones (a generated expression, and the schema-
qualified bare `app.t` argument, are refused by the engine everywhere).

What it costs. Creating a view analyses its query and plans nothing: a call of
an IMMUTABLE function with constant arguments, in a select list, a clause, a
cast or nested, runs nothing (a sequence its routine advances stays put), where
the same call in a `CREATE INDEX` does. It holds `ACCESS SHARE` on the table to
the end of the transaction, as `CREATE TABLE (LIKE ...)` did, and writes no row
of the real table's catalog entries (its `pg_class` row is unchanged); one
`pg_depend` row from the view to the table lasts until the view is dropped,
which the binder does before the statement runs. It asks for `USAGE` on the
schema and nothing more: no `SELECT` on the table (the copy needed it), no
`EXECUTE` on a routine, no ownership. An event trigger sees `CREATE VIEW`
and `DROP VIEW` in `pg_temp` where it saw `CREATE TABLE`.

Judging. The stored rule (`pg_rewrite.ev_action`) is a `Query` list whose target
entries hold the expressions, the same nodes `conbin` and `polqual` hold. It is
read only as one plain `SELECT` of expressions over one relation: a range table
of exactly one plain relation with no row-security quals, a FROM clause of that
relation only, no WHERE, and every other field of the `Query` empty, so a CTE, a
subquery, a sublink, a join, an aggregate, a window or a set-returning function
is refused ("empty unless listed", as for a function body, DEC-2563.4). A rule
with more or fewer entries than declared is refused as "more than the
expressions declared", which is what a text that closes its item and adds
another target entry becomes; one that adds a command or does not parse is "could
not be bound". The entries are then judged by the one predicate, with the same
verdicts and the same reasons as the CHECK of the same expression on the real
table (pinned on 16 and 18 for a built-in, a trusted routine, an untrusted one
and a constant call, each spelled as `t` and as `t.*`).

Which path. By the kind of change, never by trying: the view for a table that
stands, the temporary copy of DEC-2563.6 for `CREATE TABLE`, whose table does not
exist yet, and for a DEFAULT, which cannot name a column or the row at all.
At plan time a table that does not exist yet, or a column an earlier step of the
plan adds, is still noted and judged at the statement; at the statement the view
sees everything the plan did before it, in the caller's transaction.

Strictness. A view's select list is as permissive as a policy and more than a
CHECK: a subquery or `ctid` is accepted by a policy and a view and refused by the
engine for a CHECK. So a CHECK the engine will refuse can now bind; the reader
refuses a sublink, and the statement refuses `ctid`, so nothing the engine
refuses is admitted to run. A policy with a subquery is refused as before, by the
same reading.

Removed. The extra column of DEC-2563.7 and `takes_row_type`; the shape count
for a policy; the temporary policy on the binding table. `t.*` and `app.t.col`
now resolve; the schema-qualified residual of DEC-2563.6 holds only for
`CREATE TABLE`.

No plan format changes.

<a id="dec-2447-13"></a>

**DEC-2447.13. The rules every provider-owned object shares live in one kernel; a type keeps its own pin.**
E's type route (DEC-2447.12) is two things: how a type is read and digested
(`user_types`), and rules about an object a package owns that do not depend on
what the object is. The second set is in `pbps-pg/src/provider.rs`:

- which package a missing object belongs to (the project declares exactly one
  package in the schema it names; several are refused by name, none leaves the
  object absent);
- that the project manages the package at the installed version;
- that a plan does not update a package beside a use of its object;
- where a moved package's object is once the plan's move has run, and that a pin
  read again may differ from the sealed one only by that schema;
- the proof after the rehearsal that the sealed manifest lists the exact member
  of the package the placeholder names.

Beside it, `Cx::package_input` (the edge from a name to the package standing in
its schema, one place for every kind) and `forward_moved` (the loop that carries
a kind's references through a package move, with the kind's member class, parser
and write-back as arguments), and in the cli a `Prerequisites { types, providers }`
bundle that the seal and recheck calls carry.

**Functions over a view, not a trait.** The rules read five facts about an
object (schema, name, placeholder, package, moved-to), so they take a
`Standing` and a `Noun` that words the refusal. A trait with associated types
over `UserType` and a class read would be larger than the duplication it
removes and would tie the kernel to the reader of each kind. What differs per
kind (how one object is read and digested, which member class names it, what
carries its references) stays with the kind and enters as an argument.

**Shape A, not B.** A later kind gets its own pin beside `TypePin`
(`ProviderPin`), not a merge of all pins into one `Vec`. B would change the
serialised shape of every type pin: the plan number would move in the refactor,
the saved-plan golden and every plan with a type pin would change, and an older
executor would lose type plans as well, in exchange for one field instead of
two. A leaves `TypePin` and `Plan.type_pins` byte for byte as they are.

This entry is a refactor: no behaviour changes, and the words of every refusal
are unchanged (the `Noun` of a type is `type` and `a column`). `ProviderPin` and
`ProviderKind` exist in the model but are not part of the saved plan; the plan
carries them in the PR that adds the first kind that uses them, and that PR moves
the plan format.

No plan format changes.

<a id="dec-2447-14"></a>

**DEC-2447.14. An operator class a package provides is held, pinned and carried through a move by the kernel of DEC-2447.13; an operator is read and carried, and its pin waits for the plan to be able to create an exclusion.**
A key naming a class of a managed package (`ext.gin_trgm_ops`) was refused as
"a class a schema owns" until a provider could vouch for it. The route is E's
(DEC-2447.12) over the kernel, with what only a class has:

- **Identity.** A class is `(method, schema, name)` to the engine, and whether it
  is a package's is the class row's own `e` dependency on an extension, and its
  family's, never its schema or name (measured on 16.15 and 18.6: a lookalike in
  the package's schema has none). A class whose family another package owns is
  refused.
- **The pin** (`ProviderPin`, kind `class`, in `Plan.provider_pins`) holds the
  method, the OID, the package and a digest over the family's `amop` and `amproc`
  rows with each support function's owner, source and library: those rows carry no
  dependency on the package, and an update that adds one moves the class under the
  plan that approved it (`pg_trgm` 1.3 to 1.6). The digest is by OID, so a move,
  which renames the schema and replaces nothing, keeps it.
- **Refused at plan, by name:** a lookalike; a class of a package the project does
  not manage (offline: no declared package in its schema); a class for another
  type; the method's default class spelled out (the catalog prints a default and
  its omission alike, so an accepted spelling would re-plan forever); an update of
  the package in the plan that uses its class; and under a method that holds none
  a package provides (BRIN).
- **The gates.** The method's key-type gate (GIN holds `jsonb`, GiST its
  `typed_columns`) is for the engine's own classes. A key naming a provider's class
  is held over what the class is for, which the pin proves; every other key keeps
  its gate. A provided type under its default class is not here: it needs the
  package's default classes for the gate, which is #2448 PR F's seam.
- **The pull** holds a class when a package the project manages owns it and it
  stands in that package's schema, and otherwise leaves the index out naming the
  package and `pbps pull --extension`. It never adopts a package.
- **A move forwards without a rebuild.** The class keeps its OID and its family and
  every index keeps its `indclass` (measured), so the recorded key is spelled in the
  destination before the keys are compared (`forward_moved_classes`), and the
  apply's read-back carries it the same way as a column's type.
- **Operators.** `OperatorRef` carries an optional schema (`ext.%`; `pg_catalog.&&`
  and `&&` stay one operator). An exclusion's operator is held when a managed
  package owns it and it stands in that package's schema, and is carried through a
  move. **The pin of an operator is #2448 PR C1b's** (`operator_read`,
  `operator_pins`, DEC-2448.3): the plan can now create an exclusion, so a plan
  names an operator for the pin to guard, and the emit writes
  `OPERATOR(schema.symbol)` with the operator's own schema.

Formats. The saved plan moves (a new skip-empty field an older build rejects as
malformed rather than as a newer plan), and the state moves (a snapshot may hold a
qualified operator an older build cannot parse). A plan with no provider class
serialises as before.

*Partly replaced by [DEC-2448.10](diff.md#dec-2448-10): under GiST and GIN a package's default class is written by name.*

*Partly replaced by [DEC-2447.15](#dec-2447-15): an update beside a use that already stands is planned.*

<a id="dec-2563-9"></a>

**DEC-2563.9. The expressions already on a table the plan writes rows to or rewrites are judged by the one predicate, per statement (PostgreSQL).**

(#2563, slice 2c; the maintainer decisions of 2026-11-03 and 2026-11-07.) A
row the plan writes runs what the table already carries, as the deploying role:
its CHECKs, defaults, generated columns, index keys and filters, the CHECKs and
DEFAULT of its columns' domains, and the policies that apply to that role. Slices
2a and 2b judged only what a plan introduces; a routine in a CHECK nobody in this
plan touched ran unjudged on the plan's own `INSERT`. It is now judged by the
same predicate (DEC-2563.2), from the trees as stored.

Which tables. The tables the reference-data guard's closure reaches, unchanged
(DECISIONS 445, 451): the table a row change names, the referencing tables a
cascade, `SET NULL` or `SET DEFAULT` reaches, partitions and inheritance
descendants, and the two halves of a cross-partition row movement. Beyond row
changes, a column retype that rewrites the table (`estimate`: `Yes` or
`Unknown`), an added column that fills every row, a change of persistence,
`ANALYZE`, and the copy of a rebuild are writes of the same kind
(`RowOperation::Rewrite` and `RowOperation::Copy`); they fire no trigger the guard
answers for, and the walk reads their expressions only.

Which expressions, per statement. Measured on 16.15 and 18.6, identically, by
advancing a sequence from an IMMUTABLE routine at each site:

| statement | runs |
|---|---|
| `INSERT` | CHECK, generated, every index key and filter, domain CHECKs, and the DEFAULT (column and domain) of a column the statement leaves out |
| `UPDATE` | CHECK, every index key and filter, the generated expressions and domain CHECKs of the columns it sets |
| `DELETE`, `TRUNCATE`, a cascaded `DELETE` | none |
| a referential action's `UPDATE` | as an `UPDATE` of the columns it sets, and only for `SET DEFAULT` the DEFAULT of those columns (see below) |
| a rewrite, `REINDEX`, `ANALYZE` | every index key and filter, and for a retype or `SET EXPRESSION` the CHECKs that mention the column and its domain's CHECKs (see below) |

So a plan that only deletes is never refused for a CHECK, default, generated
expression or index; the one thing a `DELETE` can run is a policy that applies to
the deploying role (DEC-2563.10). An `UPDATE` judges
every index, not those reading the columns it sets: PostgreSQL may skip an
index's expression on a heap-only update, but whether it does depends on the
data, a false refusal has a one-line remedy, and a false admission is a hole.
The INSERT half of a row movement evaluates no default.

An `INSERT` runs the DEFAULT of the columns its column list leaves out and of no
column it supplies. Measured on 16.15 and 18.6, identically (2026-11-08), by
advancing a sequence from each default: a column the statement names runs
neither its own DEFAULT nor its domain's; a column left out with a DEFAULT of its
own runs that and not the domain's; a column left out with none runs the domain's;
a generated column left out runs no domain DEFAULT. So the write carries the
columns its statement names (`RowOperation::Insert` holds them, derived from the
statement the plan emits, the key and each cell the row sets), and only a
default of a column left out is judged, a domain's only when the column has no
default or generated expression of its own. Where the list is not known
(empty), every default is judged: the conservative answer.

How. The trees are read from `conbin`, `adbin`, `indexprs`, `indpred`, `polqual`,
`polwithcheck` and a domain's `conbin` and `typdefaultbin`, and judged without
binding by `judge_trees`, in one call for everything a plan reaches, so a refusal
names every routine that is not admitted, each with its fix. The decoder's
"empty unless listed" rule applies: a node it does not know is a refusal, never
an admission.

When. At plan time and at the start of apply (`prepare`), skipping what the
plan itself removes before the row statement runs (a dropped check, index,
policy or domain check, and a default or generated expression it drops or
replaces; all are `order_key` classes before the rows and the rewrites), so a
plan that drops the unfit expression and writes the rows is not refused; and
again just before each row statement and each rewriting statement (`check`),
under the lock the guard holds, with no allowance: whatever is still standing is
judged. That is the same statement-moment parity DEC-2563.4 has. A table the plan
creates has no stored name, so `prepare` finds nothing to judge and `check`
judges what stands when its first row is written. The routines the review
admits are recorded in `type_routines` and pinned like every other site's; there
is no new field in the plan, and so no format number.

What a removal excuses is matched on the relation that owns the expression, not
on the table the statement names (#2748): a statement on a parent reaches its
inheritance children and partitions, and a plan that drops an unfit CHECK, index
or policy on a child has dropped exactly the expression that child's site reads.
What goes with an object the plan drops is excused with it: a CHECK or a column
a descendant inherits (not one it also declares itself, which stays), the
clones of a partitioned parent's index, and every expression of a table the plan
drops and of the partitions that go with it. A name alone excuses nothing: it
must be the owner's.

What a rewrite runs, and who says it is one (#2775). Which changes rewrite is
`estimate`'s answer for every change, not a list kept here: a `Yes` or an
`Unknown` is judged and only a `No` is free. A list of kinds is what let
`SET EXPRESSION` rebuild a table's indexes unjudged (PostgreSQL 17 and later);
`estimate` matches every change without a wildcard, so a kind added later is
classified there. Named besides: the rebuild's copy and `ANALYZE`, which `estimate`
leaves out because they are the statements and not estimates, and the retype step of
an enum or domain rebuild, which it leaves out in error (it is the table rewrite
above, and the rebuild's tmp type is the one the column becomes).

Measured on 16.15 and 18.6 (2026-11-09), three rows, a CHECK on each column and
on both, an index key and a filter over each, an expression index over a
generated column, and a CHECK on it:

| statement | index keys and filters | CHECKs | domain CHECK |
|---|---|---|---|
| `SET UNLOGGED` | all | none | none |
| `ADD COLUMN` with a volatile default | all | none (the new column's default runs, which the plan introduced) | none |
| `ALTER COLUMN b TYPE bigint` | all | those that mention `b` (`ck_b`, `ck_ab`), not `ck_a` or `ck_g` | none |
| `ALTER COLUMN b TYPE` a domain | all | those that mention `b` | the domain's, once per row |
| `ALTER COLUMN g SET EXPRESSION` (18 only) | all | those that mention `g`, not `ck_a`, `ck_b`, `ck_ab` | `g`'s domain's |
| `ALTER COLUMN a TYPE` for a column a generated column reads | refused by the engine | | |
| the retype of an enum or domain rebuild (`ALTER COLUMN c TYPE <tmp> USING c::text::<tmp>`) | all | those that mention `c` (`eck`, three rows, on both) | the rebuilt type's |

On 16 `SET EXPRESSION` is a syntax error, so the plan that needs it is refused
before it runs; on 18 it rewrites and revalidates. So a rewrite carries a scope
(`RowOperation::Rewrite`): the indexes alone for a persistence switch and
`ADD COLUMN`; for a retype or `SET EXPRESSION` the column and the domain it has
afterwards (the one it is changed to, read by name, since the column does not
have it yet; none when it leaves a domain for another type); and for a kind
nobody measured, judged in full as an insert is, defaults and policies aside,
because an unmeasured rewrite is not a free one. The CHECKs are those whose
`conkey` holds the column.

Referential actions, measured on 16.15 and 18.6, identically (2026-11-08), with
a referencing table carrying a column DEFAULT, a CHECK, a generated column over
the key, an index expression, a second column's DEFAULT, and a second
referencing table whose key column is a domain with a CHECK and a DEFAULT:

| action (ON UPDATE or ON DELETE) | writes | DEFAULT of the set columns | CHECK, generated, index, domain CHECK | domain DEFAULT |
|---|---|---|---|---|
| `CASCADE` | UPDATE (ON UPDATE); DELETE (ON DELETE) | no | yes (ON UPDATE); none (ON DELETE) | no |
| `SET NULL` | UPDATE | no | yes | no |
| `SET NULL (cols)`, `SET DEFAULT (cols)` | UPDATE of `cols` only | `SET DEFAULT` only, `cols` only | yes | `SET DEFAULT` only |
| `SET DEFAULT` | UPDATE | yes | yes | yes |
| `RESTRICT`, `NO ACTION` | nothing | no | none | no |

The DEFAULT of a column the action does not set never runs. So the action kind
is kept from the catalog (`confupdtype`, `confdeltype`) onto the statement, and
the DEFAULT and the domain DEFAULT are judged only for `SET DEFAULT`, for the
columns it sets (#2748). The same measurement of a partitioned table: an
`INSERT`, and an `UPDATE` that moves no row, run the CHECKs and indexes of the
one partition the row is in; a row that moves runs the destination's and
nothing of the source's. Which partition is a fact of the row's values, which
the plan's write does not carry, so every partition is judged: the one place
a statement is judged for more than it runs, kept because the alternative is
to admit what a different row would run.

The arms of the site queries, against what each statement runs (#2748; every
cell judged is a cell measured to run, except where a note says why not):

| arm | `INSERT` | `UPDATE` | referential `UPDATE` | `DELETE` | rewrite |
|---|---|---|---|---|---|
| CHECK | all | all | all | none | none |
| column DEFAULT | the columns left out | none | `SET DEFAULT`'s set columns | none | none |
| generated | all | those of the set columns | those of the set columns | none | none |
| index key, filter | all | all (see above) | all | none | all |
| policy | `WITH CHECK` of the named table | `USING` and `WITH CHECK` of the named table | none | `USING` of the named table | none |
| domain CHECK | all columns | the set columns | the set columns | none | none |
| domain DEFAULT | left out, no DEFAULT of its own | none | `SET DEFAULT`'s set columns | none | none |

The same holds for the copy of a rebuild, which lists its columns as an
`INSERT` does. Partitions are judged whole (above), and the indexes of an
`UPDATE` are all judged because a heap-only update may skip them depending on
the data: both are conservative by design and say so.

A referential action is the engine's own write wherever it lands, including on
the table the plan writes (#2748). Measured on 16.15 and 18.6, identically, on a
table that references itself (a CHECK, a generated column, an index, a domain
column with a CHECK and a DEFAULT, and a policy on the table, run as a role it
applies to), with the same statement on a row nothing references as the
baseline, and on a cycle:

| statement | what the action ran | policy |
|---|---|---|
| `DELETE` of a referenced row, `ON DELETE CASCADE` | nothing | the `DELETE`'s own, once, as in the baseline |
| the same with `SET NULL` | the CHECK and the domain CHECK | as the baseline: the action's `UPDATE` meets none |
| the same with `SET DEFAULT` | the CHECK, the domain CHECK and the domain DEFAULT | as the baseline |
| `UPDATE` of a referenced key, each action | the CHECK and the domain CHECK once more, and for `SET DEFAULT` the domain DEFAULT | as the baseline |
| an ordinary `UPDATE` of the same table | its own CHECK and domain CHECK | judged |
| a cycle `a` to `b` and `b` to `a`, `SET DEFAULT` both ways | the default of the table the first reaches only | n/a |
| `a` cascading to `b`, and `b`'s deletion setting `a`'s default | the DEFAULT of `a.bid`, on the table the plan writes | n/a |

So whether a statement is a referential action is a property the statement is
given where `read_actions` makes it (`Statement.from_action`, carried onto the
two halves of a movement it causes), not an inference from the relation it
names differing from the one the plan writes. That inference judged a
self-referencing `SET DEFAULT` as an ordinary write, which left the default it
runs unjudged, and judged the policy that the action bypasses. The statements
that differ only by this property are different statements for the walk, so the
cascaded `DELETE` of a self-referencing key is no longer folded into the plan's
own. Nothing else in the walk reads the named relation to decide how a
statement is judged: the sweep found the two uses, the site queries and the
flag a trigger carries for its refusal text, and both read the property now.

Which relation's object runs (#2748). The same sweep along the other axis, on
16.15 and 18.6, identically: an inheritance parent with a child, and a
partitioned table with a partition and a sub-partitioned partition with its own
partition, each relation carrying a DEFAULT, a CHECK and an index of its own (a
sequence advanced from each), written through the parent, directly, and by an
`UPDATE` that moves the row.

| arm | `INSERT` through a partitioned parent | `INSERT` through an inheritance parent | `INSERT` directly into a partition or child | `UPDATE` through either parent | `UPDATE` directly into a partition or child | row movement | judged |
|---|---|---|---|---|---|---|---|
| column DEFAULT | the parent's | the parent's | the relation's own | none | none | none | the named relation only (fixed) |
| domain DEFAULT | the parent's column: its domain DEFAULT if the parent's column has no DEFAULT | the same | the relation's own column | none | none | none | the named relation only (fixed) |
| `SET DEFAULT` action on a partitioned referencing table | the parent's DEFAULT, and the domain's if it has none; a partition's override never ran | | | | | | the named (declared) relation only (fixed) |
| CHECK | the landing partition's own, and the copies of every ancestor's | the parent's only | the relation's own and its ancestors' copies | the relations holding a matching row, with their copies | the relation's own and its ancestors' copies | the destination's | the named relation and every partition (over-approximation 1); inheritance children for an `UPDATE` |
| index key, filter | the landing partition's, with the clone of the parent's index | the parent's only | the relation's own | as CHECK | the relation's own | the destination's | as CHECK |
| generated | the landing partition's (the expression is the parent's by construction) | the parent's | the relation's | as CHECK | the relation's | the destination's | as CHECK |
| domain CHECK | the column type's, the same on every relation | the same | the same | the same | the same | the same | the closure; the same routines on every relation |
| policy | the parent's | the parent's | the relation's | the named table's | the relation's | none | the named relation only (round 2) |

So an `INSERT` never reaches an inheritance child, an `UPDATE` through an
inheritance parent reaches the child for the rows it holds, and a row's
partition is a fact of its values, which is why CHECK, index and generated stay
judged over every partition (over-approximation 1, with the all-index `UPDATE`
the two already recorded). Not measurable per relation: a generated column
whose expression differs between a relation and its parent (none can; the
tested partitions and inheritance children copy the parent's), and a domain's
CHECK, which belongs to the type, not to a relation.

Every site kind has a step that removes it, and each is excused (#2748, a sweep
of the plan's changes against the sites; all of them run before the rows, in
`order_key` classes 0 to 9 against 11):

| site | removed, before the rows, by | noted as |
|---|---|---|
| CHECK | `DropCheck`; `DropTable` | `checks`; `tables` |
| index key, filter | `DropIndex`; `DropTable` | `indexes`; `tables` |
| column DEFAULT, generated | `DropColumn`; `AlterColumnDefault`, `AlterColumnExpression`; `DropTable` | `values`; `tables` |
| policy | `DropPolicy`; `DropTable` | `policies`; `tables` |
| domain CHECK | `AlterDomain` dropping it; `DropColumn` or `AlterColumnType` of every column that has the domain; `DropTable` | `domain_checks`; `columns`; `tables` |
| domain DEFAULT | `AlterDomain` setting or dropping it; the same column steps; `DropTable` | `domain_defaults`; `columns`; `tables` |
| any, on a partition | `DetachPartition`: a write through the parent no longer reaches it | `detached` |

A column the plan retypes keeps its own default and expressions (they are
re-cast), so only the domain is excused; a column whose default or expression
changes keeps its domain, so only the default or expression is. `DropType` of a
domain runs after the rows (class 18) but cannot until no column has it, so the
column steps above are what excuse it. A detached partition is excused only for
a write that does not name it: a write to the partition itself, or to its own
partitions, still runs what it holds. Not excused, because it is not a removal:
`SetRowSecurity` and `AttachPartition`. A partition attached by the plan is
judged when the statement runs, not before (`check` reads the catalog as it
stands).

Refused. The words are the predicate's own, with the site named as
`the existing CHECK `ck` of app.t`, and the same three ways out: bring the
routine into the project, list its owner in `trusted_roles`, or set
`pin_type_routines: true`; a routine that sets no `search_path` also gets
`ALTER FUNCTION ... SET search_path`. An existing expression the user never
touched is refused too: it runs as the deployer on the plan's own statement, which
is the threat a new CHECK is (maintainer, 2026-11-07).

<a id="dec-2563-10"></a>

**DEC-2563.10. A policy is judged only where row security applies to the deploying role (PostgreSQL).**

(#2563, slice 2c.) A policy's expression runs only for a role subject to row
security. The answer is the server's own, `pg_catalog.row_security_active`, asked
of the deploying role for the table in the guard's transaction, so the owner
without `FORCE`, a superuser and a `BYPASSRLS` role skip policies exactly as the
engine does, and the owner with `FORCE` and a role that is not the owner do not.
Only the policies that apply to the role (`public`, or one it is a member of) and
to the command are read: `WITH CHECK` of an `INSERT`, both of an `UPDATE`, `USING`
of a `DELETE`; a `SELECT` policy joins an `UPDATE` and a `DELETE`. A referential
action bypasses row security (measured on 16 and 18: a policy on the table a
cascade writes did not run, even for the owner with `FORCE`), so a table reached
only by an action has its policies skipped. A policy with a subquery cannot be
read by the decoder and is refused like any unreadable tree, and so is judged
only where it can run.

Which expression of a policy each command runs was measured the same way
(2026-11-08, 16.15 and 18.6, identically), by advancing a separate sequence
from the `USING` and from the `WITH CHECK` of one policy and running each
command as a role the policy applies to:

| command | `USING` runs | `WITH CHECK` runs |
|---|---|---|
| `INSERT` | only for a policy that has no `WITH CHECK` (it is used instead) | yes |
| `UPDATE` | yes, for the row it finds | yes, for the row it writes; without one, the `USING` again |
| `DELETE` | yes | no |

A `FOR ALL` or `SELECT` policy's `USING` also runs for the read an `UPDATE` or a
`DELETE` does first, and so a `SELECT` policy joins both, as above. So a command
judges only the expression it runs: `FOR ALL USING (true) WITH CHECK (f)` is
never refused for a `DELETE`, and an `INSERT` of a policy that has its own
`WITH CHECK` does not judge its `USING`. `INSERT ... ON CONFLICT` runs both
expressions and `RETURNING` adds none, but the plan emits neither. A policy
without a `WITH CHECK` still falls back to its `USING` for an `INSERT`.

Whose policies. The policies of the table the SQL names, and no other.
Measured on 16.15 and 18.6, identically (2026-11-08), for an inheritance parent
with a child and a partitioned parent with a partition, each table carrying a
policy that advances a sequence of its own, as a role the policies apply to: an
`UPDATE`, a `DELETE` and an `INSERT` through the parent run the parent's policy
and never the child's or the partition's (an `INSERT` routed to a partition
included), and the same three written directly to the child or partition run its
own and not the parent's. It follows that a parent without row security
enabled applies no policy to a write through it even when the child has one (the
guard's live test asserts it). So the policy query is limited to the relation the statement names, while the other
kinds of expression keep the descendants and partitions the statement reaches.

Measured on 16.15 and 18.6, identically (2026-11-07): `row_security_active` is
false for a superuser, for the owner without `FORCE`, for a `BYPASSRLS` role and
for a member of the owner without `FORCE`; it is true for a role that is not the
owner, and for the owner and its members with `FORCE`. The guard's tests assert
exactly that table. What the lock does not settle: under `ROW EXCLUSIVE`,
adding or dropping a CHECK, a default, an index or a policy, enabling row
security and tightening a domain wait for the writer, but `ALTER DOMAIN ... SET
DEFAULT`, `ALTER DOMAIN ... DROP CONSTRAINT` and a routine's body do not. The
domain's default is re-read immediately before each row statement (`check`), and
a routine's change is the pins check's, as for every other site.

<a id="dec-2790-1"></a>

**DEC-2790.1. Kinds of change are grouped into families, and an arm may name a
family (#2790).** `Change` is matched without a wildcard everywhere, so that a
new kind does not compile until each consumer has decided about it
(ORDERING, "Keeping this current"). Measured on `c905a3450`, that rule cost
155 runs of payload-free arms outside `change.rs`, 1,856 lines, 33 of them
listing twenty or more kinds; and the kind #2774 added was named 79 times in
35 production files, 57 of them an arm saying it does not apply. The same sets
were listed together again and again: about seven edits in ten for a new kind
restated a decision already made for kinds like it.

`change_family!(<family>)` expands to the variant patterns of one of fourteen
families (tables, table properties, partitions, columns, constraints, indexes,
policies, rows, modules, permissions, type values, roles, types, extensions),
`ChangeFamily` names them, and `Change::family` is the total match built from
the macro. `catalog_change!` (DEC-2447.5) is now the last three families, so a
kind is listed once. A macro and not a method for DEC-2447.5's reason: a guard
does not count towards exhaustiveness, and only patterns keep a consumer's
match exhaustive.

Rejected: a wildcard arm, which lets a new kind read as "not applicable" at
every consumer; and a static record per kind (risk class, sort class, label),
because those depend on the payload (`intrinsic_risks_with`, the ordering
annotations), so the record would be wrong or grow a callback per property and
trade the compile error for a default.

What it gives up, deliberately: "read every site when adding a kind" becomes
"read every site of its family". A kind that joins a family joins each arm
naming the family with no compile error. The macro's doc says to name the
members wherever one differs, and not to use it in `matches!` or `if let`.
This entry adds the vocabulary and converts `Change::catalog_object` only;
consumers move to it, to a projection in `change.rs`, or to the effects table
case by case, each shown equal to the listing it replaces.

<a id="dec-2878-1"></a>

**DEC-2878.1. The kinds a schema holds are listed once, and a whole-schema
consumer walks the list (#2878).** `Schema` is a struct of maps. A consumer of
a whole schema wrote its own walk over the maps it knew, so a kind added to
`Schema` compiled in every such walk and was silently left out of each one
that was not told about it. Measured on `4deb4a916`: a throwaway kind fails
the build at seven sites (the exhaustive destructures in the two docs
renderers, `main.rs`, twice in `bootstrap.rs`, and `spelling.rs`), while the
other walks and membership predicates keep compiling (counted in DEC-2878.2;
"more than two hundred", as this entry first said, counted per-kind lists of
every sort). #2818, #2831, #2846, #2851 and the eight review rounds behind #2855
are each one of them missed; the kinds added in #2728, #2448, #2447 and #2729
touched 45 to 75 files apiece.

`pbps_model::kinds` holds the list (`schema_kinds!`), a marker type per kind
implementing `SchemaKind`, the `KindTag` values, and `each_kind!`. A consumer
states its question as a trait bounded on `SchemaKind`, answers it per kind,
and walks with `each_kind!(|K| <K as Question>::answer(..))`. A kind with no
answer is a missing implementation, so the consumer does not compile until it
answers, even with "nothing". A guard destructures `Schema` against the list,
so a field the list leaves out does not compile either. The list is in the
order a schema is written out and built, not in `Schema`'s field order, which
is the serialized order and does not move.

A macro over marker types and not a visitor trait: a visitor's method cannot
be generic over the consumer's own bound, so it would either take a fixed
shape per kind (one more list to keep) or erase the types. The macro compiles
its body once per kind in the caller's scope, so `?` and early returns behave
as in a loop.

Rejected: finishing DEC-2790.1's direction and stopping, because a kind that
adds no `Change` variant (text search, as first held) gains nothing from it;
and replacing `Schema` and `Change` with a universal object-and-attribute
graph, which lists fewer files per kind but moves "did every consumer answer"
from the compiler to tests, the opposite of what DEC-2790.1 and ORDERING keep.

What it costs, deliberately: lines. A converted walk becomes one answer per
kind. What stays as it is: `Change`, its families, the operation effects, the
SQL lowering and the wire formats remain exhaustive matches and typed DTOs;
registration is static, and nothing registers itself at run time (SPEC 14.3).
This entry adds the list and converts `declaration_file::paths_of` only.
Consumers move to it step by step, each shown equal to the walk it replaces.

<a id="dec-2878-2"></a>

**DEC-2878.2. The reach of the kind list is narrower than DEC-2878.1 took it
to be, and the identity file has its own list (#2878).** A census on
`7039285a5`: besides the 8 exhaustive destructures, about 15 sites name three
or more of `Schema`'s maps together and about 75, in 39 files, name two or
more. Most of the sites that name several maps are not over `Schema` at all but
over `IdsFile`, whose maps are the kinds that hold an identity (tables,
columns, roles, types, extensions), a different set. And of the four additions
DEC-2878.1 measured, only text search added a map: the exclusion constraint,
comments and the extension update spread through `Change` dispatch, which is
DEC-2790.1's ground.

So this issue stops at the walks and at the three enums a new top-level kind
forces a variant into (`LoadedFile`, `Declaration`, `LimitationTarget`). Load,
pull, the differ and the engine catalog reads are not reorganised per kind:
that would serve the rare case. The other enums with a member per kind
(`ObjectKey`, `NameKind`, `UidKind`, the annotation `Root`, `Removal`,
`Namespace`, the ids tree) were compared pairwise and are not one concept
spelled several times; each holds what the others lack (a loaded definition,
an unreadable catalog object, a bound uid, a sub-object selector, an engine
namespace), so they are not merged. The measure is the number of compile
errors a throwaway kind produces, recorded per change, and not a count of
files on replay: about 18 of the 45 files of the text search addition are the
kind's own code, tests, docs and the format version.

`IdsFile` gets the same treatment by a smaller means: `each_name_map!` in
`ids.rs` is the one list of its uid-to-name maps, behind `live_uids`,
`held_uids`, `contains_uid`, `fill_names_from` and the checks of `validate`.
It is private to that file because the maps share a shape (`uid -> name`), so
the consumers need methods and not a walk of their own. It found its first
instance on arrival: `pbps state diff` completed each record's identities from
the other for tables, columns, roles and types and not for extensions, so one
extension recorded under a uid in only one of the two states was given a
derived uid in the other and compared as two objects.

<a id="dec-2790-2"></a>

**DEC-2790.2. `Change` is an enum of fifteen family enums, moved in one change,
and a change is still written, printed and ordered as one kind (#2790).** The
families of DEC-2790.1 are now types: `Change::Table(TableChange)`,
`Change::Column(ColumnChange)` and so on, one outer variant per family and one
enum of kinds inside it. The inner name is the singular of the family and
`Change`, except the permissions family, whose enum is `GrantChange` because
`PermissionChange` is another type of change.rs. What it buys is a typed
boundary: a function for constraints takes a `ConstraintChange`, a consumer
that has no business with a family says so in one outer arm, and the large
emitters and preflights can be split by family. The census of #2790 measured
that none of the 220 matches over `Change` computes its answer from the kind
alone, so a table of properties per kind had nothing to absorb; this is the
other remedy, and it does not lower the number of real decisions a new kind
needs.

Why enums and not the macro: `change_family!` could only be used as a match arm
and told a function nothing about what it was handed. A function that wants the
constraints of a plan wants the type. The two macros stay until the arms that
name whole families are collapsed (the third step of the issue), and keep
working: they expand to the nested patterns.

Why one change and not a family at a time. A half-moved enum breaks three things
the compiler cannot see, each measured on a trial that moved two families: a
plan that fails to read loses the wording of its refusal for every kind, because
a derive over the flat part cannot be told to skip the moved kinds; the
planner's tie-break and the words of a refusal are built from `Debug`, so a
saved plan's order changed (and `change_in_words` named the family); and a
refusal that compares `mem::discriminant` of two changes compared families, which
no test noticed. All three are put right by one thing, which cannot be written
for a half-moved enum without a copy of the kinds that remain:
`change/wire.rs`, which writes `Serialize` (the family's enum writes its own
`op`), `Deserialize` (the `op` read where it is met, as the derived enum read its
tag; the entries kept whole and read by the family's derive afterwards, so the
wording and the absence of a position of a field refusal are the flat enum's),
`Debug` (the kind alone), and `JsonSchema` (the flat `oneOf`) for `Change`. The
pins of the preparation PR hold all of it to the flat enum's words and bytes,
and `Change::same_kind` compares kinds. No saved byte, message or order changes.

What was given up: a kind that joins a family joins every arm that takes the
family whole (`Change::Table(_)`) with no compile error, as it joined every
`change_family!` arm. Inner matches stay exhaustive and have no wildcard.

The rule for a new kind of change: it goes into the enum of its family, its op
into the table of `change/wire.rs` (`the_ops_are_the_kinds_of_the_family_enums`
and the unknown-op pin of `tests/change_wire.rs` fail until it is there), and its
row into ORDERING.md; every `match` over that family's enum then asks for it. A
new family gets an enum of its own, a variant of `Change`, a row in the op table
and a `ChangeFamily` variant, and the pins say where each is missing. The rewrite
tool `scripts/change_family_rewrite.py` stays until the freeze of #2790 is over,
so that a branch opened before the move can be carried across it.

<a id="dec-2790-3"></a>

**DEC-2790.3. Whole-family patterns replace the transitional macros, and decide
for every member of the family, including future ones (#2790).** The
`change_family!` and `catalog_change!` macros are removed. A whole-family
pattern `Change::<Outer>(_)` decides for every member of that family, including
a future one, in match arms and in `matches!` and `if let` alike. When adding a
kind, read every such pattern of its family and name the members wherever one
differs. Inner matches keep naming the members and remain exhaustive.

The mechanical collapse replaces macro sites and complete sets of payload-free
member alternatives with outer-family patterns. It leaves member sets with any
field binding, guards or partial membership alone; those keep their individual
decisions. Wrapper patterns collapse only when the complete set occupies the
same nesting position with the same wrapper. Comments between alternatives are
retained with their member patterns. An arm whose leading comment says
"rather than a wildcard" keeps its member listings; macro substitution
still applies there because it preserves the accepted kinds.

<a id="dec-2878-3"></a>

**DEC-2878.3. Of the three enums a new kind forces a variant into, only
`Declaration` is given its answers in one place (#2878).** A census on
`a08d62d0c` found 31 production sites that match on `LoadedFile`, `Declaration`
or `LimitationTarget`; a new kind with a variant in each has to edit 20 of them
in 12 files. They are not alike.

`Declaration` is one-to-one with the kinds, and four of its sites asked the
same three questions of it with a match of their own: does the kind hold an
identity and under what name (`declared_paths`, `ids_cmd::named`), which uid
does the identity file hold for it (`declared_placement`), and what does a
message call it (the resolver's refusal text). Those are now
`Declaration::identity`, `uid_in` and `described`, beside the enum, so a new
variant stops compiling in the file that adds it and in no consumer. Methods
on the enum and not a trait per kind with generated variants: the enum
exists, its variants carry the key already, and a generated enum would need a
second list in step with `schema_kinds!` to save three matches. The sites
that stay explicit do different work per kind: the partition child of a table,
a table's column order, a routine's argument normalisation, the annotation
roots and their two refusals.

`LoadedFile` keeps its matches. Two of its seven variants' consumers are the
same projection written twice (`fmt`), but collecting them means generating
variants with an associated payload per kind, across a crate boundary, for
three sites; the loader's own matches are different logic per kind and would
stay either way.

`LimitationTarget` is not a list of kinds at all. It is a list of namespaces
a catalog object can be unreadable in: `Relation` covers tables, named modules
and relations no kind declares; three variants split the module family by how
much of an identity could be read; there is none for extensions or roles.
Deriving it from the kind list would lose exactly those distinctions, and its
sites are namespace questions. It stays as written.

<a id="dec-2790-4"></a>

**DEC-2790.4. A dialect's emitter takes each family in a module of its own
(#2790).** The top match of PostgreSQL's `emit_statements` has one arm per
family, `Change::Column(column) => column::emit(..)`, and each family's arms
live in `crates/pbps-pg/src/emit/<family>.rs`, matching that family's enum
exhaustively. Adding a kind means editing its family's file, where only that
family is in view, and two branches that add kinds to different families no
longer meet in one twelve-thousand-line file. The maintainer chose this over
one function per family inside `emit.rs`, which is half of the same move and
would have disturbed the branches twice.

The split was mechanical (`scripts/change_family_split.py`, generic over a file
and a function, reused for SQL Server's emitter and both preflights): every arm
moved verbatim, in order; a family function takes exactly the parameters its
arms use; an arm that named two families became one copy in each, its guard and
body unchanged and its leading comment with the first. The helpers the arms
call stay in `emit.rs` for now (`use super::*`): moving each helper beside its
only family is a separate step, judged helper by helper.

SQL Server's emitter (`crates/pbps-mssql/src/emit/`) is split the same way,
with two rules the tool applies wherever they arise: a parent with no
out-of-line module yet takes the new `mod` lines after its last top-level
`use`; and a family answered by one unguarded whole-family arm (`Change::Policy(_)
=> refuse`) keeps that arm in the dispatch, since a module would hold only
`match policy { _ => .. }` around it.

Both preflights' `build` follow (`crates/<engine>/src/preflight/<family>.rs`,
each family function named `preflight`). The tool takes them under rules that
hold for any target: the match must be the function's tail expression, since a
moved `return` or `?` would otherwise run what follows it; generic parameters go
to a family function whose parameters name them; and a comment between the
alternatives of a shared arm moves with the alternative after it.

<a id="dec-2798-17"></a>

**DEC-2798.17. The three change-family tools are removed once the last branch
that predates the move has crossed it (#2798).** `scripts/change_family_rewrite.py`,
`scripts/change_family_collapse.py` and `scripts/change_family_split.py` did the
mechanical moves of #2790 and carried older branches across them (DEC-2790.2,
DEC-2790.3). DEC-2790.2 kept the rewrite tool until the freeze was over. The
last open branch cut before the move, #2911, has merged, so no input the tools
accept is left: the macros they rewrote are gone and the functions they split
are already split. They are deleted with their tests and the three steps of the
`lint` job that ran those tests.

The entries above still name the tools, as the record of how the moves were
made; the scripts themselves are in the history at the merge of #2911. A later
mechanical move of the same shape starts from that history instead of from a
tool kept green against code it can no longer read.

<a id="dec-2950-2"></a>

**DEC-2950.2. A SQLite type is a run of words whose letters decide its
affinity; pbps writes any name the policy allows, with the affinity the rules
give it (#2950).** The other two engines have a catalogue of type names. SQLite
has none: it takes any run of words as a column's type, keeps the text as
written, and uses the letters inside it for one purpose, the column's affinity.
`point` is an integer column, `charm` is a text column, `uuid` is numeric, and
`serial` is accepted and numbers nothing. `crates/pbps-sqlite/src/types.rs`
answers the questions apart.

- **Affinity is the engine's five rules, and nothing else.** In order, the text
  contains `int` (integer), `char`, `clob` or `text` (text), `blob` or is empty
  (no conversion), `real`, `floa` or `doub` (real), else numeric. The function
  is tested against the engine over a corpus by two probes that tell all five
  apart (`CAST('1.5' AS t)` and `CAST('12' AS t)`), not against the
  documentation. Integer and numeric store every value alike; they differ in a
  cast and in one more place, the rowid.
- **Only `integer`, with no arguments, can be the rowid.** `int`, `bigint` and
  `integer(5)` as a single-column primary key are ordinary columns that accept
  NULL. So `int` and `integer` are two types. The cost of changing between them
  depends on the direction, measured by rebuilding by hand: **into** the alias
  (`int`, `bigint`, `numeric` or `integer(5)` to `integer`) is `Narrowing`,
  because an `int` key may hold NULLs and the rebuild turns each into a number
  (two NULLs became 1 and 2); **out of** it keeps every stored value and class
  for a key column and for one that is not a key, so it follows the ordinary
  storage rule (`Safe` between names of one storage behaviour). The function
  sees types and not keys, so into-alias is `Narrowing` for any column, the
  conservative side. What does change out of the alias is a later insert that
  omits the key, which then stores NULL; that moves no stored value and is a
  matter for a plan note, not this gate.
- **Lengths and precisions are compared as declared.** SQLite enforces none, so
  `varchar(10)` to `varchar(20)` moves no value and is `Safe`, but it is still a
  change of declaration and is planned as one. Two names of one affinity are
  also two types (`varchar` and `text`), and a change between them is `Safe`.
- **A change of affinity is `Narrowing`, except into `blob`.** Integer and
  numeric store alike, so a change between them is `Safe`. Any other change
  converts what the column holds (a number becomes text, `0012` becomes 12).
  A `blob` column converts nothing, so a change into it keeps every value and
  its class from any affinity and is `Safe`; out of it is `Narrowing`. Both
  directions are measured by a copy on the engine.
- **One alias table, for spellings that cannot differ in effect:** `double
  precision` is `double`, `character varying` and `varying character` are
  `varchar`, `native character` is `nchar`. Each pair has one affinity, is
  outside STRICT's six and has no rowid alias. Whitespace inside a name is
  collapsed to one space.
- **The policy is one function, `types::standing`, and is provisional.** A word
  that is a reserved keyword is refused, because SQLite reads `int not null` as
  a column with a constraint. So are eight keywords that stand bare as a name
  and are a syntax error inside a type (`cross`, `full`, `indexed`, `inner`,
  `left`, `natural`, `outer`, `right`): the list of words refused as a bare
  name is not the rule for a type, so every keyword is run on the engine in
  type position. A type of 16 bytes or more that ends in `always` is refused
  too: SQLite cuts that word, and a `generated` before it, from the text it
  stores, so the column would not read back as declared. A word on the promise list is refused wherever it
  stands, because SQLite accepts `int auto_increment` and `int identity(1,1)` as
  a type whose text contains the word, and numbers nothing. A name goes on that
  list when the engine it comes from creates or restricts values as part of the
  type and SQLite does neither: numbering (`serial` and its sized forms,
  `identity`, `auto_increment`, `autoincrement`), a version that changes by
  itself (`rowversion`), a set of allowed values (`enum`). The list is about
  promised behaviour, not affinity. A documented name is documented; every other
  name is unlisted: written with the affinity the rules give it and marked, so a
  later layer can say what that affinity does (`uuid` is numeric, and digit-only
  text is stored as a number).
- **STRICT keeps its closed set:** `int`, `integer`, `real`, `text`, `blob`,
  `any`, no arguments. The model has no table flag for it yet, so this is the
  rule a declaration will be checked against and nothing can ask for it.
- **Arguments** are what SQLite takes, measured: one or two signed numbers,
  which it ignores. A sign, a space after it, decimals (`1.5`, `.5`, `5.`),
  exponents, hex, any length are all valid, and the model carries every one (a
  whole number as `Int`, anything else as text), so all are accepted and
  compared as declared. `max`, a name, a string, `NULL`, `1_000`, a second
  sign, `1e`, `0x`, a third argument, a trailing word after the parentheses and
  any argument position inside the name are refused, as SQLite refuses them.
- **Type words** follow the engine, not the model's parser: letters, digits,
  `_`, `$` and non-ASCII characters, not starting with a digit or `$`, so a type
  built outside the parser (a saved plan, the catalog reader) is not refused
  for a spelling SQLite takes.
- **Known gaps for the catalog reader (item 4),** each valid SQLite that
  `normalize` refuses and each pinned by a test that names it: a column with no
  declared type (the model has no empty type: its parser refuses it and a saved
  plan would not read back); a comment inside the parentheses (the model splits
  arguments at every comma); an array spelling such as `text[]`, a word on the
  promise list such as `int auto_increment`, and a quoted type word that is a
  keyword such as `"not null"`, which are refused on purpose because writing
  them unquoted would say something else. The reader reports each by name and
  does not guess.

Rejected:
- **A closed catalogue of the documented names (option A).** It refuses most
  existing databases at `pull`, because applications declare `uuid`, `json`,
  `timestamp` and `boolean` freely. It stays one line away: `standing` returns
  `Refused` instead of `Unlisted` in its last branch, and the policy table
  test (`unlisted_names_are_written_with_their_rule_affinity`) changes in step.
  The maintainer's answer is still to come.
- **Equal when the affinity is equal.** It would hide the rowid difference and
  STRICT's set, and a declaration would stop meaning what it says.

Pinned by the affinity oracle test, the policy table, the catalog round trip
(a normalized type written, read back and normalized is unchanged), the
argument and type-word tests that run every form against the real engine in
both directions, the hand rebuild of both rowid directions, and the STRICT and
rowid tests.

<a id="dec-2950-8"></a>

**DEC-2950.8. A SQLite column with no declared type is the reserved type `untyped`, written as no type at all (#2950).** `CREATE TABLE t(a)` is valid SQLite, common in existing databases, and a column with no type has BLOB affinity: it converts nothing. A type cannot be empty in the model, and DEC-2950.2 left the column as a known gap. The reserved word closes it: a declaration, a plan and a catalog read all carry `untyped`, and the only place a type's text enters SQL, `emit::column::definition`, writes nothing for it, so the file keeps exactly the column it had.

- **Why a reserved word and not `blob`.** `blob` is a declared type. A file whose column has none, read as `blob`, would have `blob` written into its `CREATE` text the next time the table is rebuilt, which changes what an application's own `CREATE TABLE` text says and what any other tool reading the declared type sees. The reserved word round-trips letter for letter.
- **The word must never reach the engine as a type.** Measured on twelve values: a column declared `untyped` has NUMERIC affinity (none of the five rules' letters is in the word), so it stores `'1'` as the integer 1, `'1e2'` as 100, `'  12'` as 12 and `'007'` as 7, exactly as `numeric` does, where a column with no type keeps the text. `CAST('1.5' AS untyped)` is the real 1.5, not a blob. Written, the word would silently change what the column stores. `affinity("untyped")` therefore stays NUMERIC (it answers for a name as the engine reads it), and `affinity_of` of the reserved *type* is BLOB (it answers for the column the word stands for).
- **Only the bare word is reserved**, in any ASCII case and with no arguments. `untyped int` (INTEGER affinity) and `untyped(5)` (NUMERIC, the argument ignored) are ordinary types, written as they are. No type people write was found to collide with the word: it is not in SQLite's list of names, not a keyword.
- **`types::read_back`** is what the catalog reader calls for every column: the empty type is `untyped` (the caller must also see in the stored text that the column has no type words, because a quoted empty name, `a ""`, is reported empty too and is a NUMERIC column, measured); a quoted name of only white space is refused, being NUMERIC as well; any other text parses and normalizes as a declared type does; and a column **really declared** `untyped` is refused, by name, because read as the reserved word it would be written back with no type and change from NUMERIC to BLOB.
- **Where the word goes.** `normalize` gives it one canonical spelling; `standing` lists it (`Standing::Untyped`); `change_risk` reads `affinity_of`, so a change into or out of it costs what a change into or out of `blob` costs (into it from any affinity is `Safe`, out of it to another affinity `Narrowing`, to the rowid alias `Narrowing`, which the rebuild carries since DEC-2950.34), tested in both directions against every documented name; STRICT refuses the word and also a column with no type (measured: "unknown datatype" and "missing datatype"), and `strict_allows` says no. A type change involving it is the rebuild's like every type change, and the rebuild must write columns through `definition`. The plan, the state and the saved schemas hold a type as text, so no format number moves.

Rejected:
- **`blob`**, for the reason above.
- **Reading a column declared `untyped` as no type**, which converts what it stores on the next rebuild.
- **Refusing every type that contains the word**: `untyped int` and `untyped(5)` are ordinary names and nothing about them is ambiguous.

Pinned by the engine's own behaviour for a column with no type, one declared `untyped`, `numeric` and `blob` side by side; the emitted `CREATE TABLE` and `ADD COLUMN` (with and without `NOT NULL DEFAULT`) against tables written by hand, in both directions, and the negative that a column declared with the word is another table; the property that no statement the emitter writes holds the word as code (a column named for it, a string, and the ordinary types that hold it are covered); the differ adding a column with no type and converging; every declared type surviving the engine and `read_back`; the empty and blank types read as the word; and a column really declared with the word refused by name.

<a id="dec-2950-15"></a>

**DEC-2950.15. The SQLite preflight asks the connection and the file and not the rows, and finds an unwritable database by a rolled-back `CREATE TABLE` of a random name (#2950).** `crates/pbps-sqlite/src/preflight.rs`; item 6 of the epic, first PR. It is the pre-flight of SPEC §7.5 with what a server needs taken out: no session pins, roles, editions or rename impact (SQLite has none to ask, `manages_roles` is `false`), and no data probes (below). What is asked, one line each naming the object, an unreadable answer an error and never an empty list:

- **The connection's six settings**, each measured on the bundled 3.54.1: `foreign_keys` on (the library is built with it, and the connection module reads it back); `legacy_alter_table` off (on, `ALTER TABLE t RENAME TO t2` succeeds and leaves `CREATE VIEW v AS SELECT c FROM t` and a trigger naming `t`, and the view then fails `no such table: main.t`: every statement succeeded); `ignore_check_constraints` off (on, a `-1` goes into `CHECK (a > 0)`, and the ledger's widths rest on `CHECK`s); `defer_foreign_keys` off (on, an orphan insert succeeds and fails at `COMMIT`, away from its statement); `query_only` off; `writable_schema` off. The connection is this tool's own and nothing outside the process sets these, so the read is a guard for the wiring and for a library that is not the bundled one, as the connection module's read of `foreign_keys` is. They are refused and not warned about.
- **The journal must not be off.** SQLite documents a rollback as undefined with `journal_mode = OFF`. Measured on 3.53.1: a small rolled-back transaction is dropped from the page cache, and one of 200,000 rows under a small cache reports a successful rollback and leaves the file 22 MB larger. A failed apply could keep part of what ran, and the writable probe below rests on a rollback too. It is a problem line of the connection, and the probe refuses with the same line before it creates anything.
- **The library against the plan.** `Form::of(change)` names the in-place form a change is written in (every kind of change is named, so a new one does not compile until it is classified), and each form's arrival is compared with `sqlite_version()`; the reader's own floor (`PRAGMA table_list`, 3.37) is stated too. DEC-2950.4 makes the floor gate only text kept in the file, because the in-place forms run on the linked library, so this check cannot fail with the bundled one. It is the guard that entry says comes back if statements are ever run on another library, and costs a version comparison.
- **The ledger**, `state::ledger_problems` (DEC-2950.14), so a caller has one answer.
- **Whether the file can be written**, at apply only (`plan` writes nothing). The first write of an apply makes the journal beside the file, and in a write-protected directory fails with `attempt to write a readonly database`, which names neither the directory nor the journal. The probe is `BEGIN IMMEDIATE`, `SAVEPOINT`, `CREATE TABLE main.__pbps_probe_<16 hex digits of randomblob> (x)`, then the transaction rolled back (inside a caller's transaction, `ROLLBACK TO` and `RELEASE` of the savepoint only). Compared on the bundled library, in a writable and a write-protected directory, with the first real write (`INSERT`, `CREATE TABLE`):

  | Probe | Write-protected directory, delete mode | Writable directory |
  |---|---|---|
  | `CREATE TABLE` of a random name in a savepoint | **fails, extended code 1544, as the real writes do** | ok; the file's bytes and the directory unchanged |
  | the same without the savepoint | fails 1544 | ok |
  | `INSERT` into a ledger table | fails 1544 | ok; needs the ledger to exist |
  | `DELETE ... WHERE id = -1` on a ledger table | **ok**: it dirties no page, so it proves nothing | ok |
  | `PRAGMA user_version` to its own value | fails 1544 | ok; it is a write to a field the application owns |
  | `CREATE TEMP TABLE` | ok: the temp database has its own journal | ok |

  The savepoint probe is chosen because it fails exactly as the first real write does, needs no ledger, and writes to nothing the application owns, even to the value it holds. The message says the directory is write-protected when the code is 1544 and says the file, directory or connection is read-only for any other read-only code. A write-ahead file in a write-protected directory cannot be opened at all (its shared-memory file cannot be made; even `SELECT count(*) FROM sqlite_schema` fails), so the connection's open already refuses it and this check adds nothing there. A second writer is reported as busy through the ledger's `explained` sentence and not as an unwritable file.
  One failure of the probe is not an answer: its table needs a page, so a database at `max_page_count` with no free page refuses it with `SQLITE_FULL` (code 13) while a rename, or an insert where there is room, still commits there (measured on 3.54.1). The probe therefore lets that code pass, and only when the database is seen to stand at that limit (`page_count` at `max_page_count`, `freelist_count` zero): the same code comes from a volume or a quota with no room, where the first real write fails too, and that stays the engine's error. In a write-protected directory the journal fails before the page is asked for (measured), so a full database there is still refused.
- **A note, not a refusal, when the project's floor is older than the library.** Whatever runs here runs on the bundled library, and the floor gates only the text this tool writes into the file, and of that only `TRUE` and `FALSE` (DEC-2950.4, #2965), so a declared default, check, index filter or view body can keep syntax newer than the floor (`DEFAULT (1_000)` needs 3.46, and a file that keeps it does not open on 3.45.1). Nothing run on the newer library shows it, and no older library is available to measure with; the note says so where the floor is below the library, naming both versions.

**No data probes.** SQLite refuses a violated `CHECK`, `SET NOT NULL`, unique index or a parent's drop with child rows itself, atomically inside the plan's transaction (measured: the statement fails, the transaction stays open, a rollback restores everything), and only the words are poor (`constraint failed`, with no constraint and no count). The rehearsal's copy of the file (item 6, second PR) is where the engine reports them with the statement named.

Rejected:
- **`PRAGMA user_version = <its own value>` for the writable probe.** It changes nothing on disk, but it is a write to a field the application owns, and a reader of the code cannot trust that.
- **A write to a ledger table.** `INSERT` works as a probe but needs the ledger to exist, and the delete that matches nothing proves nothing.
- **`PRAGMA integrity_check` or `quick_check`.** They read the whole file, and both answer `ok` for a view that names a table that is gone.
- **Refusing on the floor.** The floor does not gate the in-place forms (DEC-2950.4); a refusal would refuse valid plans.

Amended by DEC-3502.6 (#3502): the writability probe is removed; the lock's and the connection's read-only errors are named instead. The other checks stand.

<a id="dec-2988-2"></a>

**DEC-2988.2. The count statements of the basic probes are written once, in `pbps_dialect::count_probes`; an engine gives its spelling and its unique key's NULL rule as one `CountSql`, and everything that decides which rows a statement meets stays the engine's (#2988).** Stage 1, item 2 of the base-layer route, measured before any code: the count statements of a check, a unique key, a primary key, a unique index, `NOT NULL` and a foreign key's orphans are 6% of PostgreSQL's probe lines and 15% of SQL Server's, and less than a fifth of those lines build the statement. The statements are the same on both engines in everything but spelling and one rule, so they are one module beside `plan_rows` (DEC-1775.1): `nulls`, `duplicates`, `check_violations`, `orphaned`, and the relation `r` with its keys `r.k0 .. r.kn`. Every probe's text is byte for byte what it was: no existing probe test changed, which is the evidence. Each engine's value is also pinned by one test of its own, read off the statement a unique key's and a primary key's probe end in.

- **`CountSql` is plain static data with no default.** Four spellings (the count that answers a probe, the sum of the per-group counts, a count inside a group or a term, the test for NULL) and `UniqueNulls`. PostgreSQL's duplicate probe was first ported from SQL Server's with `GROUP BY`'s rule and refused a plan the engine accepts, because its unique key is `NULLS DISTINCT`; a field an engine must fill makes the next one answer that before it has a probe.
- **Nothing in the module quotes.** A relation, a key expression, a predicate and a literal arrive as text the engine already wrote, so there is no quoting hook and no way to quote for the wrong engine. SQL Server's collated keys and PostgreSQL's collation marks are the caller's expressions.
- **The orphan count is returned as its `FROM` and `WHERE`.** SQL Server counts it directly; PostgreSQL makes it one term of a sum over the partitions it cannot see through the parent, then clamps the sum. The join is each engine's own: a static `COLLATE` on one, collations read at run time on the other.

What stays in each engine, unchanged: every arm's gating and its unchecked messages, the rows after the plan (`rows_after`), the stored-name translation, the key comparison and pre-delete count, which are SQL that writes SQL over the engine's catalog, and the engine's own hazards. The code grows by about a hundred lines. What an engine written later gets is the six statements for a five-field value; it still owes its own rows after the plan, its stored names and its own hazards, so the probe area of a new database costs about what SQL Server's module does.

Rejected:
- **A shared `rows_after`.** The same eight steps with a different rule inside every one. It would be one function with about eight hooks, and the measured reasons that sit beside each step (DECISIONS 112, 124, 151, 152, 164, 165, 170, 171, 236 and 281 on SQL Server; 124, 136, 236, 273, 449, 480 and DEC-2394.1 on PostgreSQL) would be split over three files. SQLite has no data probes (DEC-2950.15), so there is no third engine to show which steps are common.
- **Shared key comparison.** Every line of it is spelling, so sharing it means building SQL from fragments, which DEC-2988.1 decided against for the ledger's statements.
- **A shared walk and dispatch.** It would turn `AsStored` into a trait to save about forty lines an engine.
- **A hook for quoting.** The callers already hold quoted text, and a hook is one more thing an engine can answer wrongly.

<a id="dec-2447-15"></a>

**DEC-2447.15. A package is updated beside a use that already stands: the use is held to the version the target holds until the update runs, and to what the rehearsal proved after it.**

(#2447, G4.) DEC-2447.12 and DEC-2447.14 told the user to update in a plan of its
own, and that plan was refused as well: the rule that the installed version is
the declared one was asked of every use, standing or added. Measured on 16.15 and
18.6, identically: `pg_trgm` 1.5 to 1.6 beside a GiST index or an exclusion on
`gist_trgm_ops`, and `hstore` 1.7 to 1.8 beside an `hstore` column, had no plan.
The routine pins (DEC-319.1) were a second wall behind it. A pin's input holds the
extension's version, and the members of a package that a role short of a
superuser installed are pinned, so such a package could not be updated even with
no use of it.

**Standing and added.** A use stands when no change of the plan names the object,
the project manages the package, and the plan's update starts from the version
the target holds. A use the plan adds keeps DEC-2447.12's rule and is refused by
name, with the two-plan remedy and not as a version mismatch. That holds whether
the target has the object or the plan holds a placeholder for it: a name where
the same plan moves the package, and a member the update brings, read as absent
and are added all the same. The review made before a plan exists asks only that
the package is managed: which version a use may stand at is the plan's to say,
and the plan's seal asks.

**Types, classes and operators.** Before the update runs, the pin is compared as
sealed. The sealed manifest the rehearsal read after the update must list the
member, so a standing object the update takes out of its package is refused at
plan. Once the database holds the version the update goes to, the pin's digest
and provider version are not compared; its schema, name, OID, kind and package
are. An operator is named by schema and symbol, so the OID a pin holds is that of
the overload an exclusion constraint uses (`pg_constraint.conexclop`, any
constraint of the database), one pin for each, and the oldest overload's only
when none is used. Read again, the symbol must still have that OID among its
overloads, and every overload must still be one package's: an overload nothing
uses may be dropped or added. Holding the oldest overload alone refused a valid
update that dropped it (measured on 16.15 and 18.6). Which overloads are used is
asked when the plan is sealed, not by the review before it nor by any read an
apply repeats: that query grows with the database's constraints, and a pin read again is compared by the
overloads alone. A class or operator read again must also still be one a plan would admit,
since its pin holds less than admission asks: an update script can take one
overload of an operator, or a class's family, out of the package and leave the
pin matching (measured on 16.15 and 18.6). Such a plan is made, because the use
stands, and its apply is refused after the statement and rolled back.

An update can take a used overload in one shape (measured on 16.15 and 18.6).
The engine refuses `DROP OPERATOR` while the operator is in the family of an
index's class, and `CASCADE` takes the index, which the update's dependency
check refuses. One that is a loose member of a family of the engine's own drops
without `CASCADE` and leaves the constraint pointing at nothing. A plain apply
then fails on its own read of the catalog and rolls back. A staged apply reads
that only after the statement has committed: holding the oldest overload let it
commit the broken constraint, and the used OID refuses it before the commit.

**Beside a move.** An update and a move in one plan (DEC-2447.11) prove a
standing type where the plan leaves it: the manifest after the change lists it in
the destination. An index key on a class of the package is read as the move reads
it (DEC-2447.14): the recorded key is spelled in the destination before the seal,
so its pin is a placeholder, proved by that manifest and not compared before the
statements. A placeholder of a package this plan updates is read once the package
stands at the version and in the schema the pin names, which is after both
statements: it has no digest, and is held to what a plan would admit and to the
package at that version. Without this a class whose operator family the update
took out was applied (measured on 16.15 and 18.6). A type keeps the pin read in
the old schema and is held through that one. The update runs before the move, and
the checks run between them (see **Pinned routines**). Measured with `hstore` 1.7
to 1.8 moved, beside a column and a GIN index, and with the package installed by
a role short of a superuser, on 16.15 and 18.6; a standing operator in that
position was not measured. Such a plan is two logical changes, so `--staged`
refuses it.

**Pinned routines.** A routine is identified by its OID, never by how it prints.
The change pin seals the OID of every routine the package held when the plan was
made. While the database does not hold the new version, every pin is held as
sealed, which also shows those OIDs still are what they were. Once it does:

- a routine that is a member of the package now **and** is listed in the sealed
  manifest after the change is left out of the comparison, changed or added. The
  live member and the manifest's are compared part by part, as
  `pg_identify_object_as_address` names both;
- between an update and a move of one plan the members are not yet named as the
  manifest names them, and membership alone leaves them out. The checks after the
  move hold them to the manifest, and so does the move's own check of the whole
  package;
- a pinned routine whose OID the package held and no routine has may be absent.
  Only the pinned routines the package held are asked about, and nothing is when
  there are none;
- every other routine is held as before. A failed read is an error.

In both of the first two, a pinned routine is left out only if the package held
it when the plan was made. An update can rename a routine of no package and take
it in under the address the rehearsal's new member has; left out by what it is
afterwards alone, that apply committed (measured on 16.15 and 18.6). A routine
the update really adds has no pin.

This is DEC-2448.11's idea for an update, and a drop of a package releases by the
same sealed OIDs.

Measured on 16.15 and 18.6: an update keeps the OID of a function, procedure or
aggregate it replaces with `CREATE OR REPLACE`, of one it renames, and of one
whose argument type it renames or alters; `SET SCHEMA` keeps every OID; a
routine dropped and made again gets a new one, which reads as the old one gone
and a member arrived.

Rejected:

- **Matching printed signatures.** Two routines print alike (`ext."a.b"()` and
  `"ext.a".b()`), so an update that took the unrelated one was applied. Between
  an update and a move a printed signature has to be translated, and a type of a
  prerequisite that stays in the destination was translated with the rest, so a
  valid plan was refused.
- **Reading the membership at apply, before the update.** A `--staged --resume`
  after the update committed can no longer read it, and the removed member would
  stay refused with nothing to put back.

**Reviewed routines** (DEC-2181.2) are compared as before. No plan that updates a
package was found to reach a review: a conversion beside an update is the
resolver's refusal, and a base type's input function is not one a review admits.

**Names across schemas.** The engine writes a member's schema two ways: bare as a
part of its own, and in front of a rendered type name, where it is quoted if it
is a keyword. A type is proved by its parsed parts, not by its spelling. Where a
move's manifest is translated to predict a collision, that goes by each member's
class, never by what a part says, since a routine may be named as a schema is.
The release of pinned routines translates nothing. Measured on 16.15 and 18.6: the translation, there and back, agrees with
the engine's names for every relocatable package the images ship.

**Limits.**

- What an update made of a member is not compared afterwards: for a routine, a
  type, a class or an operator, only that it is the member the rehearsal listed.
  A change by its owner after the update statement, before the commit or between
  staged steps, is not seen. Comparing it needs the plan to seal which members
  the update changes and what they become, which is a format change and was not
  taken.
- A member the update detaches from its package without dropping it stays
  strictly compared, so such a plan is refused after the statements.
- A pin held as a placeholder, for an update beside a move, holds no OID: which
  overload of an operator a standing constraint uses is not compared there.
- A package's own domain or composite records no package in its pin, so it is
  compared exactly. Whether an update changes one is unmeasured.
- A use is added when a change of the plan names it. A new partition under a
  standing partitioned index gets an index that no change names.
- A move **alone** of a package whose members are pinned is still refused after
  the statement: a pin's digest holds the routine's schema, and a move releases
  nothing (DEC-319.1; measured on 16.15 and 18.6).

A change pin and a drop pin each seal one new field, the package's routine OIDs.
The plan format number does not move before the first release (DEC-2412.2); the
format fingerprint tells an earlier build's plan apart.

<a id="dec-2563-11"></a>

**DEC-2563.11. A check that calls a routine the plan rebuilds is put back and validated in the same transaction (PostgreSQL).**

#2563 slice 3. A table or domain check calling a declared routine that a plan
drops and recreates used to refuse the plan (a domain check) or be put back by
the weave without saying what that costs (a table check). A domain check is now
a dependent the weave holds by name (`Holds::DomainCheck`): it is loosened off
by an `AlterDomain` before the drop and tightened back after the create, so the
existing vet-then-validate of DEC-1635.8 checks the stored rows against the new
routine. The saved plan's step check replays the pair from the pinned sealed
definition. Two checks of one domain are taken off and put back in turn, each
half starting where the one before left the domain. A plan that renames the
domain while it puts back a check the declarations keep is refused, with two
plans as the
way through: the rename's statement would carry a definition that is not the
one standing between the halves, and three places (the weave, the saved plan's
step check, apply's vet) each compute that definition on their own. One replay
of the domain per step is #3390, which lifts the refusal. A table check is
put back with a single `ADD CONSTRAINT … CHECK`;
the plan's cost estimate already states its `ACCESS EXCLUSIVE` lock and its
rows read (estimated, or never analysed). Both carry the `constraint` risk.

The validation holds the check's lock for the whole scan: on a large table,
reads and writes wait for it. The plan says so beside each put-back check and
names the one way to keep the lock brief, the routine's `revalidate: skip`
(DEC-2563.13), after which a person runs `VALIDATE`, which blocks neither.
Whether a table is large enough for that is the user's call, made in the
declaration and recorded by git; the default stays atomic. A failure leaves
nothing applied; the live test
`a_rebuilt_function_that_rejects_a_stored_row_fails_at_validation_and_rolls_back`
measures that.

*Why not `NOT VALID` then `VALIDATE` inside the transaction.* The `ADD`'s lock
is held to the commit, so splitting buys nothing (DEC-1638.1).

*Why not in a staged plan.* PostgreSQL module rebuilds refuse staged planning
(ADR-0009 §3), so no staged plan rebuilds a routine and puts a check back. The
staged form proposed on #2563 has no plan to run in.

*Why not validate after the commit.* A transactional apply that commits the
rebuild and then runs `VALIDATE` on its own would have a third outcome,
committed but not validated. A user who chose a transactional apply relies on
all or nothing, and a nonzero exit after a commit reads as a rollback; the
maintainer judged that unacceptable as a default. The brief lock stays an
explicit choice.

*Open.* `revalidate: skip` stays in the declaration and applies to every later
rebuild of the routine, not only the one it was written for (#3382).

<a id="dec-2563-12"></a>

**DEC-2563.12. A standing `NOT VALID` table check is carried with its remedy (PostgreSQL).**

It used to be an unrepresentable fact: `plan --db` refused the whole managed
set and `verify` reported drift. A check holds for every new row whether or not
it is validated, so the model's expression is still true of the table; what
`NOT VALID` adds is a fact about the rows already there, which DECISIONS 251
carries. It is now read as its expression, equal to its declaration, with a
warning that names `ALTER TABLE … VALIDATE CONSTRAINT` as the remedy, as
DEC-1635.8 does for a domain check. `NOT VALID` foreign keys stay refused.

The remedy is SQL a person copies, and it is printed in a message, so it must
run as printed and print inertly. A name with a character a message would
escape is spelled as a Unicode-escaped identifier, `U&"…"`, in both remedies.
Display escaping would not do: `\n` inside `"…"` is two characters of another
name. Measured on PostgreSQL 18.6, the `U&` spelling names the same constraint
under either `standard_conforming_strings` setting.

*Why not refuse.* `revalidate: skip` (DEC-2563.13) leaves exactly this state on
purpose, and refusing it would make the next plan unusable.

<a id="dec-2563-13"></a>

**DEC-2563.13. `revalidate: skip` with a reason leaves a put-back check `NOT VALID`.**

A routine declaration may say `revalidate: {skip: <reason>}`. The checks the
plan puts back around that routine's rebuild are added `NOT VALID` (a table
check) or tightened without a `VALIDATE` (a domain check); they read no rows,
and the cost estimate says so. The plan prints the reason beside each check.
A check that calls several routines the plan rebuilds is left `NOT VALID` only
when every one of them says `revalidate: skip`; one that does not is a routine
whose change the stored rows have not been checked against. Only functions and
procedures answer: a view the plan rebuilds under such a function cannot carry
the key, so it does not overrule it. A check added `NOT VALID` also gets no row
count before apply, since the rows it would count are the ones the skip leaves
unjudged. Nor does a check over a routine an earlier step rebuilds: the count
would run the routine still installed, and a row an earlier skip left can fail
that one and pass the new. Its rows are judged when the check is added. The
planner seals such a check as `strategy.revalidate: rebuilt`, from the
dependency evidence it has, whether the weave puts it back or the differ adds
it edited; a `skip` never reaches the differ's step, whose edited predicate is
a new judgement; matching routine names in the check's text was
rejected, since a quoted name or a string literal fools it either way.
The reason is required and non-empty; the key is refused on a view or a
trigger; `fmt` writes it back. A forced `pull` does not: it replaces the
declarations with what the catalog holds (DEC-1790.1), and the catalog has no
source for the key, so it is lost there as any declaration-only key is, and
the next rebuild validates its checks again (#3397). It is an annotation, held beside the module and
not in it, so the module still equals the catalog's. The saved plan seals it
as `strategy.revalidate: skip` on the change, which is what apply emits from;
the reason is a report remark and, like every remark, is not sealed. The plan
format number does not move before the first release (DEC-2412.2), and
the format fingerprint tells an earlier build's plan apart.

*Why not a plan flag.* The answer belongs to the routine and stays true across
plans, like `public_execute:`; git records who gave it.

<a id="dec-2878-4"></a>

**DEC-2878.4. A whole-schema question that has no shared answer is asked by an exhaustive destructure of `Schema` (#2878).**

A census on `8994baf08` found twenty-three functions whose question is about every object (all of them, or all with a property any kind may have: a schema name, an identity, managed membership, a comparison) and that name several of `Schema`'s maps by hand. A kind added to `Schema` compiled in each and was left out, or was given a default nobody had chosen. DEC-2878.1 meant to turn each into a per-kind answer. A per-kind answer pays where several functions ask one question and the answer can be written once, as `Declaration::identity` does (DEC-2878.3); here most questions are asked by one function, so the per-kind answer would have been a trait with one implementation per kind for one caller, and a second list in step with `schema_kinds!`.

What forces the decision is the same in both: a new kind does not compile at the site until the site says what it does with it. So each such function begins with `let Schema { tables, types, .. } = schema;` naming **every** field, with no `..`. A kind the function uses is bound and used, or, where the function mutates the schema or hands it whole to another call, named `kind: _` with `// used below`; a kind it does not use is `kind: _` with a one-line reason: why the kind has no answer there (it holds no identity, lives in no schema, is refused by the engine), or that it is not asked there today. The reason is the record of the decision; a bare `_` with none is not one.

The rule for a new top-level kind: add it to `Schema` and to `schema_kinds!`, then answer every destructure the compiler lists, and read the list of the sites that do not fail (`declaration_file::Files` and the walks of DEC-2878.1) as before. The destructures are the sites of the census's class "remembered"; the sites that ask about one facet (names claimed, SQL expressions, type references) or about particular kinds by nature (grants, one relation between kinds) are not converted: a kind without the facet has no answer to give, and a kind with it is a facet's question, which DEC-2878.2 leaves where it is. The identity family and the schema-name family keep the typed per-kind answer the maintainer decided on 2026-12-04, in the PRs after this one.

Behaviour is unchanged: the change moves no saved byte, message or order. Where writing a reason showed a kind a site should answer for and does not, the site keeps what it did, its reason says it is not asked there today, and whether it should be is a separate issue. The throwaway-kind count (`cargo check` with one added field, per crate in dependency order) is recorded per PR: the measure is the number of errors a new kind produces, and it only grows.

<a id="dec-2563-14"></a>

**DEC-2563.14. SQL Server puts a CHECK or DEFAULT back around a function the plan changes, validated in the same transaction.**

Measured on SQL Server 2025 (17.0.4075.5), one table per holder: a CHECK, a
DEFAULT or a computed column that calls a function blocks `ALTER FUNCTION`,
`CREATE OR ALTER FUNCTION` and `DROP FUNCTION` with 3729, whether or not the
function is schema-bound; `sys.sql_expression_dependencies` holds the
constraint's edge with `is_schema_bound_reference = 1`. So nothing goes stale
silently there, but a plan that changed such a function failed at apply.

The SQL Server read of DEC-2455.1 now covers CHECK constraints as well as
DEFAULTs, and every function the plan changes in place as well as those it
drops: an in-place `CREATE OR ALTER` is blocked as a drop is, and the shared
weave already takes an `AlterModule` as a drop and a create in one step. The
weave takes each holder off before the change and puts it back after, as it
does on PostgreSQL. A CHECK goes back with a plain `ADD CONSTRAINT ... CHECK`,
whose default `WITH CHECK` validates the stored rows against the new function
inside the plan's transaction: a row the new function rejects fails the apply
(547) and rolls back the whole plan, function change included.

Measured on the same server, that `ADD` takes Sch-M on the table and holds it
to the end of the transaction, and another session's `SELECT` waits for it.
The cost estimate now states that for every added check on an existing
SQL Server table, with the table's row count. As on PostgreSQL, the planner
seals a check put back after a changed function as `strategy.revalidate:
rebuilt`, and preflight does not count its rows with the old function.

`revalidate: skip` is refused by name on SQL Server (and SQLite): these plans
have no way to put a check back unvalidated, so the key would be read and
then ignored. A dialect says whether it has one
(`puts_checks_back_unvalidated`); only where it does is the put-back line,
which offers the key or shows its reason, added to the step. The refusal is a
question about the declarations being planned, asked with the other engine
refusals (`validate`, `plan`, `plan --db`, and the candidate of `plan
test`); a past revision that carries the key (a baseline, a pin `plan test`
replays) is still read, since it cannot be edited and the key changes
nothing there. That holds through the replay's own bootstrap and hops, which
plan the pin through the ordinary services: `plan test` marks what it
assembled as replayed, and those services ask it only the past revision's
rules. On such an engine the weave seals a check put back around a skipping
routine as `rebuilt`, never `skip`: the engine validates the `ADD` whatever
the pin says, and the sealed plan records what runs.

A holder the project does not declare cannot be taken off and put back, so
the change is refused. The reason states what the plan does to the function.
A dialect says whether it changes a module of a kind in place
(`alters_modules_in_place`; SQL Server does, for every kind). On such an
engine the refusal says that the function cannot be changed, or cannot be
dropped, while the holder depends on it. An engine that drops and creates
the module (PostgreSQL, a SQLite view) keeps the rebuild's reason.

*Why not `WITH NOCHECK` and `WITH CHECK CHECK CONSTRAINT`.* In one
transaction the Sch-M lock is held to the commit either way, so the two
statements would shorten nothing (the same reasoning as DEC-2563.11 on
PostgreSQL), and a constraint left not trusted is one `pull` cannot represent
today. *Not here:* computed columns stay refused (#1421, #2892), and which
functions a CHECK or DEFAULT may call at all (the counterpart of tier 1
through `SCHEMABINDING`) is later work.

<a id="dec-3502-1"></a>

**DEC-3502.1. pbps does not ask who owns a row-security table; the engine refuses the statement (#3502).**

Under DEC-3443.1. Planning and apply read `pg_has_role(current_user, relowner,
'USAGE')` for every table whose policies or row-security flags change.
`CREATE`, `ALTER` and `DROP POLICY` and `ALTER TABLE ... ROW LEVEL SECURITY` ask
for ownership themselves (`42501`, `must be owner of table t`), and these
changes are transactional only (DEC-1173.3), so the refusal rolls the whole
plan back. The read and `pbps_pg::ownership` are removed.

What stays: a row-security operation on a table the plan does not track is
refused, which is identity and not privilege, and policy recipients must exist.
The removed read also named a standing table that was gone; the baseline check
reports that before it, and the engine after it.

Pinned by `a_row_security_change_on_a_table_the_deployer_does_not_own_is_refused_at_apply`
(`flow_pg`).

<a id="dec-3502-2"></a>

**DEC-3502.2. pbps does not ask what the role may do to an extension (#3502).**

Under DEC-3443.1. Removed: the role's ownership of a package before its drop,
update or move; its ownership of every member and its `CREATE` on the
destination before a move; superuser and database `CREATE` before a create or an
update. The engine asks each of these at the statement and names what is
missing.

Kept, because none is a right of the role: the package is installed (or not yet,
for a create), the version is listed, the engine has an update path, a fixed
control schema, prerequisites, relocatability and a schema that exists.

The cost: the refusal comes at `apply`, after the plan and its rehearsal, and
not before a plan exists. A transactional apply leaves the database as it was
and one `failed` ledger entry. A staged apply can carry an extension drop in a
step of its own (`a_staged_apply_vets_and_confirms_the_drop_in_its_own_transaction`):
there only the refused step rolls back, and the steps committed before it stay,
as DEC-3443.1 says of every staged refusal.

Pinned by `a_drop_of_an_extension_the_deployer_does_not_own_is_refused_by_the_engine_at_apply`
(`flow_pg`) and `the_drop_check_asks_whether_it_is_installed_and_not_who_owns_it`,
with its update and move twins (`pbps-pg`).

<a id="dec-3502-3"></a>

**DEC-3502.3. pbps does not ask for `USAGE` on a type or its schema (#3502).**

Under DEC-3443.1. The reads of referenced types, operator classes and operators,
and the guard `bootstrap` writes, refused a role without `USAGE`. So an account
short of it on one type could plan nothing, a change that names no such type
included. Those terms are removed. A statement that needs a right the role lacks
fails with the engine's `permission denied for schema` or `for type`. Which
statement needs which right is the engine's to say, and this entry does not
restate it; the measurements are on #3502. `deploy_rights3502` pins a column of
the type and a CHECK that casts to it, each refused without the schema's right
and without the type's, and applied once it is granted. What stands after a
refusal is DEC-3443.1's.

An expression that names the type is bound before its statement. There the
engine's `42501` leaves the plan's probes unrun, as any binding that waits does,
and refuses at the statement, so nothing passes unjudged. That refusal keeps the
engine's sentence, which names the schema or type, as the source of the tool's
own (`Unvetted`): the screen shows both, and the ledger redacts the server's
(DECISIONS 455). Other binding failures carry their code alone.

Pinned by `a_deployer_without_usage_is_refused_only_by_a_statement_that_names_the_type`
(`flow_pg`) and `a_denied_binding_keeps_the_engines_sentence_as_a_frame_of_its_own`
(`pbps-pg`).

<a id="dec-3502-6"></a>

**DEC-3502.6. SQLite is not asked whether it can be written; its refusal is named where it happens (#3502).**

Under DEC-3443.1. The pre-flight probed by creating a table and rolling it back,
so that a write-protected directory was not reported as `attempt to write a
readonly database`. Measured, the probe never got there: the lock is taken
before the pre-flight, and in such a directory the lock row's write failed first
with exactly that message, or the connection did for a write-ahead database.

The probe is removed, and nothing is predicted in its place. `name_failure`
(`pbps-db`) names a cause only where SQLite's own source states one for the
code: 1544, a journal that could not be made because its directory is not
writable, and 1032, a database file no longer where it was opened. Every error
keeps the engine's words and code under pbps's frame, so a caller reads the code
without parsing a message, and a redacted record (DECISIONS 455) opens with its
note and keeps the frame whole. For every other code the frame gives the code
and the database path, plain `SQLITE_READONLY` (8) included: what made a
database read-only, or raised an I/O error, is not told by it. It is applied
where the first write and the first read happen: the lock (ledger creation, the
lock's row, the commit) and the connection.

Measured on the bundled SQLite 3.54.1. In a write-protected directory: 1544 at
the write under a rollback journal, and at the first read of a write-ahead
database with no `-wal` or `-shm`; with those held by another connection, the
read and the write succeed; with an empty journal left beside the file, 2570 at
the write. A write-protected file: 8, though pbps refuses it at the open first.
A file renamed, deleted or replaced after the open: 1032.

Limit: SQLite looks for a moved file only under a rollback journal. A
write-ahead database renamed after the open is written without an error.

Pinned by `only_a_code_that_states_its_cause_is_reworded` and
`a_write_ahead_database_in_a_write_protected_directory_is_named_at_the_open`
(`pbps-db`); `a_write_protected_directory_is_named_by_the_lock_and_nothing_is_written`,
`a_database_moved_after_it_was_opened_is_named_by_the_lock` and
`a_leftover_journal_in_a_write_protected_directory_stays_the_engines_io_error`
(`pbps-sqlite`); and `an_apply_in_a_write_protected_directory_is_named_by_the_step_that_meets_it`
(`flow_sqlite`).

<a id="dec-3442-1"></a>

**DEC-3442.1. PostgreSQL's pre-flight asks the engine about a value, on an empty copy filled under `READ ONLY` (#3442).**

Accepted by the maintainer; the implementation follows in later PRs. The design,
its measurements and the alternatives are
[ADR-0021](../ADR-0021-engine-judged-preflight.md).

Whether a stored value converts is the engine's to say. An empty temporary table
is created with the types the plan's change leads to, and only then are the rows
poured in, under `READ ONLY`, in a transaction that is always rolled back.

- **The shape first, then the rows.** DDL needs `READ WRITE`, and a rollback does
  not undo `nextval`. Altering a copy that already held rows would bring back
  what decision 537 closed. Nor is the plan's `ALTER` run on the empty table: it
  evaluates constant expressions and domain defaults with no row present, where
  `CREATE TABLE AS … WITH NO DATA` evaluates nothing.
- **The pour judges conversions; the shared counts judge the rest.** A unique key
  or a foreign key built on the copy gives the same answer as `count_probes` and
  costs five to eleven times as much.
- **Only what must be whole is bounded.** A question each row answers for itself
  is poured in batches that are dropped one by one, so a large table keeps its
  check. A unique key and a converted referenced key compare rows with each
  other, and are poured whole.

Nothing is copied where no earlier step touches what the question reads, nor at
`plan --db`.

<a id="dec-3442-2"></a>

**DEC-3442.2. Two counts stay beside the pour, and the pour waits for the approval (#3442).**

The pour answers whether the engine refuses a value (DEC-3442.1). Two questions
it would answer worse keep their counts:

- **`inet -> cidr`** clears host bits without an error, so every row would go
  into the copy and the pour would see nothing. It is not poured, an array's
  elements and a domain's base change included, and the rows it changes are
  still counted by the one comparison of DEC-1634.1: `(v) <> (v)::cidr::inet`.
- **An enum's removed labels** stay an exact count. It names the labels and the
  rows, where a pour could only say that one value was refused (SQLSTATE 22P02).
  The count is exact without a rule about the type: a label is in the
  replacement or it is not.

A conversion that cannot refuse a value is not poured either, so a pour never
copies a table for nothing. Without an expression, a retype is poured only when
`types::cannot_become` has a question for the pair or cannot read it; a
widening such as `integer -> bigint` has no probe, as before. A domain rebuild
is poured when its replacement has a check or `NOT NULL`, or when its base
change can refuse a value.

A pour runs the deployer's casts and a domain's checks, so it runs only once the
plan is approved, as a recorded conversion's expression does (DEC-2563.2).
`plan --db` makes no copy. It runs apply's probes only for a type rebuild that
asks something of its rows (DEC-3442.6), and there it says how many questions
apply will ask. An ordinary retype was never probed by the plan: apply pours it
without a word from the plan, and `explain` lists each conversion it will ask. In JSON
that notice, like the probes' other notices, is a finding in the envelope, not a
line before it. A narrowed domain whose stored rows do not fit is refused by
apply's pre-flight, before anything runs, instead of by the plan (DEC-1635.9
counted it at plan time). `explain` lists each conversion beside the counts and
says that it is converted on a copy, not counted.


<a id="dec-3442-3"></a>

**DEC-3442.3. A pour that would fire an event trigger is not asked, and a count found before a stop still refuses (#3442).**

The copy is made by DDL, `CREATE TEMP TABLE … AS` and, for a rebuilt domain,
`CREATE DOMAIN`, before the batch turns read-only (DEC-3442.1). An event
trigger on that DDL runs as the deployer, and the rollback does not undo all it
can do: a sequence it advances stays advanced, and a write through another
connection stays written. Pre-flight changes nothing, so a pour is not asked
where an enabled trigger on `ddl_command_start` or `ddl_command_end` would fire
on a command it runs: `CREATE TABLE AS` for every copy, `CREATE DOMAIN` as
well for a rebuilt domain's, `ALTER TABLE` for a copy given a default, and
`CREATE INDEX` for one indexed on its key (DEC-3442.12). The batches query says so in place of the bounds, before any of
that DDL runs, as it does for row security (DEC-1172.3), and the question is
unchecked: the engine decides it at apply. The test is conservative: a trigger
enabled only for replicas counts too. A disabled trigger, or one on commands
the pour does not run (`CREATE DOMAIN`, for a column's copy), does not stop it.

A batch can stop with no answer about the data, on a timeout or an error that
is not a value the change refuses, after earlier batches counted rows that
break the change. Those rows still break it, so their counts are kept and the
plan is refused by them, where an unchecked answer would let apply run into
the same rows. The counts are of the rows read before the stop: a lower bound.

<a id="dec-3570-1"></a>

**DEC-3570.1. A pre-flight probe answers in one type, and one function words it for every surface (#3570).**
Before the pour, every probe answered with a number of rows, and apply and
`plan --db` each said it their own way. The pour added a refusal that carries
only a SQLSTATE, a question left to apply, and a count read before a stop that
is only a lower bound (DEC-3442.3). #3568's review rounds found nine findings
of one class: a surface that worded one of these answers as if it were a plain
row count.

`pbps_db::ProbeAnswer` holds every answer: `Counted { totals, complete }`,
`Refused { sqlstate }`, `Unchecked { reason }` and `AtApply`. A pour
(`Conn::pour`) and a counting probe both produce it, and
`deploy::execution::word` turns it into what is said. Apply and `plan --db`,
text and JSON, all go through that function. A count read before a stop says
"at least N"; a complete one stays a plain number; a refusal names its
SQLSTATE and never the server's text (DECISIONS 455); an incomplete count of
nothing is unchecked, never passed. An answer added later, such as the counts
#3442 PR 3 asks of a replayed copy, is worded once there. `explain` describes
the kinds of answer before any is given, so it shows none. The change is
wording only: no plan is admitted or refused differently.

<a id="dec-3442-5"></a>

**DEC-3442.5. Only a constant literal is a default the copy can repeat (#3442).**
ADR-0021 leaves a question unchecked where it reads a column whose default is
not certified `IMMUTABLE`. Certifying a default expression needs a binding of
its own (the recorded-conversion certification binds a conversion, not a
default), the checks on a literal's input function (DEC-2378.1) and the
volatility of every function, operator and cast it reaches. That is 80 to 100
lines for defaults that call an immutable function, which are rare. So the
replay reuses the constant-literal rule the other probes already use: a
literal, with its cast, is certain; every other expression is unchecked.

No later step of #3442 certifies default expressions. The certification of a
recorded conversion binds a conversion, not a default, and trusts a user
routine's `IMMUTABLE` label, which DEC-3442.10 does not; done by DEC-3442.10's
rules it would certify only calls of built-in routines on literals, which are
rarer still.

<a id="dec-3442-4"></a>

**DEC-3442.4. What a check reads is asked at apply; without the answer, only a count the plan cannot change is kept (#3442).**
The columns a check reads are the engine's answer on an empty shape
(ADR-0021), and making a shape is DDL. So only an approved plan asks, in a
transaction of its own that is rolled back before any pour. `explain`, and
`plan --db` where it runs probes (DEC-3442.6), name a check that waits for the
answer beside the other questions left to apply (`Preflight::at_apply`).

The answer may not come: `plan --db` does not ask, and the ask can fail on an
event trigger on the shape's DDL (DEC-3442.3), a missing right, or an
expression that does not bind on the shape. The count over the stored table is
still right unless the plan retypes a column of the table, hands one of its
names on, moves a partition of it, renames a label of an enum, or rebuilds a
type. In those
cases the check waits for apply, or is unchecked with the engine's reason
where the ask failed; in every other it is counted as written. Giving that
count up would refuse nothing less and report less.

With the answer, two readings stay unchecked by name. A copy does not hold the
whole row or a system column as the plan leaves them. And it holds the labels
an enum has today, so after a step that renames a label a count over it could
refuse a check the engine takes, and pass one it refuses.

Rows the plan writes are not replayed: a check beside them keeps the answer it
had before.

<a id="dec-3442-6"></a>

**DEC-3442.6. `plan --db` runs the probes where the dialect says a type rebuild asks something (#3442).**
It ran apply's probes for a rebuild that removes enum labels or changes a
domain's base (DEC-1635.7). A domain rebuilt over the same base, for a new
collation say, also asks its rows about the replacement's check and `NOT
NULL`, and apply asked them with no word from the plan. The gate is now
`Preflight::rebuild_asks`: a removed label or a changed base as before, or
any probe or unchecked question of a rebuild's retype. So what is poured stays
one rule, in the dialect.

Such a plan now runs all of apply's probes at `plan --db`, so stored data or a
recorded conversion that apply would refuse before its first statement is
refused there, with no plan written. A retype that rebuilds nothing, and a
rebuild that asks nothing, are planned as before.

Pinned by `a_same_base_domain_rebuild_with_a_check_or_not_null_asks_something`,
`a_rebuild_that_changes_labels_or_the_base_asks_as_before`,
`what_a_rebuild_asks_does_not_depend_on_what_only_apply_knows` (`pbps-pg`),
`postgres_probes_only_where_the_dialect_says_a_rebuild_asks` (`pbps-cli`) and
`plan_against_the_database_counts_the_stored_data_beside_a_same_base_domain_rebuild`
(`flow_pg`).

<a id="dec-3442-7"></a>

**DEC-3442.7. The binding a copy evaluates is judged where it is read (#3442).**
Apply's vet binds a new check over the stored table (DEC-2563.4). A copy binds
it over the types the earlier steps leave, and there the same text can call
another routine: after `integer` to `bigint`, `app.valid(v)` is the `bigint`
overload (measured on 16 and 18). So the read-set ask also judges the routines
of the binding it makes, with apply's admission and in the same transaction.
One that is not admitted, or cannot be judged, leaves the check unchecked by
name. Nothing evaluates it, neither over a copy nor over the stored rows, and it
is not a refusal: the statement's own vet still decides that. A generated column
is computed in a copy only where the same ask of it passed.

A rebuilt domain's checks need no second judgement, since the replacement binds
them as apply's vet of the domain does. That vet's result now holds: a domain a
retype rebuilds that is refused or cannot be bound leaves every probe of the
plan unrun, as other expressions do.

<a id="dec-3442-8"></a>

**DEC-3442.8. A check is left where it reaches past its columns into what an earlier step replaces (#3442).**
`conkey` names the columns a check reads, not what else it meets. A copy, like
the stored table, holds the types and labels as they are before the plan: a
rebuilt type's replacement is another type than the one `NULL::app.state` names,
and `enum_first(NULL::app.e)` still gives the old label. So the ask also reads
what the binding names, from both places, since neither is complete
(measured on 16 and 18): `pg_depend` has the target of a `reg*` constant, which
the tree holds only as a value, and the tree has the type of an array
constructor, which `pg_depend` does not record. The types are followed through
arrays, domains, ranges and composite fields. A check is unchecked by name where
it names a type an earlier step rebuilds, or where an enum it reaches has a label
renamed. A check can name a rebuilt type on a table that holds no column of it,
so after any rebuild every check's read set is asked, and a check without one
waits (DEC-3442.4, #3581). What it runs is DEC-3442.10's. A generated column is computed in a copy
under the same rules.

Left: `pg_typeof(column)::text` compared with a string names no type, so after a
rebuild the copy answers with the replacement's name; and a copy's enum lacks a
value an earlier step adds, which `enum_last(NULL::app.e)` would show.

<a id="dec-3442-9"></a>

**DEC-3442.9. A check is counted only where it binds on the count's path as on the plan's (#3442).**
The plan's statement binds a `CHECK` or a generated expression on its table's
schema, and the ask binds it there. The count runs the same text on the empty
path, so an unqualified name can reach other code: with an `app.lower(varchar)`,
`lower(v)` over a column converted to `varchar` calls it in the statement and
the built-in `lower(text)` in the count. So the ask binds the expression a second
time on the empty path and compares the two stored trees. Where they differ, or
the second binding fails, the question is unchecked, also where the stored count
would otherwise stand (DEC-3442.4). The path the probes run on is not changed.

Identical statements give identical tree text on 16 and 18. On 16 the tree holds
positions in the statement's text, so the second constraint's name has the length
of the first; a longer one makes every pair differ.

Only an expression that is asked is compared. A check no earlier step reaches is
counted over the stored rows as before.

<a id="dec-3442-10"></a>

**DEC-3442.10. A check is replayed only where the row alone decides its answer (#3442).**
A count over a copy, or of the stored rows after a step, runs somewhere else than
the plan's statement: `READ ONLY`, `REPEATABLE READ`, another transaction, the
labels and types of before. `current_setting('transaction_read_only') = 'off'`
is true in the statement and false in the count.

So a check is impure where the judge finds a routine that is not built in (a
function, an operator's, a cast's, or a row comparison's through its operator
family), one that is not immutable, or a domain coercion, whose checks
PostgreSQL does not look into. The judge does not see
type input and output functions, so where it finds nothing the engine is asked:
the ask adds the expression to the shape as a stored generated column, which
takes only what is immutable. Any failure means impure. Where an event trigger
would see that, a `table_rewrite` one included, nothing is asked.

A user routine's `IMMUTABLE` label is never trusted by this rule. PostgreSQL
folds an immutable call with constant arguments while it plans the generated
column, in a transaction that can write: a function declared `IMMUTABLE` that
calls `nextval` kept its number after the rollback (measured). So the engine is
not asked of a check that calls one, and nothing else certifies it.

An impure check gets the count made before there was a replay: the stored rows,
unless the plan retypes a column of the table or hands one of its names on, where
it is unchecked by name. A renamed label or a moving partition tree leaves it
counted, although DEC-3442.4 waits there for a check it has no read set of. The
two reasons DEC-3442.4 and DEC-3442.8 give by name still come first. A generated column a copy would compute is unknown where the
judge finds it impure, a user routine included: the engine holds its expression
immutable only by that routine's label.

This replaces the guess from what a check runs: a user routine or a domain was
left only while an enum changed, and nothing else was. An extension's operator,
such as `citext`'s, is a routine that is not built in.

<a id="dec-3442-11"></a>

**DEC-3442.11. A key is counted over a copy only where its values change, and that copy is bounded (#3442).**
A unique key, a primary key and a unique index over columns compare stored
values and bind nothing. Where no earlier step changes what the key reads, the
count stays the one it was. Where a step retypes or rebuilds one of its
columns, or adds it, the values are poured into a copy as the step leaves them
(ADR-0021) and counted there, so no SQL predicts a conversion. Where a
partition moves and the values do not change, the relations the tree holds at
that step are read. Where both happen, the key is unchecked by name: one copy
would have to convert each relation's own columns, and a projection of the
stored values can answer wrongly. A filtered index's predicate is a check, and
is held to DEC-3442.7 to .10; an impure one keeps the count it had. A unique
index over an expression stays unchecked (DEC-1169.2). Rows the plan writes are
replayed as DEC-3442.12 says.

Two things are taken on another rule's word. A recorded conversion is certified
by the catalog's volatility, a user routine's `IMMUTABLE` label included, so a
false label can give a wrong key count; DEC-3442.10 governs expressions bound
on a copy, not this. And the count groups by the column's collation and its
type's equality, not by an index's `COLLATE` or operator class, as it did
before there was a copy.

A check and a `NOT NULL` answer row by row and go in batches. A key has to see
every row at once, so its copy is poured whole and bounded by
`max_preflight_copy_mb`, 1,024 by default: the size on disk of the poured
tables first, then, over it, their rows times the width of the stored columns
copied, from the statistics the deployer may read, plus a literal default's
length. A generated column's value is taken to be no wider than what it reads.
Over the bound, or with no statistics, the key is unchecked and the message
names the setting. It bounds an estimate, not the disk.

A value the step itself cannot convert or compute stops the copy, and the key
is unchecked: the engine's `ALTER` leaves no converted rows to compare. The
step's own question, or its statement, is what refuses the plan
(`narrowing_projection_counts_rounding_collisions_without_losing_nulls`).

Pinned by `a_key_no_earlier_step_changes_is_counted_as_before`, `only_a_whole_copy_is_bounded`,
`a_primary_key_over_a_copy_counts_its_nulls_beside_its_duplicates`,
`a_key_after_a_recorded_conversion_is_poured_only_when_certified`,
`a_generated_column_a_key_reads_is_asked`,
`a_filtered_unique_index_is_asked_and_held_to_the_check_rules`,
`a_key_over_a_moving_tree_reads_the_tables_the_tree_holds_at_its_step` (`pbps-pg`), and live by
`a_key_after_a_conversion_is_counted_on_the_converted_values`,
`a_unique_key_over_the_copy_bound_is_unchecked_while_the_conversion_is_judged`,
`a_partitioned_tables_leaves_are_summed_against_the_copy_bound`,
`a_key_copy_under_row_security_or_an_event_trigger_is_unchecked` (`pbps-pg`) and
`a_key_after_a_conversion_is_refused_before_apply_runs_anything_on_both_servers` (`flow_pg`).

<a id="dec-3442-12"></a>

**DEC-3442.12. A question asked after the plan writes rows is counted over what the writes leave (#3442).**
The rows a `data:` step inserts, updates and deletes before a check, a `NOT
NULL` or a key are written to the copy (ADR-0021), in the plan's order, with
each value as the emitter spells it and on the path the plan writes on. A
literal default goes inline, so the engine stores what the plan's statement
would. Deletes alone make no copy: the deleted keys are left out of the stored
read. An insert, or an update of a column the question reads, pours the copy
whole, under the bound of DEC-3442.11.

The question is unchecked, by name, where the copy cannot hold what the plan
will: a value the engine assigns or a default that is no constant literal, a
generated column (the writes compute none, and the stored table holds the old
value), a renamed enum label the plan writes or keys its rows by, a step that changes a read
column's values after the first write, a write the copy refuses, and a check
whose answer may depend on more than the row (DEC-3442.10). A table the plan
creates is not covered.

Where a write finds its row by key, the copy is indexed on the key column, made
before the pour turns read-only. Without it each write reads the whole copy:
1,000 updates of 100,000 rows took 7.3 s for each question, and 52 ms with it.
It is one more command an event trigger may see (DEC-3442.3).

Pinned by `a_written_table_is_asked_what_its_check_reads`,
`a_copy_whose_writes_find_rows_by_key_is_indexed_on_it`,
`an_update_of_an_unread_column_leaves_the_stored_rows_to_count`,
`deletes_alone_are_excluded_from_the_stored_read`,
`a_unique_index_after_an_insert_is_counted_on_the_copy`,
`a_value_changed_after_a_write_is_unchecked`,
`rows_keyed_by_a_relabelled_enum_are_not_found_by_their_key` (`pbps-pg`),
`a_generated_column_held_for_its_function_is_added_behind_a_row_write`
(`pbps-diff`), and live by the tests of `writes3442`, the index's by
`a_keyed_copy_an_event_trigger_would_see_is_unchecked`.

<a id="dec-3442-13"></a>

**DEC-3442.13. A question the plan's row writes reach beyond its copy is unchecked (#3442).**
A copy runs one table's own row statements. Apply's writes change more, and a
question that reads what they changed is unchecked by name, however it is
counted: a check, a key, `NOT NULL`, a foreign key on either side. It is so in
three cases, each asked of the steps before the question:

- **A trigger.** A write, or an action it sets off, reaches a table with a
  trigger, whatever its timing, level or event. Every later question is then
  unchecked, on any table: a trigger's function writes what it likes, and pbps
  parses neither the function nor the trigger. A `BEFORE` row trigger is no
  exception, since its function writes other tables as an `AFTER` one does.
- **A referential action.** An update of a referenced column changes the rows of
  the tables whose keys say `ON UPDATE CASCADE`, `SET NULL` or `SET DEFAULT`,
  and of the tables that reference those, in turn. A stored generated column is
  assigned by no statement and may be referenced, so any change to a row counts
  as a change of each of its generated columns. Delete actions are not read:
  pbps's own delete refuses while any row references the parent.
- **Another relation of the same partition tree.** A row written to a
  partitioned parent lands in a partition, or moves between two, and no copy of
  the partition holds it.

A partition tree, with what the plan attaches or creates under it, is one node
for all three: a partition's own key, a key referencing its parent or one of its
partitions, and a partition's or a parent's trigger all count. A question on a
sibling partition is unchecked too, though nothing may have reached it.

The count of the rows that still reference a deleted row (ADR-0004) is one of
these questions, and reads the tables whose keys reference the deleted one: a
trigger or an action may move a reference away before the delete runs, and a
stored count would then refuse a delete the engine takes. Leaving it to apply
gives up no protection. The delete's own block locks the parent row and refuses
while any row still references it.

Only the count is left. The two refusals asked beside it stay: one of a delete
whose referencing tables the session cannot count in full, where an `ON DELETE
CASCADE` would remove rows unseen (DECISIONS 333, 335), and one of a value the
plan writes that cannot be evaluated. Neither reads a row an earlier write
moves, and a refusal is the conservative answer.

The keys and triggers are the snapshot's, less the ones the plan drops, plus the
keys it adds; the triggers it creates come after its rows. No second read of the
catalog is needed: apply refuses a write that reaches a trigger other than the
recorded one, and any rewrite rule. A table the pull leaves out, and a key
through it, are not seen. All of it is worked out once for a pre-flight, and
only where the plan writes rows.

Pinned by `a_referential_action_of_written_rows_leaves_the_question_unchecked`,
`a_referential_action_of_a_generated_column_leaves_the_question_unchecked`,
`a_referential_action_through_a_partition_tree_leaves_the_question_unchecked`,
`a_row_of_another_relation_of_a_partition_tree_leaves_the_question_unchecked`,
`a_write_that_reaches_a_trigger_leaves_every_later_question_unchecked`,
`a_partition_the_plan_adds_is_part_of_its_tree`,
`a_foreign_key_is_unchecked_where_the_rows_it_references_are`,
`a_delete_is_unchecked_where_an_earlier_write_may_move_its_references`
(`pbps-pg`), and
live by `a_question_a_referential_action_reaches_is_unchecked`,
`a_question_a_generated_columns_action_reaches_is_unchecked`,
`a_question_a_partition_tree_reaches_is_unchecked`,
`a_question_after_a_write_that_fires_a_trigger_is_unchecked` and
`a_delete_whose_reference_a_trigger_removes_is_left_to_apply`.

<a id="dec-3442-14"></a>

**DEC-3442.14. A key is judged by the engine on empty shapes of its two ends, and asked at apply (#3442, #3565).**
Whether the engine allows a foreign key between two columns at all does not
depend on a row: the types need an equality in common (42804), and the
collations must be comparable (42P21). Decision 476 wrote the second as a rule,
"different collations, either nondeterministic". That rule is PostgreSQL 18's. On
16 the engine accepts every pair of the 25 measured and the rule refused 14 of
them, which stopped a valid plan (#3565); and the types were not asked at all.
Measured on 16.16 and 18.6, the empty shapes agree with real tables on all 33
pairs of columns tried, collations and types.

The rule is gone and the engine is asked. Each end of the key is a temporary
empty shape (`CREATE TEMP TABLE … AS SELECT … WITH NO DATA`) of the key's columns
only, named `k0`, `k1`, … in the key's order: a stored column is read off its
table, so its type, length and collation are the engine's; a column the plan adds
or retypes is `CAST(NULL AS <the plan's type>)`, whose collation is the type's own,
as `ALTER … TYPE` leaves it (decision 476). The parent's shape gets the unique
constraint a referenced key needs, which only keeps the engine from answering
42830 first, and then the plan's own `ADD FOREIGN KEY` runs on the child's, with
no actions and no `MATCH`, neither of which changes whether two columns can be a
key. All of it runs in one transaction that is always rolled back, and that is not
read-only: a read-only transaction refuses `CREATE` and `ALTER` even on temporary
tables (25006). The question is a pour with no source, so it takes the same road
as every pour: at `plan --db` it reads "asked at apply", and at apply a refusal
stops the plan before the first statement, with the pair named by the key, never a
stored row (`ProbeAnswer::Rejected`).

**Which failures refuse.** 42804 and 42P21 only. Every other failure is
unchecked, and only its code is kept (DECISIONS 455): no right to create
temporary tables or read a column (42501), a lock or statement timeout, a table
or column that is gone (42P01, 42703), a type the plan has not created yet (42704).
An event trigger on `CREATE TABLE AS` or `ALTER TABLE` would run as the shapes are
made, so the question is unasked and says why; a trigger on any other command
asks nothing of it. A key whose columns are not paired, or a column no step of
the plan and no stored table gives a type, is the same: unchecked with its reason,
never a clean answer.

Each column of the key is the column as the plan leaves it: a stored one read off
its table, one the plan adds, retypes or creates the type the plan gives it, and
one the plan moves onto a type it rebuilds (an enum or a domain rebuild) is
unchecked with its reason, because the shapes cannot spell a type that does not
exist yet. A PostgreSQL column carries no collation of its own in this model
(validation refuses one), so a planned column's collation is its type's.

A key a created table carries is asked the same way, from the columns of its own
`CREATE`. The CLI reports it as a key and never as a copy: `plan --db` counts such
keys apart ("N foreign key(s) are asked of the engine at apply, on empty shapes …;
no row is copied"), and `explain` says in one sentence that they are asked of
empty shapes and that a refused key stops the apply before the first statement,
keeping the copy sentence for plans that convert. Both read one rule, `Pour.shape`. Row security hides nothing here: the shapes hold no row.

Pinned by `the_key_check_agrees_with_the_engine_for_every_collation_pair` (the 25
pairs and eight type pairs, against the engine's own `ADD FOREIGN KEY`),
`the_key_check_reads_renamed_added_created_and_retyped_columns`,
`a_refused_key_changes_nothing_and_an_accepted_one_applies` (#3565's own case on
16, a refusal on 18 that leaves the catalog as it was) and
`a_key_the_shapes_cannot_ask_stays_unchecked` (live, on 16 and 18), and by
`a_key_is_asked_of_empty_shapes_with_the_plans_own_statement`,
`a_column_this_plan_adds_is_typed_by_the_plan_in_the_key_shape` and
`a_key_that_does_not_pair_its_columns_is_unchecked_and_asks_nothing`,
and `a_key_over_a_column_a_rebuild_retypes_is_unchecked_and_asks_nothing` (`pbps-pg`),
live by `a_key_over_a_column_a_domain_rebuild_retypes_is_unchecked_and_the_apply_goes_on`, and
`a_key_check_is_explained_as_a_key_and_not_as_a_copy` and
`a_key_at_apply_is_not_said_to_be_a_copy_of_the_rows` (`pbps-cli`).
