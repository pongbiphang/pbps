# The differ and statement ordering

How a difference becomes an ordered list of changes and statements. Part of the
[decision record](../DECISIONS.md), which says how to add an entry here.

<a id="decision-5"></a>

5. **IDENTITY changes are blocked** (cannot be done with ALTER).

*Amended by [DEC-1889.1](types-and-probes.md#dec-1889-1): on PostgreSQL, an
identity is put on, taken off, retuned or converted in place, by one change.
SQL Server still has no `ALTER` for one, and there this stands.*

<a id="decision-12"></a>

12. **`ALTER COLUMN` restates the whole definition**, and an omitted
    `NULL`/`NOT NULL` means `NULL` — so `AlterColumnType` carries nullability,
    `AlterColumnNullability` carries the type, and the differ folds a
    type+nullability change into one `AlterColumnType`.

<a id="decision-26"></a>

26. **ONLINE is edition-dependent, and only a connection knows the edition.**
    The emitter writes `WITH (ONLINE = ON)` where the statement takes one — a
    UNIQUE constraint is index-backed and does, a foreign key and a check are
    metadata only and the clause is a syntax error there — and `plan --db`
    reads `SERVERPROPERTY('Edition')` and refuses before writing a plan the
    server would reject. An offline plan says the hint is unverified.

<a id="decision-31"></a>

31. **Module changes bracket the table changes.** Drops sort first (a
    SCHEMABINDING view blocks a rename), creates last (they select columns that
    must exist), and within each group the order comes from an identifier scan
    over the definition text — of the **code only**, so a name in a comment or
    a literal invents no edge — with `depends_on:` as the escape hatch.
    *Known limitation*: an alter that **releases** a schema-bound dependency
    would have to run first, and one rank cannot serve both directions. Left
    unfixed on purpose; the reasoning and the trade are in ADR-0002 under
    "Known limitation".

<a id="decision-61"></a>

61. **An unnamed declared primary key matches any stored name.** A declaration
    that writes `primary_key: [id]` leaves the name to the engine, and the
    engine invents one that the recorded state then carries. Comparing names
    there restated `SetPrimaryKey` — a `constraint` risk — on every connected
    plan until somebody copied `PK__t__357D4CF8...` into the file, which is a
    demand nobody outside `pull` would meet. So an unnamed declaration compares
    columns only; a *named* declaration is compared in full, because renaming
    a constraint is a change the plan has to carry. The cost is that the
    differ cannot express "give this key a name" for a declaration that has
    none — which is the declaration saying it does not care.

<a id="decision-123"></a>

123. **The names a plan's remaining statements need free are compared with
    one another, not only with the catalog.** 119 asked the engine which
    existing principal holds each wanted name; two declared roles the
    database reads as one name — `Reader` and `reader` under a
    case-insensitive collation — held nothing in the catalog, passed, and
    the second `CREATE ROLE` failed after everything before it had run,
    committed under a staged apply. The wanted names go to the engine
    numbered, joined to themselves under `COLLATE DATABASE_DEFAULT` (now
    `CATALOG_DEFAULT`, DEC-1243.1) on
    `a.i < b.i`, and any pair refuses the plan by name before the catalog
    is asked. Declared tables and modules have the same latent shape —
    `dbo.Foo` beside `dbo.foo` — but it predates this phase and is not
    engine-checked anywhere yet; it is recorded here rather than fixed in a
    review round.

<a id="decision-208"></a>

208. **The differ compares the declarations against what was declared when
    each object was last written, and falls back to the read-back where
    nothing was recorded.** `Declared::overlay` lays the recorded texts over
    the read-back the connected plan (and a snapshot `--base`) compares
    against; a git baseline is declarations already. Where the record has no
    text for an object — an environment adopted with `baseline`, a version 6
    state, an object created by hand — the read-back stands, which is what
    the differ always compared. On an engine that stores what it was given
    that is the same answer as before this change; on one that respells, the
    object is restated once and the apply records what it declared, which is
    the "restated once" ADR-0009 §2.2 asks for, reached by a fallback rather
    than a rule of its own. And the read-back is not the engine that stores
    what it was given: **measured**, SQL Server reads a default `GETDATE()`
    back as `(getdate())`, a check `n > 0 AND label <> 'none'` as
    `([n]>(0) AND [label]<>'none')`, and a filtered index's predicate the
    same, so `plan --db` straight after a `bootstrap` restated the default,
    dropped and re-added the check and dropped and rebuilt the index —
    marked destructive — on every run. ADR-0013's Limits called that a
    reasoned worry, unmeasured on SQL Server; it was a shipped bug, and the
    live test pins the fix.

<a id="decision-236"></a>

236. **A unique index is gated and counted as the constraint it is, and a
    filtered one only over the rows its predicate keeps — or not at all.**
    SQL Server enforces a `UNIQUE` constraint *with* a unique index: the two
    are one object, and which YAML key the uniqueness was written under
    (`unique:` or `indexes: {…, unique: true}`) cannot decide whether the
    change faces the gate or is counted. It did: `AddIndex` had no risk class
    and no probe, so adding `unique: true` over a column holding duplicates
    planned as a no-risk change and failed at the engine mid-apply — where,
    under `--staged`, every earlier checkpoint has already committed.

    The filter is the part that is not obvious. A filtered index constrains
    only the rows its predicate keeps, so counting the others reports
    collisions the engine exempts and refuses a plan it would have accepted —
    the "invent a violation" direction, and the worse of the two. But the
    predicate is arbitrary SQL over the whole row, while the relation
    `rows_after` builds is a few projected columns unioned with rows that are
    not in the table yet. It can only be asked of the stored branch, and only
    where this plan leaves that branch alone: not where the plan writes a row
    (an update that touches no key column still moves a row in or out of the
    filtered set), not where it renames a column of the table (the text then
    names nothing, or — when a second column is renamed into that spelling —
    silently names the wrong one), not where it adds one (not there to be
    read), and not where it retypes one. That last is 152's trap on the other
    side of the query: there `UNION ALL` reconciled the branches by data-type
    precedence, here it is comparison precedence, and no conversion can help,
    because the predicate is the user's text over columns this projection
    never selects. Measured: `flag int` holding `1` twice under
    `WHERE [flag] = '01'` keeps both rows, so the probe counts a collision and
    refuses the plan; retype `flag` to `varchar` and the stored values read
    `'1'`, which the predicate excludes and the engine creates the index over
    nothing.

    Where any of those hold the probe disappears, which is the answer every
    other unspellable value gets here (165, 171). It disappears *silently*: a
    probe that is never built is not among the ones `apply` reports as
    unchecked, since that count is of probes that ran and could not answer.
    That is the standing behaviour of every `Ok(Vec::new())` in `preflight`
    and not a property of this change, so it is not fixed here — see issue
    #145. The gate is what carries the change either way: the risk class does
    not depend on whether a count could be taken, so the approval still asks a
    human. The alternative — counting unfiltered and
    calling it conservative — is not conservative at all in this direction; it
    refuses valid plans.

<a id="decision-237"></a>

237. **The constraint and index drops run before the column renames, all of
    them.** `order_key` renamed a column first and dropped the constraints
    around it after. For most of them that is right and #123 had just stopped
    them being restated at all — measured, `sp_rename` carries a primary key,
    a unique constraint, an index's key and `INCLUDE` columns and a child's
    `references_table` for free. Two kinds it cannot carry, and there the
    order was backwards: measured on SQL Server 2025, a rename of a column a
    **check constraint** names is refused with 15336, and one a **filtered
    index's predicate** names with 5074, and 4922 behind it. The plan a valid
    revision produced —
    rename, drop the check, add it back with the new spelling — could not run,
    and no declaration the user could write fixed it. The escape was two
    revisions.

    **The whole group moves, not the two kinds that need it.** Moving only
    `DropCheck` and the filtered `DropIndex` means asking which columns a
    check's expression names, and this tool deliberately never parses that
    expression (174). Moving all four costs nothing instead: measured, a
    rename is never blocked by a constraint that does not name the column, so
    `DropUnique`, `DropForeignKey` and an unfiltered `DropIndex` are as safe
    one class earlier as one class later. They still precede `DropColumn`,
    which is the other thing their old position was for, and
    `DropForeignKey`'s `dependency_rank` of -1 travels with them and still
    puts it ahead of the key it references.

    **They move ahead of the column renames, not ahead of the table rename.**
    A drop names its table, so a drop emitted before `sp_rename` on the table
    would name a table that no longer exists — the shape #118 fixed. Measured,
    neither a check nor a filtered index blocks a *table* rename, so there is
    nothing to gain by going further.

    **`Revoke` could not travel with them.** It shared the drops' class and
    has the opposite need: it names the object as the renames leave it. So it
    stayed where it was and took a class of its own, which is the negative
    case the ordering tests pin.

    The re-add stays in the constraint class far below, after the renames,
    which is where the new spelling can be written. Only the drop moves.

<a id="decision-262"></a>

262. **`online` builds an index concurrently only when it has no filter.**
    Measured, `CREATE INDEX CONCURRENTLY` cannot share a batch with anything at
    all — `cannot run inside a transaction block` — so it cannot carry the write
    `search_path` of 259, and a path set by a preceding statement is not there
    after a staged apply resumes on a new connection. An index *with* a filter
    is therefore built the ordinary way and the hint is dropped, which is the
    trait's own rule for a hint a dialect cannot honour on this statement: the
    destination is the same either way, and refusing would turn a performance
    hint into an outage. An index *without* one has no expression to bind and
    needs no path, so nothing is lost by leaving the scope off it.

    The concurrent statement says both things about itself —
    `Statement::non_transactional` and `Statement::own_batch` — so a plan
    carrying one is refused at plan time with the whole plan intact, rather than
    halfway through an apply. That also makes `own_batch`'s own comment false
    where it said PostgreSQL has no batch restriction; it has exactly this one.

    A unique constraint gets no concurrent path either, and for a different
    reason: the online spelling is `CREATE UNIQUE INDEX CONCURRENTLY` followed
    by `ADD CONSTRAINT … USING INDEX`, whose halves commit separately. One
    declared constraint arriving as two committed steps is a state the gate
    never approved.

<a id="decision-266"></a>

266. **A nullable primary key column is refused on PostgreSQL too, and for the
    opposite reason.** SQL Server refuses the table at `CREATE`, so its rule
    (`validate.rs`) only moves the failure earlier. **Measured, this engine
    accepts it** and sets `NOT NULL` itself:

    ```text
    CREATE TABLE t (id integer, CONSTRAINT pk PRIMARY KEY (id));  accepted
    the column afterwards:                                        attnotnull = t
    ALTER TABLE t ALTER COLUMN id DROP NOT NULL;
        -> ERROR 42P16: column "id" is in a primary key
    ```

    So the declaration and the database disagree from the moment the table
    exists, the pull reads `nullable: false`, every plan proposes the
    `DROP NOT NULL` that would put the declaration back, and the engine refuses
    that one for ever. A declaration an engine silently rewrites is worse than
    one it rejects, and the rule is more necessary here than on the engine it
    came from.

    Written from the measurement rather than inherited: `pbps-pg` had no
    key-column checks at all, which is PITFALLS' "the second implementation did
    not inherit the first one's scar" with the scar in the wrong shape as well
    as missing. The rest of `pbps-mssql`'s `key_columns` — a key naming a column
    the table does not have, naming one twice, naming none, or naming one whose
    type cannot be part of a key — is missing here too and is issue #175: those
    four fail loudly at the server, which is late but not silent, and this one
    does not fail at all.

<a id="decision-269"></a>

269. **A primary key that is only dropped is ordered with the constraint drops;
    one that is replaced is not.** `order_key` had every `SetPrimaryKey` in the
    addition class (13), below every column change, because one variant carries
    both directions. So a declaration that gives up a key and relaxes the
    column it held produced a plan whose first statement neither engine would
    perform:

    ```text
    ALTER TABLE t ALTER COLUMN id DROP NOT NULL;   -- 42P16 on PostgreSQL:
                                                   -- column "id" is in a primary key
    ALTER TABLE t DROP CONSTRAINT pk_t;            -- never reached
    ```

    **Measured on both engines**, which is what makes this the differ's problem
    and not a dialect's: SQL Server refuses the same shape with 5074, "the
    object 'pk_pkord' is dependent on column 'id'", and 4922 behind it. A
    valid, reviewed plan, refused.

    The drop now sits in class 2 with `DropIndex`, `DropUnique`,
    `DropForeignKey` and `DropCheck` — where a constraint drop belongs, and
    where it also lands ahead of `DropColumn` at 5, the other statement a
    standing key blocks. No new class and no renumbering: `dependency_rank`
    already keeps a foreign-key drop ahead of the key it references *inside*
    this class, which is the order the engine requires and the reason that rank
    was written (DECISIONS 237).

    **Conditioned on `to: None`, not on the variant**, because a key being
    replaced is no longer one change — see DECISIONS 270.

<a id="decision-270"></a>

270. **A replaced primary key is planned as two changes, its drop and its
    add.** DECISIONS 269 put a key's drop with the constraint drops by keying
    the class on `to: None`, and left the replacement where it was. Review
    found the half that leaves open, and it is the same defect: a declaration
    turning `PRIMARY KEY (id)` into `PRIMARY KEY (other)` while relaxing `id`
    still ran `DROP NOT NULL` against a column `pk_t` held — `42P16` on
    PostgreSQL, 5074 with 4922 behind it on SQL Server.

    One change cannot be ordered correctly here, and no class can rescue it.
    The drop must precede every column change a standing key blocks; the add
    must follow every column its new shape may name, including one this same
    plan adds at class 8. Opposite ends, so: two changes.

    Nothing else moves. The model is unchanged, and both emitters already
    emitted the two statements independently — `if let Some(pk) = from` then
    `if let Some(pk) = to` — so the SQL is the SQL it was and only the
    positions change. `from: None` on the add half is accurate where it runs,
    because the drop half has already taken the key away.

    **The risk classes follow, and that is the intended consequence rather
    than a side effect.** A replacement used to answer `Constraint` alone;
    now its drop answers `Destructive` and its add `Constraint`. That is what
    the database does — the old key and its index are gone — and a gate that
    was told only about the constraint was told half of it. A policy that
    denies `Destructive` will now stop a key replacement, which is the
    conversation that should have been happening.

    The plan a reviewer reads changes shape with it: one line becomes two, in
    different places, each with its own risk. That is more to read and it is
    the truth about what runs; the alternative is one line that hides a drop
    among the additions.

<a id="decision-271"></a>

271. **A column with a default and a new type is three phases, one rank each.**
    Both change kinds are ordering class 9, so the tiebreaker decided which ran
    first, and the tiebreaker is the change's `Debug` rendering — which puts
    `AlterColumnDefault` ahead of `AlterColumnType` by the alphabet and nothing
    else. Each end of that is refused, by a different engine, and both are
    measured:

    ```text
    the default first, PostgreSQL:
      ALTER TABLE t ALTER COLUMN n SET DEFAULT 'abc';
          -> ERROR: invalid input syntax for type integer: "abc"
    the type first, SQL Server:
      ALTER TABLE t ALTER COLUMN n bigint NULL;
          -> Msg 5074: the object 'df_dn2' is dependent on column 'n'
    ```

    So neither order works and the answer is three phases: **drop the default
    the old type gave meaning to, change the type, install the default written
    for the new one.** `dependency_rank` answers `-2` for
    `AlterColumnDefault { to: None }`, `-1` for `AlterColumnType` and `0` for
    `AlterColumnDefault { to: Some(_) }` — the same instrument, and for the same
    reason, as the foreign key's rank: the dependency is a layering rather than
    a graph, so a constant says it exactly. No new class and no renumbering.

    A *replaced* default is two changes when the column is retyped, because the
    type change has to run between the halves — the third instance of "one
    variant carrying both directions cannot be ordered by direction"
    (DECISIONS 270, PITFALLS). **Only** when the type moves: a default replaced
    on a column that keeps its type needs no drop, since `SET DEFAULT` replaces
    on PostgreSQL and the SQL Server emitter already drops and adds inside its
    one statement, and splitting it would put two lines at opposite ends of a
    plan where one says it better (SPEC §14.1).

    The nullability needs no rank of its own: `Change::AlterColumnType` carries
    both ends, so the differ never emits a nullability change beside a type
    change on one column — and measured, SQL Server accepts the nullability
    form of `ALTER COLUMN` with a default standing, so the dependency is the
    type's alone.

    **The second measurement arrived by breaking it.** The rank went in with
    only PostgreSQL's end measured, `AlterColumnType` at `-1`, and that reversed
    an order SQL Server had been relying on by accident: with the default's drop
    sorted first by the alphabet, a retyped column's constraint had always
    happened to be gone. Nothing in the suite covered it. The regression test is
    `a_retyped_column_gives_up_its_old_default_before_the_type_moves`, on the
    engine that refuses it.

    The tiebreaker's own comment said this would happen: "anything with a real
    order between them belongs in separate classes; this tiebreaker cannot
    express it." A rank is the third way, and it is the one that costs no
    renumbering.

    What this does not reach is a type change on a column whose default the
    plan does not touch: there is no `AlterColumnDefault` to order, and SQL
    Server refuses that statement too. It is that engine's emitter to fix —
    issue #180 — because emitting a drop-and-re-add for an unchanged default
    would put two lines in every plan that widens a defaulted column, on both
    engines, for one engine's constraint model.

<a id="decision-272"></a>

272. **`CREATE TABLE` names its access method, and does so in the statement.**
    The reader accepts a table only when `relam` is heap (`catalog.rs`), which
    is deliberate — everything below the model, from column storage to the way
    a page is read, is heap's. An unqualified `CREATE TABLE` takes its method
    from `default_table_access_method`, so under a role whose setting names
    another installed method the table is created *successfully* and then reads
    back as an unsupported object: absent from the pulled schema, planned again
    as a `CREATE` the engine refuses for already existing, and the deployment
    cannot converge. The apply reported success and the recording says the
    table is as declared.

    **In the statement, not in the transaction framing** beside the session
    pins of DECISIONS 267, and the difference is the point: those settings
    cannot be said in the statement they affect — there is no way to spell
    `DateStyle` inside a check constraint — while this one can. A clause cannot
    be answered differently by a session, on any path, including the rendered
    `--sql` script an operator runs through `psql` with no framing around it
    (issue #174). Where both are available, the one that cannot be defeated is
    the one to write.

    `default_tablespace` is the same kind of setting and is deliberately left
    alone: the reader does not filter on it, nothing in the model speaks about
    where a table's storage lives, and a plan that neither declares nor records
    it has nothing to be wrong about. There is no equivalent for indexes —
    measured, `default_table_access_method` is the only such setting on 18.6,
    and an index's method comes from its own `USING` with `btree` as the
    grammar's default rather than a session's.

    **The divergence itself is not measured, and that is stated rather than
    hidden.** The pinned image ships exactly one table access method, so there
    is no second one to create a divergent table with. Both halves are
    measured — the setting exists and is validated against the installed
    methods, and `USING heap` fixes `relam` — and the reader's rule is code.

<a id="decision-295"></a>

295. **A referenced foreign-key target may be a partitioned table; a managed
    table may not.** `doctor`'s table question filtered `relkind = 'r'` for
    every list it asks about, taking the rule from the pull — where it is right,
    because an index and a sequence are rows in `pg_class` too and a partitioned
    table is one this model cannot hold at all.

    A target of somebody else's is not this project's table, so what the model
    can hold says nothing about it. Measured on 18.6:

    ```text
    shared.parent PARTITION BY RANGE (id)             ->  relkind = 'p'
    CREATE TABLE app.child (..., pid integer REFERENCES shared.parent(id))
      as a role with no grant on the parent            ->  42501: permission denied for table parent
      once REFERENCES is granted on it                 ->  CREATE TABLE
    ```

    Read at `r` alone, the target came back *absent* — and an absent securable
    is asked for nothing, by design (there is nothing to grant on) — so the
    check demanded neither the `REFERENCES` the key needs nor the `SELECT` its
    probe performs, and reported an environment ready that the very next
    statement refuses. The kinds are the caller's now: `r` for what this project
    manages and for the ledger, `r` and `p` for what a declared key points at,
    which are the two kinds this engine lets a key reference.

<a id="decision-460"></a>

460. **Replacing a referenced key carries its foreign keys through the typed
     plan (issue #177).** `pbps-diff` now adds `DropForeignKey` and
     `AddForeignKey` for retained managed foreign keys whose referenced
     primary/unique constraint or standalone unique index is dropped. Existing ordering places those changes
     before the key removal and after the replacement; risk classification
     runs afterward, so recreation carries `constraint` and FK removal keeps
     its existing ungated classification. Explicit FK changes are not
     duplicated. Table/column identity is brought forward before matching,
     including self-references and composite keys. Ordinary unchanged keys
     produce no extra work. Constraint names still mean drop plus add; no
     engine-specific rename change or saved-plan field is introduced.

     Measured on PostgreSQL 18.6 and SQL Server 2025, an FK binds a particular
     backing index. Creating another UNIQUE over the same columns does not
     let the old key drop: PostgreSQL reports `2BP01`, SQL Server `3727`.
     Dropping the FK first, dropping the old key, then recreating the FK
     succeeds and binds it to the remaining key. PostgreSQL permits a
     permutation of referenced composite columns; SQL Server rejects that
     declaration with `1776`. The differ therefore matches column sets
     conservatively and exposes all affected managed FK recreations for
     review. It does not claim to know which of several equivalent keys a
     standing FK uses. The connected dependency check answers that question
     from the catalog, so an external FK bound to a different standing key
     does not block the change.

     PostgreSQL extends the existing object-address DROP dependency graph to
     primary/unique-key and index roots. SQL Server reads
     `sys.foreign_keys.key_index_id` against `sys.indexes.index_id`, resolving
     constraint-backed keys through `sys.key_constraints`. Both count only earlier typed
     removals and reverse only preceding table renames when querying the
     original catalog. A missing existing key is a failed read, not a report
     of no dependencies. An FK outside the plan is named and refused during
     connected planning and checked again before apply; nothing is added to
     the approved plan at execution time. SQL Server's table/column DROP
     reader remains separately unavailable.

     SQL Server's new key check requires database `VIEW DEFINITION`:
     measured, ALTER plus VIEW DEFINITION on the parent alone returns zero
     `sys.foreign_keys` rows for an external child; the database permission
     exposes the dependency. An explicit child-table DENY still hides it while
     the database-level permission check answers true; that denial's own row
     remains readable. The guard therefore also refuses effective object/schema
     metadata denials, including those inherited through a database role,
     while respecting owner overrides. The check refuses insufficient visibility
     instead of treating that zero as proof of absence. This requirement is asked only
     for an existing unique key drop. SQL Server first reads the index kind
     with the parent's metadata rights; an ordinary nonunique or filtered
     unique index drop does not acquire a database-level permission
     prerequisite. Measured on both engines: a filtered/partial unique index
     cannot back an FK, so the pure differ excludes it from managed-FK
     recreation too. The SQL Server regression replaces a filtered index
     with only parent-level grants, while an unfiltered unique index still
     requires complete dependency visibility.

     Live CLI tests on both engines cover primary and unique key replacement,
     the explicit four-change saved plan, orphan refusal after recreation,
     an empty next plan, and external dependencies present during planning or
     arriving after approval. Engine tests distinguish two keys over the same
     columns, earlier/later FK removal, renamed tables, missing keys and SQL
     Server metadata visibility. Counterfactuals restore the old planner and
     each connected guard independently and observe their corresponding new
     regression fail. The existing staged restriction remains: this is a
     multi-change transactional plan, and `--staged` refuses it before writing
     an artifact.

     The first review found the same dependency on a standalone unique index:
     its `DropIndex`/`AddIndex` changes had been omitted from all three key
     scans. The differ now includes unique baseline indexes, and both connected
     guards cover their actual index identities. The shared regressions run
     all three key kinds, with a nonunique-index negative control. Restoring
     each reviewed scan independently makes its new regression fail.

     SQL Server FK enforcement flags also stay outside the declaration: a
     disabled, untrusted (`WITH NOCHECK`) or `NOT FOR REPLICATION` FK cannot
     be recreated as an ordinary enabled, trusted FK without changing its
     semantics. The catalog carries all three flags into the pure assembler,
     which omits the FK with one named relation limitation per constraint.
     Existing managed-set drift checks then refuse connected planning and
     apply before writing; pull reports the limitation. No model or saved-plan
     fields are added. Composite-FK unit tests retain the ordinary control,
     and live CLI tests cover clean and orphaned disabled/untrusted keys,
     replication semantics, changes after approval, unchanged engine flags on
     refusal, and applying the same plan after an explicit operator repair.

<a id="decision-461"></a>

461. **SQL Server retypes preserve defaults and explicitly rebuild managed dependents (issue #180).**
     Measured on SQL Server 17.0.4075.5, changing `int` to `bigint` is refused
     while a default, CHECK, primary/unique key, ordinary/filtered index or FK
     binds the column. Modifier-only changes preserve CHECKs; bounded
     `varchar`, `nvarchar` and `varbinary` widenings also preserve ordinary
     indexes and keys. FKs and filtered predicates still block those widenings;
     fixed-width, numeric modifier and `max` transitions do not share the index
     exception. The dialect reports these distinctions through the pure
     `retype_dependents` hook. The differ adds ordinary drop/add changes before
     sorting and classification, retaining destructive/constraint approval and
     probe behavior. Column lists select exact dependents; CHECK/filter text
     stays opaque, so these expressions are conservatively selected at table
     scope. Identity alignment handles table/column renames, and explicit
     replacements/removals are not duplicated. Referenced-key expansion also
     covers FKs whose backing unique index includes a retyped non-key column.
     PostgreSQL requests no such maintenance and keeps its existing plan shape.

     An unchanged default remains part of its column, without extra shared
     `AlterColumnDefault` changes or saved-plan fields. The SQL Server emitter
     saves the catalog's actual constraint name and definition, drops it,
     changes the type, then restores the same default in one isolated batch.
     A named default with an unreadable definition refuses; an absent default
     remains absent. Dynamic identifiers and literals retain their quoting.
     A default explicitly changed by this plan follows decision 271's existing
     drop/type/add ordering. The transaction restores the default if conversion
     fails. Cross-table dependencies are never discovered as extra runtime DDL;
     the saved plan carries their ordinary risks and connected guards.

     Rebuilding may not replace unmodelled write behavior with default behavior.
     The catalog therefore inventories disabled/untrusted/NOT FOR REPLICATION
     CHECKs and disabled/IGNORE_DUP_KEY unique indexes or key constraints as
     limitations; connected commands already refuse a managed limitation before
     writes. The names stay in the diagnostic, not as ordinary enforcing model
     objects. Ordinary disabled nonunique indexes are access-path differences
     and retain the existing storage-policy boundary of issue #171.

<a id="decision-463"></a>

463. **A failed concurrent index build recovers its own invalid artifact (issue #186).**
     Measured on PostgreSQL 18.6, a duplicate-key failure during `CREATE UNIQUE
     INDEX CONCURRENTLY` leaves an index with `indisvalid = false`. Dropping it
     concurrently lets the next attempt reach the duplicate-key failure again,
     instead of colliding with the old index name. A failed statement therefore
     does not mean that this non-transactional operation left nothing behind.

     The emitter attaches the table and index identity to the concurrent build's
     `Statement`, beside its transaction and batch markers. This is derived
     execution metadata, not SQL parsing, a model field or a saved-plan change.
     PostgreSQL's connected staged executor captures the table OID and whether
     the index name already exists before executing. On failure it removes only
     a newly present invalid index on that same table, using the emitter's
     quoted `DROP INDEX CONCURRENTLY`. Pre-existing names, valid indexes and
     objects on a different table are preserved. This retains SPEC 7.6's
     single-deployer assumption; it does not lock out concurrent external DDL
     that replaces an object during the recovery window.

     Recovery finishes before the CLI writes its existing failed-attempt audit.
     Its outcome names the artifact and wraps the original driver error, so
     ledger redaction retains the SQLSTATE and our own cleanup account while
     excluding driver text (455/456). If inspection or cleanup fails, the error
     says the artifact may remain and requires inspection before retrying;
     cleanup never replaces the original failure or claims success. The
     ledger's existing source-first ordering preserves this outcome even when
     the emitted SQL exceeds the reason column's width.

     A failure of the first non-transactional statement leaves no checkpoint.
     Its message directs a corrected fresh staged attempt, without `--resume`;
     existing resume validation still refuses that failed ordinary state.
     Checkpointed failures retain their resume path. Transactional statements
     and SQL Server's staged execution retain their existing behavior.

     The live CLI regression injects duplicate rows at DDL start, after the
     preflight, without a scheduling race. It verifies repeated failure and
     cleanup, the failed ledger row, no-checkpoint resume refusal, cleanup
     denial without losing the original SQLSTATE or recording driver text,
     and eventual successful application. A long composite index pins durable
     outcome ordering. Engine cases preserve pre-existing valid and invalid
     indexes, another table's index and a same-named table, exercise hostile
     quoted names, and retain successful builds and transactional controls.
     Reverting the recovery dispatch, no-checkpoint guidance and pre-existing
     object guard independently makes the respective live regression fail;
     restoring them passes both suites.

<a id="decision-474"></a>

474. **The column drop that frees a name sorts before the rename that claims
     it.** A deploy can skip a revision: `note` dropped in one, `label` renamed
     into the name it gave up in the next, and the plan is the difference
     between the deployed baseline and the last of them. `resolve` accepts both
     revisions and the differ accepts the diff — correctly, because the
     occupant is going — and then `order_key` handed the engine the rename
     first, at class 3, with the drop behind it at class 5. **Measured** on
     both pinned images, with the doomed column still in place:

     ```text
     EXEC sp_rename N'[dbo].[s].[label]', N'note', 'COLUMN'
       ->  Msg 15335: The new name 'note' is already in use as a COLUMN name
           and would cause a duplicate that is not permitted
     ALTER TABLE s RENAME COLUMN label TO note
       ->  ERROR: column "note" of relation "s" already exists
     ```

     Both take the two statements in the other order. So this was a valid,
     reviewed plan neither engine would perform, with no declaration the user
     could write to fix it — the shape 174 records for a check constraint
     blocking `sp_rename`, one namespace down.

     **The drop moves, not the class.** `order_key`'s own doc says why a new
     ordinal is expensive: the numbers are quoted in prose that justifies
     behaviour, and inserting one means renumbering all of it in the same
     commit. The sort key carries a rank *inside* the class instead, so the
     freeing drop sits between class 2 and class 3 without moving anything
     else: after the constraint and index drops, because a column a check or
     an index names cannot be dropped while they stand, and before the rename
     that is waiting for its name. The existing reorder of a freeing index
     drop ahead of a table rename (176, 467) becomes the first rank of class 1
     under the same scheme, unchanged in effect.

     **The drops that move are a table's, not a name's**, and two review
     rounds are why. The first version asked `Dialect::fold_ident` whether the
     dropped name was the one the rename claims. On SQL Server that is the
     identity function, and correctly so: what makes two spellings one column
     name there is the *database's* collation, which a plan computed offline
     does not have (SPEC 7.3). **Measured** on the pinned image, each in a
     database of the named collation:

     ```text
     SQL_Latin1_General_CP1_CI_AS   note vs Note  ->  one name, Msg 15335
     SQL_Latin1_General_CP1_CI_AI   café vs cafe  ->  one name, Msg 15335
     Latin1_General_CS_AS           note vs Note  ->  two names, both kept
     ```

     Lowercasing on top of the fold answered the first line and the review
     produced the second; width and kana sensitivity are two more flags on the
     same collation name, and a binary collation is another answer again. Each
     fold that comes up short refuses a valid plan at the engine, which is the
     defect this entry exists to fix, one collation further out. So the
     question asked is the one that is true under every collation: **a rename
     can only collide with a column of its own table**, so on a table this plan
     renames a column of, every column drop runs first.

     The over-match is free, which is what makes the wide answer the right one
     rather than the lazy one. Nothing between the drop's old class and its new
     one can notice it: a `Revoke` names no column, and a column this plan
     drops is never a rename's source, since the two come from different uids
     and no two baseline columns share a name. A drop on another table does not
     move at all. A rename into a
     name nothing in the plan gives up never reaches this sort at all —
     `resolve` refuses it as an occupied target, which is what keeps the
     reorder from reading as an implicit drop.

     **And the closing guard has to know the name belongs to two columns.**
     Found in review, and it is the other half of the same fact: with the
     ordering fixed the engine performs the plan, and then
     `refuse_unplanned_movement` refused it. That comparison is keyed by name;
     the baseline holds both spellings, so the rename rewind is skipped (the
     ambiguity rule of 189), and the entry the baseline has under `note` is the
     doomed column while the entry the read-back has is the survivor. Comparing
     them reads the rename as a retype of a column nobody touched — invisible
     while the two happen to share a definition, and `note int` against `label
     nvarchar(50)` is a difference `ColumnField::Whole` does not excuse. A
     valid plan, refused at its own checkpoint after the engine had already
     performed it. The `was` side now falls through to the rename's source
     whenever this plan drops the occupant of the name, which is the branch
     that already existed for the ordinary rename. The doomed column is not
     left uncompared: its absence is what `columns_after` holds the plan to,
     and in `order_key` order the rename's `Present` is the net promise about
     the name (280) — which is the ordering above, once more, doing the work.

     **And the fall-through only across the rename itself** — the earlier read
     holding the source and the later one not. Two more review rounds, one for
     each half, and both are the same mistake: a fix for a false refusal that
     opens a false acceptance is the worse trade, and neither half was visible
     from the read the fix was written for.

     Without the first half, a staged run's closing check — which compares two
     checkpoints, by then both holding the survivor and neither holding the
     source — fell through to nothing, and the rename's own `Whole` excused the
     resulting `None` as a one-sided column. A concurrent retype between the
     last checkpoint and the closing read would have been recorded as this
     plan's result. Without the second, a checkpoint spanning the *drop* alone
     did the same when another session put the name back before the read: the
     source is still there, so the rename has not run, and what stands under
     the claimed name is a replacement rather than the survivor. SPEC 7.6
     promises to catch both.

     **The sweep this closes, and the one it does not.** Every other pair
     where one change gives up a name another claims already ran in the right
     order: a column drop before an add (5 before 8), an index or constraint
     drop before its re-add (2 before 13), a role drop before a role rename (0
     before 1), a module drop before a module create (0 before 14), a table
     drop before a table create (6 before 7). One pair is wrong the same way
     and is **not** fixed here: `DropTable` at 6 against `RenameTable` at 1,
     where a table dropped in one revision gives its name to a table renamed
     in the next. Measured, both engines refuse that too (`Msg 15335`,
     `42P07`), but the drop cannot take the same trip: it has to run after the
     `DropForeignKey` of every child still referencing it, and those are class
     2, already behind the rename — so freeing the name means moving the
     foreign-key drops as well, which is the reordering 467 records as unsafe
     while a pinned one is present. Filed as issue #536 rather than widened into
     this one.

<a id="decision-496"></a>

496. **Table renames and the drops that release their names form specific
    dependencies, and a moved drop carries its execution address.** On PostgreSQL,
    a table rename may claim the schema-wide name of another table's index or
    candidate key, including the intermediate name of a cross-schema transfer.
    A flat promotion class cannot put a constraint drop after its owner's rename
    and before a different claimant's rename. Replace that promotion with a
    deterministic graph over the plan's table renames, freeing index/key drops,
    and only the foreign-key drops whose baseline references match those keys.
    Compare referenced column sets conservatively: the offline differ cannot
    identify which of several equivalent candidate indexes backs a foreign key.
    An unrelated foreign-key drop remains after its owner's rename.

    Preserve the preferred owner-rename-before-drop edge whenever it is acyclic.
    If the drop is itself a prerequisite of that rename, use the original table
    and schema in the typed drop instead. This lets a table's own index release
    its cross-schema destination, or its foreign key precede the key that releases
    its rename target. The initial dependency graph is FK -> key -> rename;
    checking each preferred owner edge before adding it keeps the graph acyclic,
    including mutually blocking owner preferences. Stable original sort positions
    break ties. This group stays after module drops and before other table work;
    column, data, authorization and module ordering retain their existing classes.
    Dialects with table-scoped index names retain ordinary ordering.

    No emitter may silently rename an address or reorder the reviewed changes.
    The existing typed changes, saved order and checksum carry the choice, without
    new model fields or a plan-format change. Declared expression/binding records
    consume that same order, removing an early dropped filter before rekeying its
    table. The apply movement check follows a part's subsequent table renames for
    shape exclusions and net postconditions; an early drop and a later re-add must
    answer together under the final table name. The dropped object reappearing,
    a wrong re-add definition, and untouched-part movement still refuse the plan.

    Measured on PostgreSQL 16 and 18: the original order fails with 42P07 for the
    pinned foreign-key, cross-schema self-index and two-owner constraint cases;
    the typed dependency order executes and preserves rows. Unit, generated-SQL,
    connected blocker, saved-plan/apply and recorded-state tests cover unrelated
    foreign keys, same/cross-schema names, unique and primary keys, filtered-index
    retention, and absence/definition negatives. Historical table-name reuse and
    column rename chains remain separate scopes (#536 and #541); this graph adds
    no implicit drop or rename intent and no connected I/O to the differ.

<a id="dec-536-1"></a>

**DEC-536.1. A dropped table releases its name in the DECISIONS 496 graph, with
the foreign-key drops it needs.** Two revisions deployed together can drop
`app.target` and then rename `app.old` into its name. `DropTable` ran in its own
class after every rename, so the plan was one neither engine performs: measured,
`sp_rename` into the doomed name is Msg 15335 on SQL Server 17.0.4075.5 and
`ALTER TABLE … RENAME` is `42P07` on PostgreSQL 18.6. A dropped table releases
its own name on every dialect, so the graph no longer returns early when the
dialect shares neither indexes nor constraints with tables. The table also
releases the names it carries, by the dialect's two answers. A drop whose name
nothing claims keeps its class.

The drop cannot run while another table's key names it, so every foreign-key
drop that references it moves ahead with it. Its own key drops, which the
differ emits separately, move too, as do the keys another dropped table has on
it. A dropped table's own keys carry its baseline name, which for the doomed
table a rename into that name also carries once it has run, so they keep that
address and are never rekeyed to the rename's source. Where both tables have a
key of one name (PostgreSQL scopes constraint names to the table), the two
changes are identical, and the first is taken as the doomed table's. Which key
references the doomed table is read from the baseline, where a table renamed
into its name is still under its source.

The apply movement check keys both reads by table name, and that name now
belongs to two tables across one plan, as a column name did in DECISIONS 474.
A read that still holds the rename's source holds the doomed table under the
name; its entry is skipped, and the renamed table's own entry compares it.
Holding both spellings no longer stops the rename being undone when this plan
drops the occupant: that is the plan's own order, and refusing it reported an
untouched child's key, which follows the rename, as moved. A single revision
that renames into a surviving table's name is still refused by `resolve`.
`DropModule` needs no change: it sorts before every table rename already.

A key that reads the same by name in the first and last revision can still
point at two tables: it referenced the doomed table, went with it, and a later
revision re-added it under the same name to the table renamed into that name.
Compared by name alone nothing changed, yet the standing key blocks the drop
(Msg 3726 on SQL Server) and the engine would never bind it to the new
occupant. The differ compares the referenced table's uid on the two sides, read
from the baseline as spelled there, and plans a visible drop and re-add when
they differ.

A rename releases its source name as it runs, so a rename into that name runs
after it. Skipped revisions that rename `z` into `a` and then `y` into `z` form
a chain the alphabet otherwise ordered (`y -> z` first, Msg 15335). A move to
another schema also releases the intermediate name it passes through, its
source name in the destination schema: `s1.z -> s2.a` holds `s2.z` for a
moment, so `s1.y -> s2.z` waits for it (Msg 15530, `42P07`). A cycle —
two tables trading names through a third — has no order an engine takes
without a temporary name; its edge is left out, and the engine refuses it as
before. The apply movement check likewise undoes a rename whose target this
plan renames away, as it does one whose occupant it drops: an untouched
child's key follows `y` to `z` and is not movement. Each read undoes only the
renames that had run when it was taken — a rename has run when its source name
is gone, or holds the next link, whose rename has run. One map for both reads
rewrote the earlier read's `z`, still the original table, to `y`, and a key
that followed the chain's head from `z` to `a` read as moved.

<a id="dec-541-1"></a>

**DEC-541.1. A column rename into a name another rename vacates runs after
it, a cycle is refused, and the closing check follows each column by the
plan's own changes.** Skipped revisions that rename `b` to `c` and then `a`
to `b` leave a chain. Both renames sat in one class, and their minted uids
decided the order, so `a -> b` ran while `b` still stood, which is `Msg 15335`
on SQL Server and `column "b" of relation "t" already exists` on PostgreSQL.
A rename now ranks by how many links of its table's chain it waits on, so the
far end, whose target is free, runs first. `resolve` accepts every step of a
swap through a third name (`a -> c`, `b -> a`, `c -> b`), which nets to a
cycle; no order of it runs, so the differ reports it instead of emitting one.
The deployer chooses a temporary name or separate deployments.

The closing movement check compared the two reads by column name. When a name
changes hands within the plan, because one rename gives it up and another
rename or a new column takes it, both reads hold that name for two different
columns, and no condition on names can tell them apart: excusing the pair
would accept concurrent drift under that name. Such a plan makes at least two
changes, and `--staged` applies one (ADR-0003), so it is transactional. The
earlier read is therefore from before its first statement and the later one
from after its last, and the plan's column changes, in its order, say which
baseline column each final name holds. The earlier read's columns are re-keyed
to those names, and the later read's constraint columns are undone to the
baseline names, before the usual comparison. Tables where no name changes
hands keep the one-hop rule of DECISIONS 189 and 474 unchanged.

<a id="dec-1178-1"></a>

**DEC-1178.1. A SQL Server table's clustered index is one table-level
selector, absent means the key, and the emitter always spells the key's
layout.** `clustered:` is `heap`, `{unique: <name>}` or `{index: <name>}`;
absent is the engine's own default, a clustered primary key or a heap without
one. That default is what every table pbps created before this had, which is
why a state or plan without the field reads as it rather than being refused.
A flag on each key and index was the other shape. It lets two objects both say
clustered, which the engine refuses (1902), and a validator would have to catch
what the selector cannot express at all. It also has no good default: a
`clustered: false` default on the key re-plans every existing key as a
rebuild, and a `true` default has to be switched off by hand whenever another
object is clustered. The selector names the object by its declared name and
by kind, since a UNIQUE constraint and an index may share a name in the
declarations. Constraints and indexes are never renamed in place, so the
selector follows a rename by naming the new object.

A move of the clustered index rebuilds the object that gives it up and the
one that takes it, each as a drop and an add; the engine has no in-place form
(`DROP_EXISTING` refuses clustered to nonclustered, 1925, and the reverse
while a foreign key references the key, 1930). A key rebuilt this way takes
its foreign keys through the rebuild, as any replaced key does. The clustered
object is added ahead of the rest of the addition class, because building it
rebuilds every nonclustered index already on the table.

The emitter writes `CLUSTERED` or `NONCLUSTERED` on every primary key it
creates, although the clustered case is the engine's default. Measured on
17.0, a bare `PRIMARY KEY` added beside a clustered index nobody declared is
silently nonclustered, and the recording then says clustered; spelled
`CLUSTERED`, the same statement is refused (1902). A UNIQUE constraint's and
an index's default does not depend on the table, so only `CLUSTERED` is ever
spelled on them. Drops stay offline: `ONLINE = ON` on a drop is accepted only
for a clustered index (3745 otherwise), and the drop change does not carry the
layout of what it drops. This replaces ADR-0003's reason ("this emitter writes
no `CLUSTERED`"), which no longer holds.

`pull` declares a clustered rowstore index or key (narrowing DECISIONS 14 and
#1186's limitation). It still leaves out a key backed by any other index
kind, a disabled clustered index, and a nonclustered key whose table's
clustered index it left out (a clustered columnstore included): without that
index the key's layout is one no declaration can write. It also leaves out
each of these newly adopted layouts on a table whose rows sit on a partition
scheme, since the declarations hold no data space and bootstrap would build
the table unpartitioned; the shapes adopted before this, on partitioned rows,
are #1227. PostgreSQL refuses the field, since `CLUSTER` is a
one-time reorder rather than a layout. The operational estimate calls a
clustered build, and the drop of an object the catalog confirms is clustered,
a rewrite of every row under Sch-M (measured on 17.0: new partition ids for
the table and each nonclustered index); every other index change stays
unmeasured.

<a id="dec-1243-1"></a>

**DEC-1243.1. A SQL Server identifier is compared under `CATALOG_DEFAULT`,
not `DATABASE_DEFAULT` (#1215, #1243; amends DECISIONS 119, 123 and DEC-384.1).**
Those entries asked the engine to compare names under the database's default
collation. That is the collation a database stores its data under. It is not
necessarily the one it names things under. A partially contained database
names its objects, columns and principals under a fixed catalog collation of
its own. Measured on 17.0, with `CONTAINMENT = PARTIAL COLLATE
Latin1_General_100_CI_AI`: a role, a table, a column and a constraint named
`cafe` can each stand beside one named `café`. `DATABASE_DEFAULT` reads each
pair as one name, so a check under it refuses a valid plan or pairs the wrong
objects. On a database that is not contained, the two collations are the same,
so the rule changes nothing there.

The rule applies to every catalog comparison of an identifier in
`pbps-mssql::catalog`:
- `principals_holding`;
- `matching_table_names`;
- `tables_reusing_a_column_name`;
- `names_alike`;
- `object_names_alike`;
- `object_name_occupants`.

It does not apply to two other kinds of `COLLATE` clause:
- a comparison of data values, as in `preflight.rs`, which stays under the
  database default;
- a clause that only gives a `UNION` column one collation without comparing
  anything, as in `owned_query`.

Pinned by `a_partially_contained_target_needs_a_server_that_allows_contained_databases`
(`crates/pbps-mssql/tests/support/resolver.rs`). It is the only test allowed
to switch `contained database authentication`. It asks all six functions about
`cafe` and `café` on a `PARTIAL` and a `NONE` database.

<a id="dec-1175-1"></a>

**DEC-1175.1. A column declares an explicit collation or none, and none is
the default of whichever database the column is created in.** `collation:`
names one; absent is the database default. The catalog cannot tell an
inherited default from the same name spelled out (DECISIONS 443), so the
reader declares a collation only where it differs from the connected
database's default. A connected plan compares the declarations with a
collation equal to the live default taken out (`Schema::without_collation`).
Compared as written, an unchanged column was altered to the collation it
already has on every plan, and a created one read back without it failed the
apply's postcondition. An offline preview cannot do that, and shows such a
column as a change; the connected plan is the one that is applied. The plan
records the live default (`PlanBaseline::database_collation`), and `apply`
refuses before its first statement if the database's default has changed
since — a staged resume before the statements it has left. The baseline checksum only sees that when a managed character column
sits under the default. A column the plan adds without a collation takes the
default in force when it runs, and reads back as none either way. (Measured
on 17.0: the ledger's own `CHECK` on `__pbps_lock` makes the engine refuse
`ALTER DATABASE ... COLLATE` (5075) until that check is removed, so this is
rare, but it is not impossible.) A name is compared without ASCII case
(`Collation`), as the engine resolves it.

The emitter spells `COLLATE` on every statement that writes a column
definition, `ALTER COLUMN` included, whether or not the collation changes.
Measured on 17.0, an `ALTER COLUMN` without it moved a `Latin1_General_CS_AS`
column to the database default with no error. So `AlterColumnType` and
`AlterColumnNullability` carry the collation, and the apply guard holds the
read-back to it. A collation change is an `AlterColumnType` with the type
restated. It is the same statement, and it is blocked by the same dependents:
measured, an index (key, INCLUDE or filter), a PRIMARY KEY or UNIQUE, a
foreign key on either side and a CHECK each refuse it (5074); a DEFAULT does
not. The dialect's `recollate_dependents` makes the differ take all of those
down and put them back, with a key's foreign keys.

A non-Unicode column's collation change is `narrowing`. Its bytes are in the
collation's code page, and measured, `ééééé` in `varchar(5)` kept `éé` under a
UTF-8 collation. Which code page a collation uses is not known offline. The
probes convert under the target collation instead of `DATABASE_DEFAULT`, and
count a rebuilt key's duplicates under the collation it will have. A Unicode
column's collation change takes no class of its own; the keys rebuilt around
it carry theirs. A foreign key's two sides must have the same collation
(1757). Offline, only two named collations that differ can be refused: an
absent one facing a named one is valid exactly when the named one is the
target's default, so `plan --db` asks again once it knows it. A name the server lacks is refused before the first statement (448).
The operational estimate reports a collation change as unmeasured.
PostgreSQL refuses the field.

<a id="dec-1169-1"></a>

**DEC-1169.1. An index names its access method and, per key, a non-default
operator class. The first slice holds GIN over `jsonb` only.** `method:` is
`btree`, which is the default and is written only when it differs, or `gin`.
A key is `column [opclass] [asc|desc]`, in PostgreSQL's own order. An absent
class is the method's default for the column's type. Absent-means-default
keeps every index declared, recorded or planned before this reading as the
index it always was.

PostgreSQL accepts GIN over `jsonb` columns under `jsonb_ops` (spelled by
leaving the class out) or `jsonb_path_ops`, and a B-tree only under default
classes. Spelling `jsonb_ops` is refused, as is `unique`, `include` or `desc`
on GIN. Measured on 18.6, the engine refuses the last three itself. Anything
else is refused before apply, because the reader would report it as a
limitation after apply. SQL Server builds every index as a B-tree and has no
classes, so it refuses `method: gin` and any class. `method: btree` is only
the default spelled out, and `fmt` writes it back out of the file.

The reader takes each key's class from the catalog as `schema.name`, or empty
for the resolved default. It accepts only `pg_catalog.jsonb_path_ops`. A class
of that name in another schema is another class, and is left out and named.
The emitter writes the class qualified (`"pg_catalog"."jsonb_path_ops"`) so
that the `search_path` cannot stand another in its place. A collation that is
not the column's own is still left out and named on its own account.

An index this slice now reads was never in a recorded state, because
`plan --db`, `baseline` and apply's closing read refuse a managed set that
carries a limitation. A declaration pulled before this slice lacks the index,
so a plan from it proposes a `DropIndex`. That drop is Destructive and waits
at the risk gate. The remedy is to pull again.

State version 10 carries the two fields and still reads 6 to 9, where their
absence is true of every recorded index. Plan version 14 turns 13 away. The
declaration schema is published as set 20.

Pinned by `a_gin_index_over_jsonb_round_trips_and_changes_as_a_typed_plan`
(`crates/pbps-pg/tests/live.rs`), which reads hand-written DDL, rebuilds it,
replaces and drops an index, and refuses to take a B-tree for the GIN index.

Superseded by DEC-3406.1 (#3406): versions 6 to 9 are no longer read.

<a id="dec-1169-2"></a>

**DEC-1169.2. An index key is a column or an expression, and which one is
what its declaration says, never what its text looks like.** The model's key
is `IndexKey::Column` or `IndexKey::Expression`. It is an enum and not an
optional text beside the name, so a key cannot be both or neither, and a
reader that wants a column must say what it does with an expression. A
column key serializes exactly as every key did before (`name`), so older
states and plans read unchanged and a column key's fingerprint does not move.

YAML keeps `columns: [a, b desc]` for an index of columns and adds `keys:`,
one mapping each (`{column: id}` or `{expression: "lower(email)"}`, with
optional `opclass:` and `order:`), for an index with any expression. An
index names its keys under one list, not both. `columns:` cannot also hold
mappings: an entry read without a declared type makes a plain `n` or `on` a
YAML boolean, and a column may be named either. Parentheses decide nothing,
because a quoted identifier may contain them.

PostgreSQL holds expression keys on a B-tree only, under the default class
and the database's default collation. Neither an expression's own collation
nor its class's default is in the catalog by name, so anything else is left
out and named. Measured on 18.6, `lower(email) COLLATE "C"` shows
`indcollation` 950 against 100. The reader takes each expression's text by
position (`pg_get_indexdef(oid, k, true)`), and its type from the index
relation's own attribute. It never guesses a column from an expression.

The declared text is recorded, advanced and overlaid as a filter's is
(`DeclaredExpressions::keys`, one entry per key), and compared by presence
(SPEC §7.6). It is overlaid only where the read-back has the same shape, an
expression where one was declared and a column where one was. An expression
binds names as a filter does, so an index with one is never built
`CONCURRENTLY`. It is observed wherever a filtered index is, and it is split
out of a new table to be built after the modules it may call
(`Index::holds_expression`).

A declared expression index is now a table part, dropped and restored around
the rebuild of a function it calls. It was `Unrepresentable` until an index
key could hold it. One the model still cannot hold is never declared, and is
refused as unmanaged. A unique expression index is accepted and its collision
probe is unchecked, since no probe here evaluates the expression over the
planned rows. SQL Server refuses expression keys. A renamed column is not
rewritten inside an expression, as it is not inside a filter: the engine
renames what it stores, and the declaration spells the new name.

State version 11 carries expression keys and their declared texts, and still
reads 6 to 10: an older reader recorded every key as the column it was.
Plan version 15 turns 14 away. The declaration schema is published as set
21.

Pinned by `a_btree_expression_index_round_trips_and_changes_as_a_typed_plan`
(`crates/pbps-pg/tests/live.rs`) and
`a_declared_expression_index_is_dropped_and_restored_around_a_function_rebuild`
(`crates/pbps-cli/tests/flow_pg.rs`).

Superseded by DEC-3406.1 (#3406): an older state is no longer read; an older plan is refused by its own number.

<a id="dec-1118-1"></a>

**DEC-1118.1. A table name that passes to another uid rebuilds what is keyed
by the name: the trigger is dropped and created, and the grants are compared
as the occupant's.** Across skipped revisions a table can be dropped, or
renamed away, while another is renamed or created into its name. The ordering
of that plan is DEC-536.1's. What is keyed by the table's *name* rather than
its uid compared equal across the two tables and emitted nothing:

- A trigger's id names its table. The doomed table's trigger went with its
  `DROP TABLE`, and the one declared on the new occupant was never created. On
  SQL Server the closing check then refused the plan (`dbo.target.audit is
  gone`). On PostgreSQL a synthesized rebuild dropped it after the table and
  was refused (`trigger "audit" for table "target" does not exist`).
- The grants under the name read as a dropped object's, whose grants nothing
  revokes. The occupant kept a permission it held under its old name and no
  longer declares.

`names_changing_hands` is the set of names whose baseline and declared uids
differ. A trigger on such a name is planned as a drop and a create, as a
trigger that changes kind is: the drop runs with the module drops, before the
table changes, and the create runs after them. For grants, a baseline grant
on a table this plan drops is left out (it goes with the table), and the name
is compared as the occupant's: its own grants arrive through the rename, the
declared ones are granted, and the rest are revoked. A name replaced by a new
table keeps its previous answer, grant everything and revoke nothing, because
the new table holds no grants of its own.

<a id="dec-1168-1"></a>

**DEC-1168.1. A column may be a stored generated column, carried as its
expression and its kind, and its expression changes in place on PostgreSQL
17 and later.** `generated: {expression, stored}` is a generation kind and
not a flag. `stored` is required, because PostgreSQL 18 reads a generation
expression with no kind as `VIRTUAL`, and 16 and 17 read it as a syntax
error. This model holds `stored: true` only. A virtual column computes on
read, and a declaration of it as stored would turn it into data. The reader
tells the two apart by `attgenerated` (`s` or `v`) rather than treating any
generation as one, and the emitter always spells `STORED`. A generated
column is never also a default. The engine refuses both together, and the
reader takes the expression out of `pg_attrdef`, where defaults live,
without also reading it back as one.

Measured on 16.15, 17.11 and 18.6:
- `SET EXPRESSION` recomputes every row, rewriting the table under `ACCESS
  EXCLUSIVE` on 17 and 18, and is a syntax error on 16. The supported change
  is therefore `AlterColumnExpression` on 17 and later. On 16 it is refused
  by name through a connected check (`generation_support`), never emitted as
  a drop and re-add that would take the column's dependents and its place.
- A change between generated and ordinary, or between kinds, has no in-place
  form and is refused by the differ (`GenerationChangeUnsupported`).
- The engine refuses to retype a column a generated column reads, and drops
  one only with `CASCADE`. The same connected check reads that dependence
  from `pg_depend`, from the expression's `pg_attrdef` row, and refuses such
  a retype or drop before anything runs, unless the plan also drops the
  generated column, or changes its expression to one that does not name the
  column (DEC-1316.1). It does not parse the expression.
- The engine also refuses a default beside a generation expression, a
  reference to another generated column, a non-immutable expression, and
  `NOT NULL` over null inputs at `ADD`. The first is refused at validation.
  The rest are the engine's, inside the transaction.

A generated column is dropped before the ordinary columns of its class,
keyed by uid so a table rename in the same plan does not hide it. It is added
after every column addition and every in-place column alteration (type,
nullability, default, expression). The engine refuses an expression over a
column not yet added, refuses to drop a column a generated column still
reads, and refuses to retype one, measured on 17.11. A generated column never reads another, so one layer each way is the
whole order. That holds in the class a column rename brings all of its
table's drops into. A recomputed value is checked against the column's
nullability as it stands, so relaxing it runs before the expression change
and tightening it after, measured on 17.11. A retype of the recomputed column
runs first, so the values are computed in the final type, and leaves the
tightening it would carry to that later step. Its expression binds the functions it calls as a default's
does. An `AlterColumnExpression` follows a function the plan creates or
rebuilds (DEC-942.1), and what validates the recomputed column moves with
its expression: a tightening, and a key over it on either side of a foreign
key. A column added with a generation expression does not move,
in an existing table or a new one, as a column added with a default does
not: a function the plan creates may read it, and measured on 17.11 the
engine resolves a SQL body's columns at `CREATE FUNCTION`, `BEGIN ATOMIC` or
not. One whose expression calls a function the same plan creates or rebuilds
is refused by the engine, and the apply rolls back.

A generated column is the engine's to fill, like a non-key identity
(`Column::engine_assigned`). It leaves `row_columns` and the row
read-back, and a row that sets one is refused. A `NOT NULL` generated add
is not counted as every stored row. Evaluating its expression before
approval would run the operator's code, so the probe reports it unchecked.
For the same reason, a probe that would read a column the plan recomputes is
reported unchecked rather than run over the old expression's values: its
tightening, a key over it, and any check or filtered index of its table. A
reference row's delete is counted against keys the catalog names at run
time, so any recomputation in the plan leaves it unchecked too. The
recomputation itself is listed unchecked as well, whatever reads the column:
a NOT NULL, check or unique index the plan does not name can refuse its new
values, and a change missing from the report would read as checked (#1318).

Its declared text is recorded, advanced and overlaid as a default's is
(`DeclaredExpressions::generated`), and compared by presence (SPEC §7.6),
since the engine respells `a * 3` as `(a * 3)`. Across an apply, two
read-backs are compared outright: a planned expression change excuses a
new expression and nothing else, and a column that stops being generated or
changes kind is movement (SPEC §7.6). A column the expression
reads keeps its name in the declared text across a rename, as a filter
does. The engine rewrites what it stores, and the declaration spells the new
name. A function a generated column calls cannot be dropped or rebuilt
around it. No statement takes its expression off and puts it back:
`DROP EXPRESSION` leaves an ordinary column, and `SET EXPRESSION` is refused
on one. Such a plan is refused, naming the column, unless it also changes that
expression or drops the column or its table. The catalog's edge then has a
release, and the function's drop moves after it, and after the drops of the
modules that depend on it, which may have moved after their own releases. The release keeps the place
the differ gave it, after the additions, renames, retypes and relaxations its
new expression may need. What the moved drop leaves to the engine is a
function whose own body reads a column the plan drops or retypes before the
release. If the new expression calls the
function again, the drop is refused inside the transaction and the apply
rolls back. Telling the two apart would mean parsing the expression. A changed expression faces the gate as `narrowing` (SPEC §7.2): the
engine recomputes every stored row, and a `NOT NULL`, check or unique index
over the column can refuse what it computes.

State version 12 carries the field and still reads 6 to 11. An older
reader reported every generated column as a limitation, which no recorder
accepts. Plan version 16 turns 15 away. The declaration schema is published
as set 22. SQL Server refuses `generated:`: its computed columns are
`computed:` (DEC-1174.1).

Pinned by `a_stored_generated_column_round_trips_and_changes_its_expression`
(`crates/pbps-pg/tests/live.rs`),
`a_generated_columns_expression_changes_through_the_cli_and_its_inputs_are_held`
and `a_generated_columns_expression_change_is_refused_by_name_before_postgres_17`
(`crates/pbps-cli/tests/flow_pg.rs`).

*Amended by [DEC-1364.1](modules.md#dec-1364-1): a column added with a
generation expression that names a function the plan creates or rebuilds
follows that create, with what may read the column after it, and an
expression change moves only when its text names one.*

Superseded by DEC-3406.1 (#3406): versions 6 to 11 are no longer read.

<a id="dec-981-2"></a>

**DEC-981.2. The SQL Server namespace walk claims a table rename's own target
when the rename runs, under the database's answer on which names are one.**
The walk that refuses a created name held by another object (#1077, #1215)
deliberately left a rename's target unclaimed, as an ordering question. The
plan's order already puts the drops that free a target first (DECISIONS 496,
DEC-536.1), so whatever still holds it when the rename runs is a collision
`sp_rename` refuses:

- two renames into names alike under the catalog collation (`dbo.Ck_Name` and
  `dbo.ck_name` on a case-insensitive database), which passed connected
  planning and failed at apply with Msg 15335;
- or an object the project does not record, such as a sequence.

The catalog read includes each rename target, so an object no other change
names is still seen. The target is checked after the table's constraints have
moved with it, since a transfer to another schema runs before `sp_rename`: a
carried check `New` holds `new` in the target schema by then. The table's own entry is not a holder, so a rename into a
case variant of its own name passes. The alike pairs are the database's (`object_names_alike`,
DEC-1243.1). A case-sensitive database reads the pair as two names, and the
plan applies there.

<a id="dec-981-3"></a>

**DEC-981.3. Ordering edges are also added for names that differ only in
case, and only where they close no cycle.** Which spellings are one name is the
target database's to say, and a plan is ordered offline (SPEC 7.3). Under a
case-insensitive collation, `DROP TABLE dbo.Target` must precede a rename to
`dbo.target`, and the column rename `b -> c` must precede `a -> B`. With exact
spellings alone, the rename could run first (Msg 15335).

The released-name graph (`rename_order`) and the column chain depth
(DEC-541.1) therefore also link names equal after lower-casing each character.
In the graph this applies on every path that releases a name: a dropped table,
a dropped constraint or index, and a rename vacating its source, as in the
table chain `b -> c` followed by `a -> B`. A move to another schema also
releases, in the source schema, the names of the indexes or constraints it
carries away, the engine's own generated default names among them
(`Dialect::generated_constraint_names`); a rename into one of them runs after
the move, under the exact spelling as under a folded one. A generated name is
one of several alternatives the table may hold, so its edges are weaker
still: added after the folded ones, and only where they close no cycle, so an
alternative the table does not hold never displaces an exact or a folded
edge. Any table rename, within its schema too, releases the generated names
of its old table name and claims those of the new one, as the SQL Server
emitter renames them. Between two generated alternatives the offline order
cannot tell which one the table holds; that is the catalog's to say, and a
connected plan asks it (#1361, DEC-1366.1).
The rule is:

- An edge found only this way is added after every exact edge, and only if it
  closes no cycle.
- A cycle closed through it is never reported: `a -> B` beside `b -> A` is a
  valid pair on a case-sensitive database.
- So a fold that is wrong for the target database costs an order the plan did
  not need, and never refuses a plan. Refusing is left to the connected check,
  which asks the database (DEC-981.2).

Accent-insensitive collations are not folded offline, since the fold is case
only. Where they make two names one, the connected check still asks the
database.

<a id="dec-1316-1"></a>

**DEC-1316.1. An expression change that stops reading a column releases it in
the same plan: the column's retype or drop runs after the change (#1316).**
A plan that moves a generated column from reading `a` to reading `b`, and
retypes or drops `a`, was refused (DEC-1168.1). That took two plans: the
expression change first, then the retype or drop. It is one plan now.

- **Which columns the old expression read** is the catalog's answer: the
  `pg_depend` edges of the column's `pg_attrdef` row (`dependences`). It is
  exact.
- **Whether the new expression still reads one** is a question of text, which
  the planner does not parse (DECISIONS 174). It is answered by
  over-approximation, with the identifier scan rename impact already uses
  (`may_read`, DECISIONS 477). A new expression that names the column, even in
  a function or field of the same name, may still read it, and the retype or
  drop stays refused. A false yes costs a second plan; a false no would cost
  an apply that rolls back. Only the first is allowed. The text speaks the
  plan's names, so it is scanned for the input's catalog name and for the name
  the plan gives it after a rename.

A retype names its column as declared, after the plan's renames. A drop names
it by the catalog's own name, so only its table is reversed; a rename into the
freed name belongs to another column.

On a connected plan, `release_generated_inputs` moves the retype or drop of a
released column to right after the expression change that releases it. How it
finds that order is DEC-1391.1's: edges that do not depend on the order,
where this entry first described a pass of positional moves. A
retype takes along the default written for its new type, matched by uid. The
old type may refuse that default: measured on 18.6, `SET DEFAULT 'abc'` on an
`integer` is `invalid input syntax`. It also takes along another generated
column's expression change whose new text may read the column, found by the
same scan. Once that column reads it, the engine refuses the retype, and the
catalog knows only the old readers.

Those two rules can cycle. A generated column may release one retyped input
and start reading another while a second column does the reverse. Each must
then follow one retype and precede the other, and no order runs: a
cycle among the edges of DEC-1391.1. It refuses there, and names the
remedy: a plan of its own that first changes
those columns to expressions reading neither input. It
runs after the module passes, which may move that change past a function's
create, and before the checks that read the order (`drop_blockers`,
`generation_support`). Both checks then see the release first:
- `generation_support` exempts a retype or drop that a release precedes;
- `drop_blockers` counts `SET EXPRESSION` as replacing the `pg_attrdef` row, so
  the old row's edges go with it. Its internal owner, the column, stays. A
  replaced row does not ask for its owner to be dropped, which a removed one
  would. Nor does it reach through the owner to what depends on it: a view over
  the generated column still stands, and is no blocker.

A change between the drop and its release that takes the dropped column's
name, an `AddColumn` or a `RenameColumn` into it, needs the name free, and the
release needs the column still there. The plan is refused by name, with the
two-plan remedy. So is a retype that would move past anything the differ puts
after the column alterations: rows, keys and constraints, modules, roles and
grants. That happens only when its release follows a function the plan
creates. The release then sits after those changes (`after_the_rebuilds`), and
any of them may need the new type: a row may write a value only that type
accepts, and a function body may be checked against it. The retype cannot both
follow its release and precede them. A drop of another input, moved after its
own release, needs nothing of this column's type and does not hold it back.
A drop moved past a row the plan inserts into its table is refused the same
way when the input is `NOT NULL` with no default and no identity, and no
enabled row-level `BEFORE INSERT` trigger on its table could fill it. The
catalog reads this beside the generated column's edges. The row cannot write
a column the declaration drops, and the column refuses it while it stands. A
nullable or defaulted input lets the row in, and that plan applies. Where a
trigger may fill it, whether it does is left to the engine, inside the
apply's transaction (#1397).

Pinned by `a_released_input_is_retyped_or_dropped_after_its_release`
(`crates/pbps-cli/src/engine.rs`), `a_replaced_internal_member_keeps_its_owner`
(`crates/pbps-pg/src/drop_impact.rs`), and the live
`an_expression_change_releases_its_old_input_in_the_same_plan` and
`a_released_input_dropped_past_an_inserted_row_is_refused_only_when_required`
(`crates/pbps-cli/tests/flow_pg.rs`).

<a id="dec-1363-1"></a>

**DEC-1363.1. A nullability change on SQL Server takes down and puts back what
blocks it, as a type change does (#1363).** Measured on 17.0:

- Tightening to NOT NULL is refused (5074, 4922) by an index over the column,
  whether as a key, an `INCLUDE` column or in a filter's predicate, and by a
  UNIQUE constraint on it.
- Relaxing to NULL is refused by a filtered index whose predicate names the
  column, and by nothing else.
- A CHECK, either side of a foreign key and a DEFAULT block neither direction.

`Dialect::nullability_dependents` answers per direction, and
`recreate_retyped_dependents` turns the answer into the same visible drop and
add pairs a retype gets (DECISIONS 461). These are classes 2 and 13.

A nullability change folded into an `AlterColumnType` adds its dependents to
the type change's own. They are not already covered: a `varchar` widening
keeps its index alone, and is refused once it also tightens.

A filter is opaque text, so every filtered index of the table is rebuilt, as
for a type change (DEC-1169.2).

The issue assumed relaxing needs nothing. The filtered index is the one
exception the live engine showed.

Pinned by `a_nullability_change_rebuilds_what_the_dialect_says_blocks_it`
(`crates/pbps-diff/src/schema_diff.rs`), and by
`tightening_a_column_rebuilds_what_indexes_it_through_the_cli`
(`crates/pbps-cli/tests/flow.rs`) and
`tightening_nullability_is_refused_by_what_indexes_the_column`
(`crates/pbps-mssql/tests/live.rs`).

<a id="dec-1367-1"></a>

**DEC-1367.1. A tightening runs after the plan's rows on its table, and counts
the NULLs they leave (#1367).** A revision that makes a column NOT NULL may
also be what gives its NULLs a value: an `ensure` row that sets it, or an
`exact` table that deletes the row that held it. A tightening in class 9 ran
before those rows (classes 11 and 12) and met the old NULLs. Its probe counted
the NULLs stored now, so the plan was refused on both engines.

- **Order.** A tightening of a table whose rows the plan writes or deletes
  sorts at `(12, 2)`: after the deletes, and before the additions of class 13.
  A primary key is among those additions, and SQL Server refuses one over a
  nullable column. The direction is fixed. No row change needs the column NOT
  NULL first, and a declared row that leaves the column unset is refused at
  validation. A table without row changes keeps its tightening in class 9, so
  no other plan's order moves.
- **Split.** A tightening folded into a retype comes out of it on such a
  table. The retype keeps the column nullable, and an `AlterColumnNullability`
  follows the rows. This is the split DEC-1168.1 makes for a recomputed
  column. The column then carries two changes, and the dependents both bring
  down are merged (DEC-1363.1).
- **Probe.** The NOT NULL probe on such a table reads `rows_after`, the
  relation the key probes already read (DECISIONS 335). That relation is the
  stored rows, minus the plan's deletes, with its updates and inserts applied.
  A NULL row the plan leaves alone is still counted. A value no probe can
  spell leaves the change unchecked, never passed.

Pinned by `a_tightening_runs_after_the_rows_of_its_table` and
`a_split_tightening_keeps_the_dependents_of_its_retype`
(`crates/pbps-diff/src/schema_diff.rs`), and by the live
`a_tightening_follows_the_rows_that_fill_or_remove_its_nulls`
(`crates/pbps-cli/tests/flow_pg.rs`) and
`a_tightening_follows_the_rows_that_fill_or_remove_its_nulls_through_the_cli`
(`crates/pbps-cli/tests/flow.rs`).

<a id="dec-1366-1"></a>

**DEC-1366.1. A connected SQL Server plan orders its table renames from the
catalog: where the namespace walk refuses the differ's order, the other orders
of the renames are walked, and the first one it clears is the plan (#1366).**

*Amended by [DEC-1461.1](#dec-1461-1) and [DEC-1680.1](#dec-1680-1): a
module drop the computed edges placed among the drops moves only between what
those edges order it after and before.*
The differ orders renames and the drops that free their names from the
declarations alone (DEC-536.1, DEC-981.3). Some of what decides that order is
only in the target:

- a default adopted under a hand-chosen name (#1361);
- which of its generated names a default holds, the generated one or the
  fallback (DEC-981.1);
- an object the project does not record, at a target or at the name a
  transfer passes through (#1362);
- which spellings the collation reads as one name, which a case fold only
  guesses: on `Turkish_100_CI_AS`, `A` and `a` are one name and `I` and `i`
  are two.

Each guess the offline graph gained to cover one of these surfaced the next
(#1346). The namespace walk already simulates all of them from the catalog
read (DEC-981.2), but on its own it could only refuse. So connected planning
asks it for an order rather than a verdict:

- **Only table renames move**, among the drops of classes 2 and 6 and among
  one another. The drops keep their order, which already puts a foreign key's
  drop before the key or table it references. A drop claims no name, so no
  order a rename needs is one the drops would have to give up. Every other
  change keeps its place, after the renames and drops; so does every class
  DECISIONS 496 keeps (DEC-1366.2).
- **A drop on a renamed table is readdressed** to the name its table has where
  the drop now runs. The address is part of the typed, checksummed change
  (DECISIONS 496).
- **The search is depth first**, with the plan's own order tried first, so a
  plan the walk clears is left exactly as it was. A namespace state reached
  twice is walked once. A rename that can run is not always the one to run:
  a default it moves goes to its generated name when that is free and to its
  fallback otherwise, so running it early can park the default at a name a
  later rename claims. Only a whole order the walk clears is kept. After
  20,000 trials the plan is refused, saying another order may exist; the
  plans pbps meets need tens.
- **The read covers every order's claims**: the targets, each transfer's
  intermediate name, and the names a transfer carries each child to, which a
  second read asks once the first has found the children.
- **It runs last** among the passes that reorder a connected plan
  (`order_created_object_names`, after the module and generated-input passes),
  so the order it settles is the one the later checks read and the one saved.
  `apply` replays it.

An offline plan keeps the differ's order. It is a preview that is never
applied (SPEC 7.3), and its guesses stay, since without a catalog they are the
best order available. PostgreSQL is unchanged: identifiers compare exactly
there, and the names an index or key holds are declared. A column rename chain
within a table is ordered from the database's answer as well (DEC-1366.3).

Pinned by the unit tests in `crates/pbps-cli/src/object_order.rs`, and the
live `renames_only_the_catalog_can_order_apply_or_are_refused_at_plan`
(`crates/pbps-cli/tests/flow.rs`).

<a id="dec-1366-2"></a>

**DEC-1366.2. A name that only a change of a later class frees is refused at
`plan --db`, naming that change and the two-deployment remedy.** A column
rename (class 3) moves its generated default to the new column's name, so it
frees the old default name; a table rename (class 1) into that name needs the
column rename to run first. The classes DECISIONS 496 keeps do not allow that:
the column rename names its table by the name the table rename gives it.
Moving one change across the class line for this case would need its own
reasoning about every other change of both classes. The case is rare enough
not to justify that, and the plan has a direct remedy.

So the connected walk names the later change that frees a held name. Before
this, the walk said only that the name was held, and `sp_rename` would have
failed at apply otherwise. The remedy is to deploy the change that frees the
name in a plan of its own, then the rest. Two renames that each wait for the
other, such as a swap, get the same message: no order runs either first.

Pinned by `a_name_only_a_later_class_frees_is_refused_with_its_remedy` and
`a_swap_is_refused_as_two_changes_waiting_on_each_other`
(`crates/pbps-cli/src/object_order.rs`), and the live
`renames_only_the_catalog_can_order_apply_or_are_refused_at_plan`.

<a id="dec-1391-1"></a>

**DEC-1391.1. The release order of generated inputs comes from edges that do
not depend on the order, and a new reader of a dropped input is refused by
name.** DEC-1316.1 first ordered a released input's retype or drop by moving
it: to right after its release, taking along the changes found between the
two. Review found each move meeting another rule: the default for the new
type, a new reader of a retyped input, the same for a dropped one (#1391), and
two columns trading inputs, which looped until a repeat check stopped it.
Each was a fact about which generated column reads which column, decided by
where a change happened to sort (#1366).

These facts do not change with the order, so they are edges:

- each live reader's release, from `pg_depend`, comes before its input's
  retype or drop;
- a retype comes before the default written for its new type, matched by uid;
- a retype comes before any other generated column's expression change whose
  new text may read the column (`may_read`, over-approximated as DEC-1316.1
  says). The engine refuses a retype once that column reads it.

A change runs where the differ put it unless an edge holds it back. Then it
runs right after the last change it waits for, so nothing moves earlier than
the differ put it. The text speaks the plan's names, so where the plan
renames an input and gives its catalog name to another column, that name in a
new text reads the other column: it neither keeps the input unreleased nor
makes a new reader of it (review of #1424). A change held back is checked
against what it passes, as
before: a column's name taken before its drop runs, and a row, key or module
that may need the new type before its retype runs. Changes left waiting on
one another form a cycle, and the plan is refused naming them. The repeat
check is gone with the moves.

A dropped column that another generated column's new text may read has no
order. Once that column reads it, the drop is refused. Before that, its
expression names a column that is gone. So the plan is refused naming the
reader, with a two-plan remedy, unless the plan gives the name to a new
column, which the text then reads. A generated column the plan adds is such a reader
too (#1425): it reads its input from the moment it exists, and the differ
drops the input first. Only a drop looks at it, since the differ adds a
generated column after every column alteration, a retype among them
(DEC-1168.1). Before this, a reader the differ sorted
ahead of the release was passed over, and `DROP COLUMN` failed at apply. A new
reader sorted ahead of the retype it must follow is now held back too, where
the moves only looked between the retype and its release.

Pinned by `a_released_input_is_retyped_or_dropped_after_its_release`
(`crates/pbps-cli/src/engine.rs`) and the live
`a_new_reader_of_a_dropped_input_is_refused_before_anything_runs` and
`an_expression_change_releases_its_old_input_in_the_same_plan`
(`crates/pbps-cli/tests/flow_pg.rs`).

<a id="dec-1366-3"></a>

**DEC-1366.3. A connected SQL Server plan orders each table's column renames by
which names the database's collation reads as one.** The differ links a column
rename chain through names equal after lower-casing (DEC-981.3, DEC-541.1), and
keeps a folded edge only where it closes no cycle. A Rust case fold is not the
target's collation. On `Turkish_100_CI_AS`, `A` and `a` are one name and `I`
and `i` are two. So for `I -> a` beside `A -> i`, the fold links both pairs,
and the edge it keeps may be the false `I`/`i` one. `sp_rename` then fails
mid-apply with Msg 15335. Nothing connected checked column names before this.

So before the `sys.objects` walk, `plan --db` asks the database which of the
renamed columns' names are one, for each table that renames two or more of its
columns (`column_names_alike`, under `CATALOG_DEFAULT`, as
`tables_reusing_a_column_name` compares). A rename into a name then runs after
the rename that vacates that name, under the collation as under the exact
spelling. The renames keep the positions the differ gave them and only trade
them, so an order the differ already got right stays exactly as it was. The
walk runs after them, since a column rename moves a generated default
(DEC-981.1).

Renames that wait on one another under the collation have no order on that
database. `a -> B` beside `b -> A` is the case-insensitive swap. The plan is
refused naming them, with the remedy: rename one through a name nothing uses,
in a plan of its own first. On a case-sensitive database the same pair is four
names and applies. An offline plan keeps the fold, which is a preview's best
guess (SPEC 7.3).

Pinned by `the_databases_alike_column_names_order_a_rename_chain` and
`column_renames_trading_names_under_the_collation_are_refused`
(`crates/pbps-cli/src/object_order.rs`), and the Turkish column rounds of the
live `renames_only_the_catalog_can_order_apply_or_are_refused_at_plan`.

<a id="dec-1174-1"></a>

**DEC-1174.1. A SQL Server computed column is a part of its table, not a
column: declared under `computed:`, changed by a drop and an add, and
refused by name where a change would need it out of the way (#1174).**

*Amended by [DEC-1460.1](#dec-1460-1): on a connected plan the catalog's
edges, not this entry's text screen, judge a computed column that stands
throughout.*

Measured on 17.0.4075.5:

- The engine infers a computed column's type and nullability:
  `CONCAT(b,'-',a)` reads back as `varchar(23)` NOT NULL.
- `ALTER COLUMN … AS` is a syntax error (156). `ADD|DROP PERSISTED` alone
  changes in place.
- A computed column cannot be written (271).
- While it stands, the engine refuses each of these:

  | Change | Error |
  |---|---|
  | dropping it while an index or check is over it | 4922 |
  | renaming a column it reads | 15336 |
  | dropping, retyping, recollating or changing the nullability of a column it reads | 4922 |
  | `ALTER FUNCTION` on a function it calls, even without SCHEMABINDING | 3729 |

**The model.** `Table::computed` maps a name to `{expression, persisted,
not_null}`. It is beside `columns`, so neither can hold what only the other
has:

- A computed column has no type to declare, which would be a second source
  of truth for what the engine infers.
- It is never one of `row_columns`, so no reference row can write it.

PostgreSQL's generated columns (DEC-1168.1) declare their type and keep
`generated:`; PostgreSQL refuses `computed:`. Leon chose this shape over an
optional `type` on `Column` and over a required one compared with the
read-back.

**NOT NULL.** `not_null` is held only where it is declared. The engine
reports `is_nullable = 0` for a declared `PERSISTED NOT NULL` and for an
expression that is never NULL alike, so a read-back holds `not_null` wherever
a persisted column is not nullable. A declaration matches a read-back when
the expression and persistence are equal and the read-back is NOT NULL
wherever the declaration says so (`ComputedColumn::declares`). Re-declaring
NOT NULL on a never-NULL expression is harmless, and dropping the flag from
a declaration does not remove a constraint the engine holds.

**Changes.** `AddComputedColumn` and `DropComputedColumn` are the only
changes. An expression or persistence change is both, so the column moves to
the end of its table, which schema equality already ignores. With no uid, a
renamed computed column is the same pair under two names. In the ordering,
both act as a part does, an index's place in the drift check included:

- The drop is at (2, 4), after the index, unique and check drops of class 2
  and before every rename, drop or retype of what it reads.
- The add is at (9, 3), after the columns it reads reach their final type and
  before the class-13 additions over it.
- The indexes, uniques, checks and filtered indexes over a computed column
  that is dropped and re-added are rebuilt around it, through
  `recreate_retyped_dependents`, as around a retype (DECISIONS 461). So are
  those over a name that passes between an ordinary and a computed column in
  either direction: a column drop and a computed add, or a computed drop and
  a column add.
- In the connected scheduler of DEC-1366.1, its drop is a drop on a table, as
  an index's is. It is addressed by the table's name at the point where it
  runs.
- A module drop of a function a computed column calls, where the plan
  removes that computed column, runs after the removal. The connected plan
  moves it by the catalog's own edges (DEC-1431.1); the differ moves nothing
  for it.

The drop is `destructive`, as an index drop is: the values are derived, but
the object is gone. The add carries no risk. A persisted add is unchecked in
the pre-flight, and a key probe over a computed column the plan adds is
unchecked, not counted over the values the old expression stored.

**Refused by name, offline** (`DiffError::ComputedInputChanged`,
`ComputedFunctionChanged`). A standing computed column is one that is there
before the plan and that the plan neither drops nor adds. A change is both.
One the plan adds, new or again, comes at (9, 3), after every input change.

- A plan is refused that renames, drops, retypes or changes the nullability
  of a column a standing computed column may read (#1420).
- So is a plan that alters or drops a module a computed column may call,
  where the column stands or is added again in the same plan: either way it
  calls the module when the module changes (#1421). Only one the plan drops
  for good is out of the way first, with the module's drop moved after it.
- A plan that drops a computed column under a schema-bound module that
  reads it (4922) is refused by the connected plan, by
  `sys.sql_modules.is_schema_bound` (DEC-1431.1). The word in a module's
  text is no proof of the clause (#1439).
- So is a computed column that may call a module the same plan creates,
  whether by `ADD` or inside a `CREATE TABLE` (#1421). The module is created
  in class 14, after the table (7) and the column (9).

"May" is `Dialect::may_name`, the over-approximation of DEC-1316.1 applied to
code only and ignoring case: under a case-insensitive collation `A2` reads
`a2`, and the engine stores `[a2]`. Only a function module is matched against
an expression, for a move and for a refusal alike: a computed column calls
nothing else, so a view or procedure that shares a name the expression uses is
never what it calls. It is matched by its schema-qualified name
(`Dialect::may_name_qualified`), because SQL Server calls a scalar function
only by a two-part name, so `x.f` is not taken for `dbo.f`. Ordering by text
is the class DEC-1431.1 replaces with the catalog's own edges on a connected
plan; the offline refusals stay as a screen. It looks for a delimited name's escaped
spelling too: `a]b` is stored as `[a]]b]`. Its case fold can only make more
names equal. `İ` folds to `i` without the combining dot, and `ı` to `i`,
because a Turkish collation binds `[i]` to `İ`. Accent-, width- and
kana-insensitive equivalences are a collation's, which no textual fold
closes. The connected plan answers them with the catalog's own edges
(DEC-1431.1, #1426). A key over a computed column is
refused by validation (#1419).

**Drift.** The drift check compares computed columns as named parts, and holds a
plan's add to its persistence and to a declared NOT NULL. That includes the
computed columns inside a `CREATE TABLE`, which no separate change carries. One
another session adds or removes after the create is movement (SPEC §7.6).

**Pull.** `sys.computed_columns` gives the definition, unwrapped as a check's
is, and `is_persisted`. A definition the reader may not see stays a
limitation by name, never an ordinary column. Expressions are tracked in
`DeclaredExpressions::computed`, so the engine's respelling is no change.

Pinned by:

- `a_computed_column_change_is_a_drop_and_an_add_around_its_index` and
  `a_standing_computed_column_refuses_a_change_to_what_it_reads`
  (`crates/pbps-diff/src/schema_diff.rs`);
- `a_computed_column_is_read_into_its_own_section`,
  `a_computed_column_is_validated_as_its_own_kind` and
  `a_computed_column_is_created_added_and_dropped_as_declared`
  (`crates/pbps-mssql`);
- `may_name_reads_code_not_literals_and_ignores_case` (`crates/pbps-dialect`);
- the live `computed_columns_round_trip_and_change_through_the_cli`
  (`crates/pbps-cli/tests/flow.rs`).

<a id="dec-1431-1"></a>

**DEC-1431.1. A connected SQL Server plan orders and refuses computed columns
by the catalog's own expression edges, not by text (#1431; absorbs #1426,
#1432, #1437, #1439).**

*Amended by [DEC-1462.1](#dec-1462-1): the edges are read as complete only
once no referrer of what the plan changes is hidden from the login.*

**Context.** DEC-1174.1 decided offline, by text, which column a computed
column reads and which function it calls. A text match answers by spelling,
and #1423's review found it wrong in one shape after another: `dbo.f` for
`x.f`, a view sharing a column's name, `[cafe]` binding `café` under an
accent-insensitive collation, `f]x` stored as `[f]]x]`, and the word
`schemabinding` taken for the clause. Each was patched, and each patch had a
next case.

**Decision.** A connected SQL Server plan reads
`sys.sql_expression_dependencies` for the tables and modules it touches
(`pbps_mssql::catalog::expression_edges`). Each edge is the engine's own
binding, by object id: computed column to column, computed column to
function, and module to what it is bound to, with
`sys.sql_modules.is_schema_bound`. From those edges, in
`order_computed_by_edges`, after `release_generated_inputs` and before the
rename walk of DEC-1366.1:

- A function's drop moves to right after the last change that removes a
  computed column calling it: the column's drop, or its table's (3729
  otherwise). A drop of something a moved drop is schema-bound to, a
  function or a table, moves after it (#1432).
- Refused by name: a rename, drop, retype or nullability change of a column a
  standing computed column reads (15336, 4922); an alter or drop of a
  function a standing computed column calls (3729); a computed column's drop
  under a schema-bound module the plan leaves standing (4922). A column the
  plan drops and adds again is not standing: its edge is the old
  expression's, which is gone before the function changes. What the new
  expression calls has no edge yet, and the differ's screen reads it.

The pass matches the plan's names to the edges' under the catalog's own
collation (`column_names_alike`), not a case fold: a case-sensitive database
keeps `A` and `a` apart, and an accent-insensitive one joins `cafe` and
`café`.

The differ keeps its over-approximating refusals as an offline screen, where
a false yes costs a second plan. It no longer moves a function's drop, and it
no longer refuses on the word `schemabinding`. An offline plan is never
applied (SPEC §7.3), so its order is not the one that runs.

**Why not keep patching the text match.** The cases are as many as a
collation's equivalences and the forms a name can take. The engine already
resolved each name when it stored the text, so asking it closes the class.

**Why no second check at apply.** The edges follow from tables, computed
columns and module text, which the plan's drift check already holds the
database to (SPEC §7.6). A database where they changed is drift.

**Measured** on SQL Server 17.0: every edge from a computed column to a column
or function names the column exactly (`café`, not `[cafe]`) and the function
with its schema, with `is_schema_bound_reference = 1`; a module's edges name
tables, functions and columns it reads.

**Tests.** `a_function_drop_follows_the_removal_of_what_calls_it`,
`what_a_released_function_is_bound_to_follows_it`,
`the_edges_refuse_what_the_engine_would` (`crates/pbps-cli`); the live
`computed_function_drops_follow_the_catalogs_edges` and
`the_catalogs_edges_refuse_what_the_engine_would`
(`crates/pbps-cli/tests/flow.rs`).

<a id="dec-1444-1"></a>

**DEC-1444.1. A PostgreSQL table declares its replica identity under
`replica_identity:`, and a plan sets it where it changes and wherever the
plan re-adds the index it names (#1444).**

Measured on 16.15 and 18.6, alike:

- `pg_class.relreplident` is `d`, `f`, `n` or `i`; for `i`,
  `pg_index.indisreplident` marks the index, which may be a primary key's.
- `USING INDEX` refuses a partial index and one over a nullable column.
- `DROP INDEX` of the identity's index succeeds, and leaves `relreplident =
  'i'` with no index marked: the table identifies no row. A rebuilt index
  (drop and create) is therefore not the identity until it is set again. A
  retype that rebuilds the index in place keeps it.

**Model.** `Table::replica_identity`, `None` for the default: `full`,
`nothing`, `primary_key`, `{unique: <name>}` or `{index: <name>}`. One
selector naming the owner of the index by kind, as `clustered` does
(DEC-1178.1). `primary_key` is held apart from the default because the
catalog holds it apart, although it identifies the same rows while the key
stands. Validation refuses an identity on nothing, on a non-unique, partial or
expression index, and on nullable columns. SQL Server refuses the key.

**Plan.** `SetReplicaIdentity { uid, table, to }`, planned where the declared
identity differs from the database's, and wherever the plan adds the object
whose index it names, new or rebuilt by any pass of the differ. Two places:

- First, at (0, 1) and under the table's old name, where the table can take
  the target as it stands: every target the plan does not add, when the
  columns it is over are NOT NULL already. That is before the drops of class
  2, so an identity moved off an index the plan drops never leaves the table
  identifying no row.
- Otherwise last in class 13, after the index it names and after the NOT NULL
  of class 9. Where the plan drops the old identity's index too — a rebuild,
  or a move to a new index — `FULL` is set first, at (0, 1): every table can
  take it, so no read between the drop and the final setting finds the table
  identifying no row. The reader leaves such a table out as unreadable, so a
  staged checkpoint there could not be resumed (#1467 review).

A created table sets it as its `CREATE`'s last statement, after its indexes;
where the resolver splits the indexes out of the `CREATE`, in the plan and in
its scratch reconstruction, an identity on one of them is split out after
them, and the created table is held to that split setting (#1467 review). The resolver's rule ordering an index
against its table's other changes would put the identity before every add
and after every drop, so the identity is exempt from it and keeps the
differ's order.

The primary key's index is found by a `DO` block when the statement runs, as
an unnamed key's drop is: a pulled key carries no name, and the server names
an unnamed one `_pkey` or `_pkey1`.

**No risk class.** The identity decides what logical replication carries to
name an old row, which is neither a row nor an access. `nothing` on a
published table makes later replicated `UPDATE`s and `DELETE`s fail, which is
the publication's to manage, and pbps does not manage publications.

**Read.** A table is held whatever its identity, except one whose `USING
INDEX` names no index: that is not `nothing`, which someone chose, and no
declaration spells it, so the table is left out and named. An identity on an
index the pull leaves out is named too, and never read as the default. The
index's owner is a primary key or unique constraint only: a foreign key's
`conindid` is the index it references, which on a self-referencing table is
the table's own key (#1467 review).

**Drift.** A touched table's identity that changes across an apply is
movement unless the plan sets it. Where it does, any value mid-run is the plan
in progress, and once the run is whole it must be the last value the plan
sets: another session's after the plan's is movement (#1467 review). That
value is found by the table's uid, not by a name a setting ran under, which
two tables share in a handoff (`a` to `b` while `b` goes to `c`). A created
table is held to its declared identity once it shows one or the run is whole.

Tests:

- `a_replica_identity_must_name_an_index_postgres_takes` (`crates/pbps-model`);
- `every_replica_identity_round_trips`, `an_unknown_replica_identity_is_rejected`
  (`crates/pbps-load`);
- `a_replica_identity_is_set_before_its_old_index_goes_and_after_its_new_one_comes`,
  `splitting_table_creation_sets_an_index_identity_after_its_index`,
  `a_replica_identity_keeps_its_order_against_its_tables_indexes`
  (`crates/pbps-diff`);
- `every_replica_identity_spells_its_statement`,
  `a_replica_identity_is_read_as_the_object_owning_its_index` (`crates/pbps-pg`);
- `a_replica_identity_is_refused_on_sql_server` (`crates/pbps-mssql`);
- `a_replica_identity_moved_by_someone_else_is_movement` (`crates/pbps-cli`);
- the live `every_replica_identity_round_trips_and_moves_as_a_typed_plan`
  (`crates/pbps-pg/tests/live.rs`, on 16 and 18) and
  `a_replica_identity_moves_to_a_new_index_through_the_cli`
  (`crates/pbps-cli/tests/flow_pg.rs`).

<a id="dec-1441-1"></a>

**DEC-1441.1. A PostgreSQL table declares its heap storage parameters under
`storage_parameters:`, from a closed list, each held in one canonical
spelling (#1441).**

Measured on 16.15 and 18.6, alike:

- `pg_class.reloptions` keeps the spelling it was given, and the engine
  parses it with C's rules: booleans by `parse_bool` (`of` is false, `o` is
  refused), integers by `strtol(…, 0)` (`070` is octal 56, `0x14` is 20,
  `08` is refused) and, where that stops at `.` or `e`, again as a real
  rounded half to even (`70.5` and `7e1` are 70), reals by `strtod`, which
  refuses an underflow (`1e-320`) rather than reading 0, and
  `vacuum_index_cleanup` takes `auto` or a whole boolean word in any case.
- `user_catalog_table`, set or reset, takes `AccessExclusiveLock`; every
  other listed parameter takes `ShareUpdateExclusiveLock`.
- Out-of-range values and unknown names are refused by the engine.
- `toast.*` parameters live on the TOAST relation's `reloptions`, without
  the prefix, and a table with no TOAST relation discards them silently.

**Model.** `Table::storage_parameters`, a map from a closed list of heap
parameters (`pbps_model::storage::TABLE_PARAMETERS`) to each value's
canonical spelling: `true`/`false`, a decimal integer, the shortest decimal
of a real, `auto`/`on`/`off`. Both sides are put in it by the engine's own
rules (`storage::canonical`): the loader for the declaration, the reader for
`reloptions`. So a respelling is no change, and text is never compared. Two
parameters are 18's; a 16 server refuses them when the plan runs, inside its
transaction. SQL Server refuses the key.

**Plan.** A created table takes them in its `CREATE` (`WITH (…)`). A change
is one `SetStorageParameters`, one `ALTER TABLE … SET (…), RESET (…)`, with
only what differs; a parameter left alone is not restated. One statement, so
a staged read never finds half of it. Class 10, with the metadata: no
statement reads one, and it runs under the table's final name. No risk
class: none rewrites the table. Its cost estimate rebuilds and reads
nothing, and names the strongest lock among its parameters (#1477 review).

**Read.** What the model cannot declare is named, never dropped: a name
outside the list, a value the engine's rules read but this reader cannot
spell (a hexadecimal real), and any `toast.*` parameter. Each is a
limitation of its table, which keeps the table out of every command, so no
plan overwrites what it did not read.

**Why not `toast.*`.** A declared one on a table without a TOAST relation
would be discarded by the engine and planned again by every run. Holding it
needs a check that the table has one, which is follow-up scope.

**Drift.** A touched table's parameters that change across an apply are
movement unless the plan sets them; where it does, the before-read with the
plan's `set` and `reset` applied is held once the run is whole, by the
table's uid, as the replica identity is (DEC-1444.1). A created table is held
to its `CREATE` from the first read that finds it.

Tests:

- `every_spelling_the_engine_reads_alike_is_one_value`,
  `a_name_or_value_the_engine_would_not_take_is_refused`,
  `a_storage_parameter_must_be_listed_and_canonical` (`crates/pbps-model`);
- `storage_parameters_read_back_canonical_and_round_trip` (`crates/pbps-load`);
- `storage_parameters_set_what_differs_and_reset_what_goes` (`crates/pbps-diff`);
- `storage_parameters_are_one_statement_and_part_of_create`,
  `storage_parameters_are_read_canonical_and_the_rest_is_named` (`crates/pbps-pg`);
- `storage_parameters_are_refused_on_sql_server` (`crates/pbps-mssql`);
- `storage_parameters_moved_by_someone_else_are_movement` (`crates/pbps-cli`);
- the live `storage_parameters_round_trip_and_change_as_a_typed_plan`
  (`crates/pbps-pg/tests/live.rs`, on 16 and 18) and
  `storage_parameters_change_through_the_cli`
  (`crates/pbps-cli/tests/flow_pg.rs`).

<a id="dec-1442-1"></a>

**DEC-1442.1. A PostgreSQL index, primary key and unique constraint declare
their index's storage parameters, from a per-method list, and a change to
them alone is made in place (#1442).**

Measured on 16.15 and 18.6, alike:

- A B-tree index takes `fillfactor` and `deduplicate_items`; a GIN index
  `fastupdate` and `gin_pending_list_limit`; each refuses the other's. A key
  and a unique constraint take theirs in the constraint clause (`… PRIMARY
  KEY (id) WITH (fillfactor = 70)`).
- `reloptions` keeps the spelling given, parsed by the engine's rules
  (DEC-1441.1).
- **Every one changes in place.** `ALTER INDEX … SET (…), RESET (…)` leaves
  `relfilenode` unchanged, on a key's and a unique constraint's index too. No
  supported parameter needs a rebuild.
- The lock is on the index alone: `ShareUpdateExclusiveLock` for a B-tree's,
  `AccessExclusiveLock` for a GIN index's, which holds every write to the
  table, since each writes the index.

**Model.** `storage_parameters` on `Index`, `PrimaryKey` and
`UniqueConstraint`, canonical as a table's are, by the index's method
(`storage::canonical_index`); a key's and a unique constraint's index is a
B-tree. YAML: in an index's block; in a key's mapping form, beside an
optional `name:`; and in a unique constraint's mapping form, `{columns: […],
storage_parameters: {…}}`, its column list staying the plain form. Those two
forms are read by hand rather than as an untagged enum, which would read a
column named `n`, `y` or `on` as a boolean.

**Plan.** A part is compared without its parameters to decide a rebuild; a
difference in them alone is one `SetIndexStorageParameters`, `ALTER INDEX …
SET (…), RESET (…)`, in class 10, with an estimate that reads nothing and
names the method's lock. The key's index is found by a `DO` block when it
runs, as its drop is, since a declared key need not be named. A part rebuilt
for its definition carries its declared parameters in its `CREATE`, so none
is lost on recreate, and a parameter change for a part the plan rebuilds is
dropped, whichever pass rebuilt it: the differ's, or a rebuild woven around a
function (#1483 review).

**Read.** From each index's `reloptions`, the key's and a unique
constraint's through `conindid`. A name outside its method's list, or a value
this reader cannot spell, is a named limitation. An index of a method the
model does not hold (GiST's `buffering`) is one already.

**Drift.** A planned change excuses its part, as an index change does, and
the whole part is held once the run is whole to the before-read with only
the parameter change applied: dropped, or recreated under its name with
another definition, after the plan's `ALTER INDEX`, it is movement. Mid-run
it is held to either side of that statement, so no staged checkpoint records
another definition for the next read to compare against (#1483 review). An
index, key or unique constraint the plan adds, alone or in a `CREATE`, is
held to its declared parameters too, as to the rest of its definition.

Tests: `an_index_takes_its_own_methods_parameters`,
`an_index_parameter_must_be_its_methods` (`crates/pbps-model`);
`index_storage_parameters_round_trip_in_every_form`,
`a_boolean_looking_column_is_a_column_in_every_key_form` (`crates/pbps-load`);
`index_parameters_change_in_place_and_ride_a_rebuild` (`crates/pbps-diff`);
`index_storage_parameters_are_in_create_and_alter_index`,
`index_storage_parameters_are_read_by_the_indexs_method`,
`an_index_parameter_change_takes_its_methods_lock` (`crates/pbps-pg`);
`storage_parameters_are_refused_on_sql_server` (`crates/pbps-mssql`);
`index_storage_parameters_the_plan_sets_are_held_at_the_close`
(`crates/pbps-cli`); the live
`index_storage_parameters_round_trip_and_change_in_place` (on 16 and 18) and
`index_storage_parameters_change_in_place_through_the_cli`.

<a id="dec-1443-1"></a>

**DEC-1443.1. A PostgreSQL table declares `unlogged: true`, and a switch
between permanent and unlogged is one risk-classified change ordered by the
foreign keys between the tables it switches (#1443).**

Measured on 16.15 and 18.6, alike:

- `CREATE UNLOGGED TABLE` makes the table, its indexes and the sequence behind
  an identity or `serial` column unlogged; a switch carries the sequence too.
- `ALTER TABLE … SET LOGGED` and `SET UNLOGGED` rewrite the table and its
  indexes (a new `relfilenode`) under `AccessExclusiveLock`, either way.
- A permanent table may not reference an unlogged one; an unlogged one may
  reference a permanent one, and a self-reference is fine. So, switched
  together, the referencing table goes unlogged first and the referenced one
  logged first; the other way round is refused (`could not change table "pa"
  to unlogged because it references logged table "ch"`).

**Model.** `Table::unlogged`, `false` for a permanent table. A permanent table
declaring a foreign key to an unlogged one is refused by name
(`DiffError::PermanentReferencesUnlogged`). SQL Server refuses the key.

**Plan.** A created table is `CREATE UNLOGGED TABLE`. A switch is one
`SetTablePersistence`, `ALTER TABLE … SET LOGGED/UNLOGGED`, in class 9: after
the foreign-key drops of class 2 and before the adds of 13, so only the keys
that stand are checked. Inside the class it is ordered by each table's depth
in the declared foreign-key graph, ascending to logged and descending to
unlogged. Tables that reference each other in a cycle have no such order,
since whichever switches first breaks a key of the other, so the keys inside
the cycle are dropped before the switches and added back after them; a valid
declaration gives a cycle one persistence, so its tables switch together
(#1488 review). Its estimate is a rewrite that reads every row under
`AccessExclusiveLock`.

**Risk.** To unlogged is `destructive`: from then on a crash or an unclean
shutdown empties the table, and a standby never has its rows. To logged
carries none.

**Read.** `relpersistence = 'u'` is held; a temporary table stays a
limitation, and the ledger's own tables stay refused when unlogged (#836).

**Drift.** A touched table's persistence is held to the before-read unless the
plan switches it, and then to the plan's value once the run is whole, by uid;
a created table to its `CREATE`.

Tests: `an_unlogged_table_round_trips_and_permanence_writes_nothing`
(`crates/pbps-load`); `persistence_switches_follow_the_foreign_keys`
(`crates/pbps-diff`); `persistence_is_created_and_switched`,
`a_persistence_switch_is_a_rewrite_under_access_exclusive`,
`an_unlogged_table_is_read_as_unlogged` (`crates/pbps-pg`);
`storage_parameters_are_refused_on_sql_server` (`crates/pbps-mssql`);
`a_persistence_switch_by_someone_else_is_movement` (`crates/pbps-cli`); the
live `unlogged_tables_round_trip_and_switch_in_foreign_key_order` (on 16 and
18) and `an_unlogged_table_switches_through_the_cli_behind_its_risk`.

<a id="dec-1176-1"></a>

**DEC-1176.1. A SQL Server system-versioned table and its history are one
table of the model, declared under `system_time:`. Only the history layout
the engine builds is read, and until #1177 every change to such a table is
refused (#1176).**

*Amended by [DEC-1177.1](#dec-1177-1): the blanket change refusal is lifted
for adding a nullable column; every other change to the pair stays refused.*

Measured on 17.0.4075.5, Developer and Express editions:

- `CREATE TABLE … WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = h))` builds
  `h` with one clustered, non-unique index `ix_<h>` on `(end, start)`. It is
  compressed PAGE on Developer and NONE on Express, which does take PAGE when
  asked.
- Without `HISTORY_TABLE`, the engine names the history
  `MSSQL_TemporalHistoryFor_<object_id>`, a name a recreated table does not
  get.
- `SET (SYSTEM_VERSIONING = OFF)` keeps the period, and the history becomes an
  ordinary table.
- Given an existing table whose columns match, `HISTORY_TABLE` adopts it as
  the history, with its rows and its layout, instead of refusing.
- A history table takes a default constraint and further indexes. It refuses
  a CHECK constraint (13564) and a trigger (13569).
- A period column must be `datetime2` (13501). It may have a default.
- A system-versioned table must have a primary key (13553); a period alone
  needs none.

**The engine's temporal limitations, audited once against 17.0** (#1501
review):

| Limitation | On 17.0 | pbps |
|---|---|---|
| No primary key on a versioned table | refused (13553) | validation refuses it |
| Period columns of two precisions (an omitted one is 7) | refused (13513) | validation refuses it |
| A history name over 124 characters | its `ix_` index name is cut at 127 | validation refuses it |
| An INSTEAD OF trigger on a versioned table | refused (13569) | validation refuses it |
| A foreign key to a history table (which takes no key: 13558, 13583, 13741) | refused (13565) | validation refuses it (#1513); one to a spelling the database's collation reads as the history is refused when connected (#1625, DEC-1243.1) |
| An AFTER trigger on it, or either kind with a period alone | accepted | held |
| A cascading foreign key from or to a versioned table | accepted | held; a key from one is refused when connected to 2016, which refuses it (#1502) |
| A finite history retention | accepted (2017 added it) | held; refused when connected to 2016, which has none (#1502) |
| A computed, identity, `xml`, `(max)` or `ntext` column | accepted | held as for any table |
| A sparse or FILESTREAM column | refused (11418) | outside the model |
| A history table's constraints, triggers or own layout | see above | the pair is left out |
| TRUNCATE, DROP, and changes to the period or the history | refused or rewrites history | every change refused until #1177 |
- History is kept for at most 1000 years in any unit (365242 days, 52177
  weeks, 12000 months, 1000 years; 13749 beyond, found by bisection), so
  validation refuses a longer retention.

**The model.** Leon chose all three design points on the issue.

- `Table::system_time` holds `start` and `end`, each naming a column in
  `columns:`, which keeps its type, nullability and place. `hidden` covers both
  period columns. `versioning: {history, retention}` is absent for a period
  alone, which is a state the engine has, so a pair read with versioning off
  shows as a difference rather than as a missing table.
- The history has no uid. It is a property of its table. Its name is always
  written out, the engine's own choice included (with an onboarding notice),
  so a rebuild keeps it.
- No row writes a period column, so `data:` on such a table is refused.
- PostgreSQL refuses `system_time`.

**The reader holds the engine's history layout only.** It compares the same
fields it reads for an ordinary index:

- exactly one index, named `ix_<history>`;
- clustered, non-unique, unfiltered, enabled and unpartitioned;
- keys `(end ASC, start ASC)` and nothing included;
- no key, check or foreign-key constraint, and no default, identity or
  computed column;
- columns that mirror the table's, in order.

Anything else leaves the pair out, both tables named. Compression is not held,
and PAGE and NONE both count as the default. The edition decides between them,
and an ordinary table's compression is not read either. ROW, columnstore, or
a mix across partitions stays a limitation.

**The reader fails closed.** Each of these is a limitation, never an ordinary
table or a default:

- a history it cannot see;
- a retention it cannot read;
- a `generated_always_type` other than a period's 1 and 2;
- a hidden column outside the period;
- one period column hidden and the other not.

A module bound to the history stays out with it, and a grant on the history
is reported as one on an object outside the model.

**The history's name** takes a place in the schema's namespace although no
declaration lists it:

- validation refuses another history or any object the declaration puts in
  that namespace: a table, a module, or a named constraint. A generated
  default's names are not reserved, because `CREATE TABLE` takes only the first
  and only a later rename the fallback. A default already at either is the
  connected walk's, and the plan's own creation fails safely in its
  transaction;
- `plan --db` reads it and refuses an occupant, through the `sys.objects`
  walk;
- `bootstrap` refuses an occupant before anything runs, since the engine
  would adopt a matching one;
- `apply` asks the same under the lock, before anything runs, for a table made
  there since the plan was computed. A staged run asks when it starts, not on
  a resume, whose own earlier statement created the history;
- validation refuses the ledger's own table names for it, as for a table;
- `doctor` asks for its schema, and bootstrap holds that schema's spelling to
  the database's, as it does a table's.

Every place that lists what a declaration puts in the database was audited
for the history once (#1501 review). The places above are the ones that need
it. The ids file, the managed scope and declared grants do not: the history
has no identity, and pbps declares no grant on it.

**Creation never adopts.** `HISTORY_TABLE = <name>` would take an existing
table that matches. No check before the statement can close the window in
which another session makes one, and the creation timestamps cannot tell the
two apart: in a tight loop, 169 of 200 fresh histories had their table's
`create_date`, which is a `datetime`. So pbps does not use `HISTORY_TABLE`.
It creates the table with versioning on and lets the engine name the history
`MSSQL_TemporalHistoryFor_<object_id>`, a name that belongs to the new table
and that nothing can hold in the table's own schema. In the same batch it then
renames the history and its `ix_` index to the declared names. A history
declared in another schema could meet an object of exactly the engine's name
there, so it is first renamed to a name made from a fresh GUID, then moved,
then renamed (#1512). The engine accepts the renames and the transfer while
versioning is on, in one transaction. A
declared name that is taken fails the rename (15335), and the plan rolls back
with it. The `CREATE` and the renames are one transaction of their own, which
nests in a transactional apply, so a staged apply, whose statements commit one
by one, cannot leave the table behind without its checkpoint. The checks before the statements still give a taken name a refusal
that names it. The engine cuts the index name at 127 characters, so a history
name longer than 124 characters is refused.

**Changes.** Creating the table is one statement, so the engine builds the
history. Every other change to a table with `system_time` on either side is
refused by name until #1177, which admits the first one (DEC-1177.1). This covers:

- a difference in `system_time` itself, which no change carries and which
  would otherwise plan nothing;
- dropping the table, which the engine refuses (13552);
- renaming it;
- every column, constraint and index change. Some succeed with history side
  effects: DROP COLUMN deletes the column's history, and ADD NOT NULL with a
  default writes into every history row.

A grant or a trigger on the table, and a change to another table referencing
it, are not changes to the pair.

<a id="dec-1177-1"></a>

**DEC-1177.1. The one change admitted to a table with `system_time` is adding
a nullable column; every other change is still refused, and the refusal names
each one (#1177).**

Measured on 17.0.4075.5, on a populated versioned table:

- `ALTER TABLE … ADD <column> NULL`, with or without a default, adds the column
  to the history as well, in place. Both sides are nullable, and every
  existing row of both reads NULL.
- The history gains no default constraint, versioning stays on, and the
  retention is unchanged.
- Every history row keeps its values and its period. A schema-bound view over
  the table is undisturbed.
- No toggle of versioning is involved, so none of the OFF/ON choreography the
  feasibility review measured is admitted.
- The `ADD` needs ALTER on the table's schema and on the history's, not CONTROL
  on either table: a login holding no CONTROL adds the column to both, and one
  without ALTER on the history's schema is refused (1088). `doctor` asks for
  ALTER on the history's schema, as a managed one (DEC-1176.1).

That is the whole of what is admitted: an `AddColumn` whose column is nullable,
on a table that keeps its `system_time`. A period column is declared through
`system_time`, whose difference stays refused. Adding a NOT NULL column stays
refused, because with a default it writes that default into every history row.
So does every other kind of change, each named in the refusal by its kind.

What makes the admitted change safe is not new. The apply refuses a saved plan
whose recorded pair has moved since it was computed, before any DDL. The
closing read holds the table's `system_time` to the before-read, and reads the
pair only while the history still mirrors the table, so a column the engine
did not add to the history leaves the pair a limitation that refuses the
recording. The estimate stays unmeasured for a temporal table, as it is.

<a id="dec-687-1"></a>

**DEC-687.1. A routine's `PUBLIC` decision sorts in the module class at that
routine's own rank, so it is the statement after its `CREATE`.**
`Change::PublicExecution` used to share class 16 with the grants, two classes
after the `CreateModule` (14) it belongs to. Inside a transactional apply,
nobody outside sees that gap. In the script `bootstrap --sql` and `plan --sql`
render, each statement is its own autocommit (DECISIONS 259), so a routine
created at 14 held the engine's default `EXECUTE` for `PUBLIC` until the
revoke at 16 ran, after every remaining module create and every role create.
For a `SECURITY DEFINER` routine, that is the exposure #318 closed, reopened
for the length of the script (#687).

The issue proposed a class of its own after the modules. That would still
leave a later routine's `CREATE` between a routine and its revoke, and it
would renumber every ordinal below it together with the prose that quotes
them. Instead, `order_key` puts `PublicExecution` in class 14, and
`dependency_rank` gives it the create rank of the routine it settles. Its
subject is already the routine's name, so the sort's subject tiebreak places
it next to that routine's `CREATE` or `ALTER`, and the change's rendering puts
it after. No other class moves. Wrapping the script in a transaction stays
refused for DECISIONS 259's reasons, as does refusing `--sql` for routines.
The connected planner's PostgreSQL passes reorder modules after the sort.
`weave` puts dependents around a drop, and `after_the_rebuilds` and
`after_their_functions` place additions after the functions they call. Those
passes chain the changes they do not move in plan order. A decision sitting
between two creates was such a change, and it tied one routine's create to
another routine's revoke, a cycle the passes then refused as a plan no order
performs. `account_for_module_dependents` therefore sets every decision aside
(`take_public_execution`) before the passes and puts each back after its
routine's last `CREATE` or `ALTER` (`settle_public_execution`) once the order
is final. A decision depends on nothing but its routine.

The unit test `each_routine_is_closed_to_public_in_the_statement_after_its_create`
creates three routines, one of which calls another, and requires each decision
to follow its own `CREATE` directly. Putting the decision back at class 16
fails it, and so does ranking it at 0. The pass-level behaviour is pinned by
`public_decisions_return_beside_their_routines_final_create`, and the live
`flow_pg` fixtures with functions created around new columns fail without it.

<a id="dec-1170-1"></a>

**DEC-1170.1. A PostgreSQL RANGE-partitioned table declares its key and its
partitions in its own file; each partition is a table of the model holding
only its parent and bound. A tree is read whole or not at all, and until
#1171 it is created whole and never changed (#1170).**

*Amended by [DEC-1171.1](#dec-1171-1): the blanket change refusal is lifted
for adding and dropping partitions under a standing parent.*

Measured on 18.6 and 16.15:

- `pg_get_partkeydef` prints `RANGE (ts)`, and prints an expression, an
  operator class or a collation when the key has one.
- `pg_get_expr(relpartbound)` prints `DEFAULT` or `FOR VALUES FROM (…) TO
  (…)`. Each datum is `MINVALUE`, `MAXVALUE`, a quoted literal, or an unquoted
  number, never with a type. Unquoted, a value is its key type's `::text` under
  the session pbps pins (`TimeZone` UTC, ISO dates), measured for `numeric`,
  `real`, `timestamp`, `timestamptz`, `interval`, `varchar`, `uuid` and `bytea`.
  A `timestamptz` bound prints in the session's time zone, which is why the
  pin matters.
- A bound value is coerced with the key column's typmod, and a value that
  does not fit is an error, as `pg_input_is_valid` reports.
- A partition's key and foreign-key constraints are clones (`conparentid` set),
  and so are the foreign keys a table *referencing* the parent gets to each
  partition (`r_fk_1` on 18, `r_p_id_p_ts_fkey1` on 16). A partition's CHECK
  and, on 18, NOT NULL rows are inherited and not local. Its indexes are
  attached in `pg_inherits`.
- A table `ATTACH`ed as a partition ends with every column and constraint
  inherited, as one created `PARTITION OF` does, but keeps its own column order
  and none of the parent's defaults.

**The model.** Leon chose each point on the issue.

- `Table::partition_by` holds the key's columns. Only RANGE over plain columns
  is held; an expression key, a key operator class or collation, LIST and HASH
  stay limitations (LIST and HASH are held since DEC-1632.1).
- A partition is an ordinary entry in the schema's tables with
  `partition_of: {parent, bound}` and nothing else. It therefore has a uid of
  its own, which #1171 needs to follow a detach or a drop, and occupancy,
  scope and drift treat it as the table it is. Validation refuses a partition
  that declares anything, a grant included (#1532 relaxes that; its own checks
  and indexes since DEC-1577.1, its grants since DEC-1579.1, its persistence
  and storage parameters since DEC-1580.1).
- A bound value is the engine's own text, unquoted. The connected spelling
  check asks the engine for each declared value's reading as its key column's
  type, under the pinned session, and refuses a different one with the
  engine's spelling. A value is never trimmed or compared as SQL.
- Partitions are written in the parent's file under `partitions:`, in name
  order, each value double-quoted: bare, YAML would read `0x1F` as 31 and a
  text value `MINVALUE` as the unbounded end. The reader leaves a tree out
  rather than hold a text bound spelled like an unbounded end.

**The reader holds a tree only if rebuilding it from the declaration gives it
back.** The parent is RANGE with a key that is its quoted column names and
nothing else, has no access method, storage parameters, row security, rules,
triggers or replica identity, and is permanent. Each partition is attached
with no detach pending, an ordinary permanent heap table with none of those
either and no grant on it or a column. Its columns are inherited and equal to
its parent's in order, type, collation, NOT NULL, identity, generation and
default. Every constraint is a clone or inherited, and every index attached.
Anything else in any table of the tree, nested partitioning and a foreign
table among them, leaves the whole tree out, every table named. So does a
bound the reader cannot parse, and a parent left out for another reason takes
its partitions with it. Clones are dropped by catalog parentage, never by name.

**The plan.** A bootstrap creates the parent with `PARTITION BY RANGE (…)` and
without `USING heap`, which 16 refuses on a partitioned table. Each partition
follows as `CREATE TABLE … PARTITION OF … FOR VALUES … USING heap`, ordered
after every parent, and the engine gives it the parent's keys and indexes.
Every other change to a table that is partitioned or a partition on either
side is refused by name, as `PartitionedTableChange`. That includes a
difference in the key or a bound, which no change carries, and a partition
created under a parent that already stands; both are #1171's to qualify. A
change to another table, a foreign key to the parent included, is not refused.
A partition the database has under a managed parent and the declarations do
not is reported by the scope as something the declarations cannot express,
with `pbps pull` and `pbps baseline` as the remedy: the parent routes rows
into it, so it is not somebody else's table.

`data:` on a partitioned table or a partition is refused in this slice, and so
are `partition_by` and `partitions` on SQL Server.

Pinned by the live `range_partition_trees_round_trip_whole_or_not_at_all` (on
16 and 18), which fails without the clone filter, the column comparison, the
ACL check or the bound probe; the CLI
`a_partition_tree_round_trips_through_the_cli`, which fails without the
undeclared-partition refusal; and the unit tests
`a_partition_tree_is_created_whole_and_otherwise_refused`,
`partitions_load_as_tables_and_render_back_in_the_parent_file` and
`a_deparsed_bound_comes_apart_and_nothing_else_does`.

*Amended by [DEC-1545.1](#dec-1545-1): the reader skips a column the
partition dropped before it was attached.*

*Amended by [DEC-1632.3](#dec-1632-3): a trigger on the parent or of a
partition's own no longer leaves the tree out; it is a module, and the
parent's clones are never declared.*

<a id="dec-1171-1"></a>

**DEC-1171.1. A standing partition tree gains a partition or loses one with
drop intent, which detaches it first. The apply's pre-flight counts the rows
that would make the engine refuse either, and every other change to a tree
stays refused by name (#1171).**

Measured on 18.6 and 16.15, identical:

- `CREATE TABLE … PARTITION OF` under a standing parent takes ACCESS EXCLUSIVE
  on it, and on its DEFAULT partition, which it scans. Rows of the DEFAULT
  partition inside the new range make the engine refuse the `CREATE` (23514).
- A partition that a foreign key to its parent reaches cannot be dropped
  (`cannot drop table … because other objects depend on it`): the key keeps a
  clone on each referencing table, naming that partition. `DETACH PARTITION`
  removes the clones, and refuses while referencing rows remain (23503).
- A detached table keeps engine-chosen names (`p1_pkey`, `p1_v_idx`) and its
  parent's constraint names, so detaching and keeping the rows is #1544's to
  design, not this slice's.

**The slice.** Leon chose it on the issue (2026-10-05).

- A partition created under a parent that already stands is a `CreateTable`
  as #1170 has it. The differ no longer refuses it. Its estimate names the
  parent's ACCESS EXCLUSIVE lock and the DEFAULT partition's scan, and is
  left out when the parent is created by the same plan.
- A dropped partition is a `DropTable` with `detach_from`, its parent, emitted
  as `ALTER TABLE parent DETACH PARTITION p; DROP TABLE p;` in one statement,
  so that no apply, staged or not, stops between the two. It needs drop intent
  like any table and is `destructive`. SQL Server refuses a `detach_from`, as
  its model holds no partition. Plan version 26 carries the field.
- The parent's own changes (#1546), detaching with the rows kept (#1544),
  attaching an existing table (#1545) and moving DEFAULT-partition rows into a
  new range (#1547) stay refused by name, each with its own issue, all ahead of
  #1172.

**The pre-flight, not the plan, reads the rows** (SPEC 7.2: a plan reads no
data). Both counts are one `SELECT` through `query_to_xml`, built from the
catalog at run time, like the delete probe (DECISIONS 325):

- For a range added under a standing parent, the parent's rows inside the
  range. A range cannot overlap another partition's, so every such row is in
  the DEFAULT partition. The predicate compares the key's leading columns up to
  the first `MINVALUE` or `MAXVALUE` (inclusive below for `MINVALUE`,
  exclusive for `MAXVALUE`, the reverse above), and a row with a NULL key
  column, which no range takes, is not counted. Rows of partitions the same
  plan drops are not counted either, which a range split in one plan needs.
- For a dropped partition, the rows of every table with a foreign key to the
  parent that match a row of the partition, a partitioned referencing table
  with its partitions.

The engine's own refusal inside the transaction stays the backstop.

**`drop_blockers` knows what the detach removes.** It read the referencing
table's clone as a standing dependent, and the clone's internal owner, the
foreign key itself, as one too. Every drop of a partition such a key reaches
was refused, with no row referencing it. The clones are now removals at the
drop's own position that promote nothing, the way a replaced generation
expression promotes nothing (DEC-1316.1).

**A saved plan's replay** needs no new check. A partition added by hand under
a managed parent after planning is reported as inexpressible (DEC-1170.1), and
a partition dropped or rebound by hand moves the baseline checksum. Either is
refused before the first statement.

Pinned by the live `range_partitions_are_added_and_dropped_on_populated_trees`
(on 16 and 18), which fails without the NULL-key guard, the dropped-partition
exclusion or the `drop_blockers` removal; the CLI
`partitions_are_added_and_dropped_through_the_cli`; and the unit tests
`a_partition_tree_is_created_then_gains_and_loses_partitions_only`,
`a_partition_is_detached_and_dropped_in_one_statement`,
`a_range_end_compares_the_columns_before_its_first_unbounded_end` and
`a_partition_change_under_a_standing_parent_is_probed`.

*Amended by [DEC-1545.1](#dec-1545-1): an ordinary table declared in its
parent's `partitions:` is attached, with its rows.*

<a id="dec-1544-1"></a>

**DEC-1544.1. A partition declared as an ordinary table of its parent's shape
is detached and kept, as a `DetachPartition` change that renames what it keeps
to the declared names in the same batch. Any other shape is refused (#1544).**

Measured on 18.6 and 16.15, identical:

- While attached, a partition's clone of its parent's key, unique constraint,
  foreign key or index can be renamed. An inherited CHECK refuses it (`cannot
  rename inherited constraint`).
- `DETACH PARTITION` ends every link to the parent: `conparentid` is 0 and no
  index is left in `pg_inherits`. Columns turn local with the parent's
  defaults. A CHECK keeps its parent's name, and on 18 so do the NOT NULL rows.
- The detach is refused while rows reference the partition (23503), which
  #1171's pre-flight already counts.
- A unique constraint's or a key's index shares the schema's relation
  namespace, so it cannot keep its parent's name in the same schema. A foreign
  key's or a check's is the table's own and can.

**The declaration.** Leon chose it on the issue (2026-10-05): the detached
table is pbps's, and its names are the declaration's, not the engine's. The
partition leaves `partitions:` for a file of its own, under the same name and
so the same uid. The alternatives were to make the declaration copy the
engine's names, or to leave the table unmanaged.

**The differ.** A table that was a partition and is declared as an ordinary,
unpartitioned table plans one `DetachPartition` and nothing else. Its base
holds no columns of its own, so a column-by-column diff would read every one
as new. The declaration must be its parent's shape:

- the columns, in order, their types compared in the dialect's spelling as
  any column's are, so `int` declared is the `integer` read back;
- a key on the same columns;
- every unique constraint, foreign key, check and index matched one to one
  with the parent's by definition, names aside;
- every other field equal: settings, `data:`. A description, the table's or a
  column's, is prose `diff` does not compare and a connected base never holds,
  so it is free.

The parent is read through the plan's renames first, as `diff_constraints`
reads any table: a foreign key to a table renamed in the same plan is declared
under the new name. Anything else is `DetachedShape`, named, and is a second
change to make in a later revision. A rename at the same time stays #1170's refusal.

**The change** carries:

- each of the parent's objects with the name its clone takes. A key left
  unnamed is `None` and keeps the name its clone has, since an unnamed key
  matches any name. Renaming it to `<table>_pkey` would collide whenever
  another relation holds that name, which is why the engine chose another;
- the declared shape. The apply holds the read-back to that shape, as it holds
  a created table to its `CREATE`, and does not compare it with the partition's
  empty base. The declared-expression record takes its text from the shape and
  its bindings from the parent, re-keyed to the declared names.

It sorts in class 6, so it frees its range before a partition is created over
it, and after every table drop of that class, since a dropped table's index or
key may hold a name the detach claims; a drop claims none. A name an engine
gave another partition's clone, which only the catalog holds, is not ordered
for (#1558). It is `destructive`: no row is deleted, but every row of the partition
leaves its parent, and a query on the parent stops returning them. Plan
version 27 carries it, and SQL Server refuses it.

**The statement** is one `DO` block:

0. It locks the parent (`LOCK TABLE ONLY`, `ACCESS EXCLUSIVE`) before anything
   else. A rename locks the partition, and a reader holding the parent while
   reaching for the partition would otherwise deadlock with the batch; measured
   on 18, the engine aborts one of the two. Pinned by the live
   `a_detach_takes_the_parent_before_the_partition`.
1. It finds each clone through its parent object, as `drop_primary_key` finds
   an engine-chosen name: `conparentid` for a key, a unique constraint or a
   foreign key, and `pg_inherits` for an index. Each one whose name changes is
   renamed with `EXECUTE format(... %I ...)`, the table's name escaped for
   `format`, to a temporary name. A clone not found raises, rolling the batch
   back.
2. The detach.
3. Each check whose name changes is renamed from its parent's name to a
   temporary name.
4. Every temporary name is renamed to its declared one.

The temporary names exist because a declaration may exchange two names, or give
a clone a name a check still holds; renaming straight across would collide
with a name not yet vacated. How they are chosen, and what happens to a
declared name something else holds, is DEC-1565.1, which superseded this
entry's static prefix.

The block runs on the table's schema's path, where a user who may create there
can add an operator. Measured on 16 and 18, an operator whose arguments match
exactly (`text || oid`, `oid = regclass`) is chosen over a built-in that needs
a cast, `pg_catalog` searched first or not; DECISIONS 276 protects only an
identical signature. So the block uses no such operator: every class is
compared as an `oid`, and every name is built by `pg_catalog.format`. Pinned by
the live `a_detach_calls_no_operator_a_schema_user_could_add`, whose operators
the previous block called 71 times.

Pinned by the live `a_partition_is_detached_and_kept_under_its_declared_names`
(on 16 and 18), which fails without the renames, with renames made straight
across (an exchange of names), or with an unnamed key renamed to its default
name while a sequence holds it; the CLI
`a_partition_is_detached_and_kept_through_the_cli`, which fails without the
apply holding the table to its declared shape; and the unit tests
`a_partition_declared_as_its_parents_shape_is_detached`, which fails without
the shape check, without the type normalization, or without the renames, and `a_detach_renames_what_it_keeps_around_one_batch`.

*Amended by [DEC-3142.1](#dec-3142-1): a key's clone is found by the declared
kind, which need not be the clone of the parent constraint of that name.*

*Amended by [DEC-3185.1](#dec-3185-1): the block is emitted unscoped, so it runs
on the empty path the session pins, not on the table's schema's; the rule that
it reaches no operator a schema's user could add stands, as a guard that does
not depend on the pin.*

<a id="dec-1565-1"></a>

**DEC-1565.1. A detach chooses its temporary names from the live catalog, and
refuses by name a declared name something outside the batch holds (#1565;
supersedes DEC-1544.1's temporaries).**

Review of #1556 found one edge case after another in DEC-1544.1's name moves:

- an exchange of names;
- a hand-off between two detaches (#1558);
- a name held by a table the plan drops;
- a declared name spelling a temporary one;
- a temporary prefix grown past the 63-byte identifier limit, where the
  engine truncated every temporary to one name.

Each was a guess made at plan time about a namespace that exists only at apply
time, so the choices moved into the block, under the parent's lock it already
takes first:

- **Temporaries.** The `k`th name that moves takes the first `pbps_t<k>_<n>`
  (`n` from 0) that no relation in the schema, no constraint on the table and
  no declared name holds. Short and counted, it cannot reach the limit, and
  nothing at plan time has to be avoided.
- **Claims.** Once every moving name sits on its temporary, each declared name
  is checked where the engine would check it. An index's name is checked
  among the schema's relations, a foreign key's or a check's among the
  table's constraints, and a key's or unique constraint's in both. A holder
  left is outside the batch: the block raises `cannot give <table> the name
  <name>: <holder> already holds it`, naming the holder in full, with a hint
  to free the name in a plan of its own first, and the transaction rolls
  back before any declared name is given.

A table dropped in the same plan still frees its names first: detaches sort
after the drops of their class (DEC-1544.1). A clone of another partition
detached in the same plan cannot be ordered for from the declarations, since
its name is the engine's. That case is now this named refusal with a two-plan
remedy, which is what #1558 asked of the plan short of ordering it.

Every operator in the block keeps to DEC-1544.1's rule: classes are compared as
`oid`, names are built by `pg_catalog.format`, and the rest are built-ins'
exact signatures.

Pinned by the live `a_detach_takes_free_temporaries_and_refuses_a_held_name_by_name`
(on 16 and 18). Its first detach declares the names the first temporaries
would take, has a sequence squatting on one, and uses two names at the
identifier limit, one spelled like #1544's prefix; it fails against #1544's
block. Its second refuses a name held by a sequence and one held by another
partition's index clone, each naming its holder and changing nothing; it fails
without the claim check. Also pinned by the unit
`a_detach_renames_what_it_keeps_around_one_batch`.

<a id="dec-1577-1"></a>

**DEC-1577.1. A partition declares its own checks and indexes under its entry
in the parent's file, and the reader reads them as its own by catalog
parentage; the parent's clones stay the parent's (#1577).**

*Amended by [DEC-1581.1](#dec-1581-1): the refusal below is lifted for adding
and dropping a standing partition's own checks and indexes.*

Leon chose the slice on #1532: read back and create, with the declaration in
the parent's file. Changing them on a standing partition stays refused by name
until #1581.

Measured on 16.15 and 18.6:

- An own CHECK added to a partition is `conislocal` with `coninhcount = 0` and
  `conparentid = 0`. The clone of the parent's is not local and has
  `coninhcount = 1`. One written `CREATE TABLE … PARTITION OF … (CONSTRAINT ck
  CHECK (…))` under a parent check's name, with its expression, is merged into
  the inherited one with a notice and ends `conislocal = f`. One added with
  `ALTER TABLE … ADD CONSTRAINT` under that name is refused, `constraint "ck"
  for relation "p1" already exists`.
- An own index has no `pg_inherits` row; a clone of the parent's has one. A
  unique own index is allowed.
- Clones keep the parent's names for a CHECK and a foreign key (and, on 18, a
  NOT NULL row). The engine chooses names for the clones of an index and of a
  key (`p1_v_idx`, `p1_pkey`). An own index under a name a clone took is
  `relation "p1_v_idx" already exists`.

**The shape.** A `partitions:` entry stays `{from, to}` or `default` while the
partition has nothing of its own. Once it has, the entry is a block: `from:` and
`to:`, or `default: true`, then `checks:` and `indexes:` written as a table's.
The schema states the bound as one alternative or the other, as the loader
takes it, so an editor does not bless `{}`.

**What is read.** The tree predicate admits a CHECK that is local and
inherited from nowhere, and any index; an own key, unique constraint, foreign
key, exclusion constraint or NOT NULL row still leaves the tree out. The
partition then takes its CHECK rows that are not inherited, and its indexes
that are neither attached nor behind a constraint. A clone is never told apart
by name.

**What is created.** After `CREATE TABLE … PARTITION OF`, each own check by
`ALTER TABLE … ADD CONSTRAINT` and each own index by `CREATE INDEX`, as for a
new table. Not in the `CREATE`: a check written there under a parent check's
name would be merged without a word, where the `ALTER` refuses it.

**What is validated.** A partition declares no columns, so its own items are
held to its parent's by `Dialect::validate_partition`, with the rules a table's
are held to. A check named as one of the parent's checks or foreign keys is
refused offline, since its clone keeps that name. The names the engine chooses
for the other clones are the engine's to choose and are not guessed. An own
name one of them took fails the apply on the engine's `already exists`, and the
transaction with it; the remedy is another name. A pull whose partition fails
validation leaves the whole tree out, since a tree is read whole or not at all.

**Plan version 28.** An older build reads a created partition's `checks` and
`indexes`, which `Table` always had, and emits the partition without them, so
a saved plan carrying them is version 28 and refused by an older build.

**A detach keeps them.** DEC-1544.1's shape check matches the partition's own
checks and indexes by name and definition before the parent's by definition.
An own one declared under another name, or changed, is a change the detach
does not make, and is refused by name.

Pinned on 16 and 18 by the live `range_partition_trees_round_trip_whole_or_not_at_all`
(own check and index, a unique own index on the DEFAULT partition, rebuilt from
the declaration; an own unique constraint still leaves its tree out; it fails
without the predicate change), `a_partition_is_detached_and_kept_under_its_declared_names`
and the CLI's `a_partition_tree_round_trips_through_the_cli` (which fails
without the validation wiring). Also by the units
`a_partition_reads_its_own_checks_and_indexes_and_no_clone`,
`a_partitions_own_checks_and_indexes_answer_to_its_parents_columns`,
`a_partitions_own_checks_and_indexes_are_its_own_through_a_detach`,
`a_partition_whose_own_index_is_refused_takes_its_tree_out`,
`a_partitions_own_checks_and_indexes_round_trip_under_its_entry`,
`a_partition_entry_is_one_bound_and_only_what_a_partition_owns` and
`declaration_schema_and_loader_agree_on_a_partition_entry`.

*Amended by [DEC-1581.1](#dec-1581-1): changing them on a standing partition
plans and applies.*

*Amended by [DEC-1632.2](#dec-1632-2): an own foreign key no longer leaves
the tree out; it is declared and read as the partition's own.*

<a id="dec-1578-1"></a>

**DEC-1578.1. A partition declares its own column defaults and NOT NULLs under
its entry's `columns:`, held on `PartitionOf` and never as columns of its own;
the reader reads one only where it is not the parent's (#1578).**

*Amended by [DEC-1581.1](#dec-1581-1): the refusal below for changing a
standing partition's own defaults and NOT NULLs is lifted.*

The second of #1532's four slices: read back and create, the declaration in
the parent's file. Changing one on a standing partition stays refused by name
until #1581.

Measured on 16.15 and 18.6:

- The engine copies the parent's defaults into the partition's own
  `pg_attrdef` as it creates it, with the parent's text. A default of the
  partition's own is therefore one whose text is not the parent's.
- A NOT NULL of the partition's own, where the parent's column is nullable, is
  `attnotnull`. On 18 it is also a constraint row, local and inherited from
  nowhere, named `<partition>_<column>_not_null` by the engine whether it was
  written in `PARTITION OF (…)` or by `ALTER` after. The model holds no NOT
  NULL constraint name, for a table or a partition.
- A partition can `DROP DEFAULT` a default its parent's column has.
- A default on a partition's generated column is refused on both; on an
  identity column it is refused on 18. On 16 the partition's column does not
  carry the identity at all, which DEC-1170.1's comparison already leaves out.
- A row written through the parent takes the parent's defaults, not the
  partition's: a partition's own default is what a row written to it directly
  gets.
- The parent's `ALTER COLUMN … SET DEFAULT` reaches every partition and
  overwrites a partition's own default; with `ONLY` it does not. Every
  partition's default, its own or its copy of the parent's, depends on the
  functions it calls.

**The shape.** `PartitionOf::columns` maps a column to `PartitionColumn {
default, not_null }`, each an override, so a table that is not a partition
cannot hold one and a partition still declares no column, type included. In
the file, a block entry's `columns:` holds `{default: …}`, `{nullable:
false}`, or both, after the bound. `nullable: true` is refused, since a
partition cannot drop its parent's NOT NULL, and so is an entry with neither.

**What is read.** The tree predicate stops comparing NOT NULL and plain
defaults in its column list, keeping the generation expression, and instead
refuses a partition column whose parent's is NOT NULL and its own is not, or
whose parent's has a default and its own has none: a dropped default still
leaves the tree out, named. On 18 it admits a validated NOT NULL row of the
partition's own. The partition then reads a default whose text differs from
the parent's, and a NOT NULL the parent's column lacks, a generated column's
included: measured on 16 and 18, `SET NOT NULL` on a partition's generated
column is its own, and on 18 a local row as above. A default of its own that
uses a sequence names the sequence as a column's does, since the declaration
holds the default and not the sequence.

**What is created.** One `ALTER TABLE … ALTER COLUMN … SET DEFAULT …, ALTER
COLUMN … SET NOT NULL` after `CREATE TABLE … PARTITION OF`, before the
partition's own checks and indexes. Measured, it gives what the same words in
the `CREATE` give, the NOT NULL row on 18 under the same engine name.

**Ordering.** That statement is part of the partition's `CreateTable`, which
sorts ahead of the modules. In the ordinary plan, a default of its own that
calls a function the plan creates therefore holds the whole partition after
that function (DEC-1364.1). Unlike a new table's generated suffix
(DEC-1503.1), it is not split out into an `AlterColumnDefault`: the
partition has no column, and no column uid, of its own. A new partition whose
own default names a held new table follows it too. Scratch reconstruction
sets every table's defaults in its expressions phase, after the modules; a
partition's own default is set there too, after its parent's, which would
otherwise overwrite it. Bootstrap does not run the ordering passes for any
table (#1585).

**A parent's default after its partitions.** Two places would set a parent's
default after a partition with its own on that column exists, or take a
partition's default off around a function rebuild. Each needs a change that
sets one partition's default, which #1581 brings, and both are #1588. Until
then each is refused by name: a new parent's default split out after a new
function (DEC-942.1) while a new partition overrides that column, with the
two-plan remedy; and a function rebuild under any partition's default, its
own or its parent's copy, which `weave` now names as a partition's default
rather than as one the project does not declare. The copy's refusal predates
this entry (#1170).

**What is validated.** `validate_partition` refuses an override of a column
the parent lacks, a NOT NULL the parent's column already has, the parent's own
default again, a default on a generated or identity column, and an empty
default. It also holds the default as a column's is, against the parent's
column type: a NULL the engine erases (measured on 16 and 18, a NULL of the
column's type leaves the partition no default at all, even its copy of the
parent's) and a setting-sensitive bare literal. The comparison with the parent's default is of declared text: an
override the engine spells as the parent's reads back as none, and is then a
change the plan refuses by name.

**The declared record.** A partition's own default is recorded under the
partition and the column in `DeclaredExpressions::defaults`, as a column's
is, and overlaid on the read-back, so the engine's spelling of it plans
nothing. No new field, so the record's shape is unchanged.

**A detach keeps them.** DEC-1544.1's shape check compares the detached
table's columns with the parent's as the partition holds them: its own default
and NOT NULL applied.

**The resolver.** A partition's own default is a `pg_attrdef` binding
surface, as a column's default is. `Table::expression_columns` lists both, and
every inventory of binding surfaces reads it: the assessment's, the
qualified catalog's required set, the ordering graph's, the evidence's, and
the owner transitions'. Read from `columns` alone, a partition, which has
none, held nothing, and a plan whose only bound expression was a partition's
own default was assessed as needing no resolver. Capturing that row on
scratch is #1587. Until then a resolver run that needs it is refused, since
the qualified catalog has no record of the surface.

**Verification.** A created partition's own defaults and NOT NULLs are
verified as a column's are: NOT NULL exactly, a default by presence.

**Versions.** Plan version 29 and state version 21: `PartitionOf` gains a
field an older build refuses to read, so each says so by its version rather
than failing to parse.

Pinned on 16 and 18 by the live `range_partition_trees_round_trip_whole_or_not_at_all`
(own default and NOT NULL read and rebuilt, the direct insert taking them; a
dropped default leaves its tree out; the other partitions declare none),
`a_partition_is_detached_and_kept_under_its_declared_names`, and the CLI's
`a_partition_tree_round_trips_through_the_cli`. Also by the units
`a_partition_reads_its_own_defaults_and_not_nulls_and_not_its_parents`,
`a_partitions_own_column_overrides_answer_to_its_parents_columns`,
`a_partitions_own_column_overrides_are_its_own_through_a_detach`,
`a_partitions_own_default_is_recorded_and_overlaid`,
`a_partitions_own_column_defaults_and_not_nulls_round_trip_under_its_entry`,
`declaration_schema_and_loader_agree_on_a_partition_entry`,
`a_partitions_own_default_from_a_sequence_names_it`,
`a_new_partitions_own_default_calling_a_new_function_follows_it_whole`,
`a_held_new_table_leaves_unrelated_new_tables_free`,
`a_partitions_own_default_is_set_after_its_parents_and_its_functions`,
`a_new_tables_expressions_are_split_out_to_follow_a_rebuilt_function`,
`a_dependent_the_plan_cannot_account_for_refuses_it_by_name` and
`a_created_partitions_own_defaults_and_not_nulls_answer_for_themselves`; the
CLI's `partitions_are_added_and_dropped_through_the_cli` applies a partition
whose own default calls a function the same plan creates.

*Amended by [DEC-1581.1](#dec-1581-1): a partition's own default and NOT NULL
change on a standing partition, and a parent's default set by a plan, around a
rebuild or split out of a new table, is followed by each partition's own
instead of refused (#1588).*

*Amended by [DEC-1609.1](#dec-1609-1): a partition's own default the engine
would store with its parent's text is refused at `plan --db`, before the
plan, instead of by the apply's closing check (#1609).*

Superseded by [DEC-3441.1](apply-guard.md#dec-3441-1) (#3441): the plan-time
probe is gone, and the apply's closing check refuses it, naming both texts.

<a id="dec-1579-1"></a>

**DEC-1579.1. A grant on a partition, and one on a partitioned parent, is that
table's own, declared and read as any table's (#1579).**

The third of #1532's four slices. Nothing new is declared: a role's file names
a partition as it names any table, `app.ev_2025: [select]`, and the partition
is a declared table since DEC-1170.1.

Measured on 16.15 and 18.6:

- A grant on the parent lands in the parent's `relacl` alone, whether made
  before or after its partitions exist, and reaches the partitions only through
  the parent: `SELECT` on a partition directly is refused to a role granted
  only on the parent.
- A grant on a partition lands in the partition's own `relacl`, and a column
  grant in its `attacl`, as on any table.
- A table `ATTACH`ed as a partition keeps its own `relacl`.

**What changed.**

- The tree predicate no longer leaves a tree out for a partition's `relacl`.
  A column grant still does: no table holds one (SPEC §4.7 reports them and
  leaves them alone), and for a partition that is the tree's named
  limitation, as before.
- `check_partitions` no longer refuses a role granted on a partition.
- The reader takes a grant on a partitioned table (`relkind` `p`) as a grant
  on that table. Since DEC-1170.1 the model declares one, yet its grant was
  still reported as on a kind the model does not declare, and so was never
  held. A partitioned table the pull does not hold has its grant reported as
  on an object the pull did not record, as an ordinary table's is.
- `doctor`'s two grant questions, the deployer's authority over a recorded
  grant and over a target's existing ACL, ask of a partitioned table too.
  Asking of tables and views alone, they found a recorded grant on a parent
  absent and refused readiness after a clean bootstrap.

Everything else is the grant model's for any table: a grant on a new
partition is planned after its `CREATE`, granting and revoking on a standing
partition plan as on a table (a revoke behind `--allow revoke`), and a dropped
partition takes its grants with it. PUBLIC's grant on a partition is reported
as on a table and never compared (ADR-0010 §5).

Pinned on 16 and 18 by the live `range_partition_trees_round_trip_whole_or_not_at_all`
(a tree with a PUBLIC grant on a partition is held and the grant reported; one
with a column grant is left out), and on 18 by the CLI's
`a_partition_tree_round_trips_through_the_cli` (pull, bootstrap, verify and an
empty replan with a grant on the parent and one on a partition, the parent's
not reaching the partition; `doctor` clean after it; a grant and a revoke
on the standing partition)
and `partitions_are_added_and_dropped_through_the_cli` (a granted partition
dropped). Also by the units `a_partition_needs_its_parent_and_its_key`'s
grant case and `a_grant_on_a_relation_kind_this_model_does_not_declare_is_reported`.

*Superseded in part by [DEC-3443.1](doctor.md#dec-3443-1): `doctor` no
longer runs the differ or asks for what it would write.*

<a id="dec-1580-1"></a>

**DEC-1580.1. A partition's persistence and storage parameters are its own,
declared under its entry as a table's and created in its `CREATE TABLE … PARTITION OF`
(#1580).**

*Amended by [DEC-1581.1](#dec-1581-1): the refusal below for changing a
standing partition's own persistence and storage parameters is lifted.*

The last of #1532's four slices: read back and create. Changing either on a
standing partition stays refused by name until #1581.

Measured on 16.15 and 18.6:

- A partition is `UNLOGGED`, and carries heap storage parameters, `toast.*`
  among them, of its own, set in `CREATE … PARTITION OF … USING heap WITH (…)`
  or by `ALTER TABLE` after; the two read the same.
- The parent gives it neither. A partitioned table refuses storage
  parameters, and on 18 refuses `UNLOGGED`; 16 takes an `UNLOGGED` parent and
  creates its partitions permanent all the same.
- A table `ATTACH`ed as a partition keeps both.
- A permanent table's foreign key to a partitioned parent with an `UNLOGGED`
  partition is accepted, whichever is made first, though the same key naming
  the `UNLOGGED` table itself is refused.

**The shape.** A `partitions:` entry takes `unlogged: true` and
`storage_parameters:`, written and spelled as a table's, after its checks and
indexes; with either the entry is a block. `toast.*` is refused as on a table:
a table without a TOAST relation drops it, so it could never read back.

**What is read.** The tree predicate admits a partition that is `UNLOGGED` or
has storage parameters, and reads both as the partition's, through the
table's reader. The parent must still be permanent with none, so 16's
`UNLOGGED` parent still leaves its tree out. A partition's TOAST parameters
still leave the tree out, named, as they leave a table out.

**What is created and checked.** Both go in the partition's `CREATE`, as a
table's do, so the post-apply check holds them from the first read that finds
it, as a table's. `validate_partition` holds the parameters to the table's
spelling rules.

**A permanent key through the parent is refused.** The engine's acceptance
above is a hole in its own rule: a crash empties the `UNLOGGED` partition and
leaves the referencing rows pointing at nothing. The differ therefore extends
its refusal of a permanent table's key to an unlogged one (#1443) to a key
whose target is a partitioned table with a declared `UNLOGGED` partition, as
`PermanentReferencesUnloggedPartition`, naming the partition, whether the key
or the partition comes first. A database already in that state pulls into
declarations the plan refuses by name; the remedy is the one the message
gives. A referencing table pbps does not manage is not seen (#1595).

**A detach keeps them.** DEC-1544.1's shape check compares the detached table
with its parent's settings overlaid by the partition's own persistence and
storage parameters. Declared otherwise, it is refused by name, since the
detach does not change them.

**Plan version 30, schema set 34.** An older build reads a created
partition's `unlogged` and `storage_parameters`, which `Table` always had, and
emits the partition permanent and without them. The state needs no new
version: `Table` already carries both.

Pinned on 16 and 18 by the live `range_partition_trees_round_trip_whole_or_not_at_all`
(an `UNLOGGED` partition with two parameters read and rebuilt; a TOAST
parameter leaves its tree out), and on 18 by the CLI's
`a_partition_tree_round_trips_through_the_cli` (pulled under the entry,
bootstrapped as declared, the other partition permanent with none, a change
to either refused by name). Also by the units
`a_partition_reads_its_own_persistence_and_storage_parameters`,
`a_partitions_own_persistence_and_storage_round_trip_under_its_entry`,
`a_partition_tree_is_created_parent_then_partition`,
`a_partitions_own_checks_and_indexes_answer_to_its_parents_columns`,
`a_partitions_own_persistence_and_storage_are_its_own_through_a_detach` and
`a_created_partitions_persistence_and_storage_answer_for_themselves`.

*Amended by [DEC-1581.1](#dec-1581-1): changing either on a standing
partition plans and applies.*

*Amended by [DEC-1595.1](#dec-1595-1): a referencing table pbps does not
manage is read from the catalog, and the partition is refused by name.*

<a id="dec-1581-1"></a>

**DEC-1581.1. A standing partition's own indexes, checks, storage parameters
and persistence change through the table's change kinds, and its own defaults
and NOT NULLs through two kinds keyed by the partition and the column; a
parent's default the plan sets is followed by every partition's own (#1581,
#1588).**

The follow-up to #1532's four slices, which read and created a partition's own
properties (DEC-1577.1 to DEC-1580.1). This one changes them on a partition
that stands. Grants on a partition already plan as any table's (DEC-1579.1).

Measured on 16.15 and 18.6, each against a partition holding rows:

- `SET UNLOGGED` and `SET LOGGED`, `SET (…)` and `RESET (…)`, `CREATE INDEX … ON`
  the partition and `DROP INDEX`, and `ADD CONSTRAINT … CHECK` and `DROP
  CONSTRAINT` all act on the partition alone.
- `ALTER COLUMN … SET DEFAULT` with the parent's text puts the parent's copy
  back after a default of the partition's own, and reads back as the parent's.
  `DROP DEFAULT` leaves the partition's column with none.
- `SET NOT NULL` and `DROP NOT NULL` work on a column its parent leaves
  nullable. On 18 `SET NOT NULL` adds the local row `<partition>_<column>_not_null`.
  `DROP NOT NULL` on a column its parent holds NOT NULL is refused, and
  `SET NOT NULL` over a NULL the partition holds fails as a table's does.
- On the parent, `ALTER COLUMN … DROP DEFAULT` takes every partition's default
  away, a partition's own included, even one that calls nothing the plan
  rebuilds. `SET DEFAULT` overwrites every partition's own. With `ONLY`, both
  leave the partitions alone.

**The table's kinds.** `AddIndex`, `DropIndex`, `AddCheck`, `DropCheck`,
`SetStorageParameters` and `SetTablePersistence` act on the partition alone, so
`refuse_partition_changes` admits them on a table that is a partition on both
sides and not itself partitioned. A clone of the parent's index or check is
never one: the reader holds only the partition's own (DEC-1577.1), and a
clone is the parent's to change (#1546). Everything else on a partition stays
refused by name, its renames, its own index's storage parameters and its
replica identity among them, and so does every change to a partitioned parent.
Switching a partition to `UNLOGGED` under a parent a declared permanent table
references is refused, as creating one is (DEC-1580.1).

**Two kinds of their own.** A partition declares no column, so it has no
column uid, and `AlterColumnDefault` and `AlterColumnNullability` cannot name
one. `SetPartitionDefault` and `SetPartitionNotNull` are keyed by the
partition's table uid and the column's name.

- `SetPartitionDefault { from, to, fallback }`: `from` and `to` are the
  partition's own default as declared, and `fallback` is its parent's
  declared default.
  - Without one of its own, the partition takes its parent's back: `SET
    DEFAULT <fallback>`, measured to read back as the parent's.
  - `DROP DEFAULT` is emitted only with neither. Otherwise a row written
    straight to the partition would lose the default its parent gives.
  - It carries its `parent`, because each text is resolved under the schema
    it was written for. Its own default is set under the partition's write
    path, as its `CREATE` sets it. Its parent's is set under the parent's
    write path, which a partition in another schema does not share: an
    unqualified `f()` is the parent schema's function, not the partition
    schema's (#1607 review).
  - It sorts with `AlterColumnDefault`, and `after_the_rebuilds` moves one
    whose text calls a function the plan creates.
  - `Declared::advance` records `to` as a column's default is recorded.
- `SetPartitionNotNull`: tightening carries `not_null` and a pre-flight NULL
  count on the partition. Relaxing carries nothing. It sorts by the same
  ranks as `AlterColumnNullability`.

**Around a rebuild (#1588).** Every partition holds a default row on a column
whose parent has a default: the copy the engine gave it, or its own. Each such
row that calls a function the plan rebuilds depends on it, and `weave` now
holds it as managed whenever the partition is declared:

- it is released with `SetPartitionDefault { to: None, fallback: None }`
  before the drop;
- it is restored after the create with the partition's own default, or its
  parent's.

The parent's release, an ordinary `DROP DEFAULT`, takes every partition's row
with it, and its restoration, an ordinary `SET DEFAULT`, overwrites every
partition's own. So `after_their_parents_defaults` runs last on a connected
plan and in bootstrap, after any parent's default the plan sets. It sets
every declared partition's own default on that column again, after the
parent's:

- one the plan already sets earlier is moved there;
- one it does not set is added, including a partition whose own default calls
  nothing the plan rebuilds;
- a partition created after the parent's default needs neither, since its
  `CREATE` sets its own.

The same pass replaces the refusal in `split_new_tables`. A new parent's
default split out after a new function no longer refuses a new partition
that overrides that column. That partition's own is set again after it.

**Held at the close.** A staged apply's closing read holds a standing
partition's own defaults (by presence) and NOT NULLs, as it holds a created
partition's:
- once the run is whole, to the before-read with the plan's settings applied
  in order;
- mid-run, a field the plan sets may hold either value: a column's default
  where the plan sets it on the partition or on the parent, and its NOT NULL
  where the plan sets that. Every other field is held to the before-read,
  including the other field of a column the plan touches.

Another session's change to them is movement (#1607 review).

**Why not `ONLY`.** `ALTER TABLE ONLY parent` would leave every partition
alone, which is right around a rebuild. It is wrong for a split default: the
partitions created before it would get no copy at all. It also spells the
parent's own change, which is #1546's to decide. Setting each partition's own
again after the parent's works for both.

**Plan version 31.** An older build cannot read the two new kinds. The state
needs no new version.

Pinned on 16 and 18 by the CLI's
`a_standing_partitions_own_properties_change_through_the_cli`:
- each kind applied to a populated partition, verified and replanned empty;
- the default dropped back to the parent's, which a row written to the
  partition then takes;
- negatives: a NOT NULL over the partition's NULLs is refused before the first
  statement, and a parent's index stays refused by name.

Also by `a_partitions_default_taken_back_resolves_under_its_parents_schema`: a
partition in another schema takes back its parent's unqualified `f()` as the
parent schema's function.

Also pinned by `a_function_rebuilt_under_partition_defaults_keeps_each_partitions_own`:
- a parent's default calling `app.f` with an inheriting partition, an
  overriding one, and one whose own default calls only `app.g`;
- `app.f` rebuilt: applied, verified, replanned empty, each partition keeping
  its default;
- the same tree created by one plan and by a bootstrap with `app.f` new;
- `app.g` dropped for good under a partition's own default is refused by name.

Also by the units:
- `a_partitions_own_column_overrides_are_its_own_through_a_detach`;
- `a_partitions_own_checks_and_indexes_are_its_own_through_a_detach`;
- `a_partitions_own_persistence_and_storage_are_its_own_through_a_detach`;
- `a_partitions_default_is_released_and_set_again_after_its_parents`;
- `a_partitions_own_columns_set_by_someone_else_are_movement`;
- the partitioned case of the new-table split test in `dependents.rs`.

<a id="dec-1595-1"></a>

**DEC-1595.1. An `UNLOGGED` partition a plan creates under a parent that a
permanent table outside the declarations references is refused by name, from
a catalog read at `plan --db` and again before the apply's first statement
(#1595).**

DEC-1580.1 refuses a declared permanent table's key to a parent with an
`UNLOGGED` partition. A table pbps does not manage is not in the declarations,
so the differ cannot see its key. Measured on 16 and 18, with a permanent
table holding a key to the partitioned parent:
- `CREATE UNLOGGED TABLE … PARTITION OF` is accepted, and the partition gets
  a copy of that key;
- `ALTER TABLE <partition> SET UNLOGGED` on a standing partition is refused by
  the engine itself ("could not change table … to unlogged because it
  references logged table …"), so only a created partition needs the read.

**The read.** For the parent of each partition the plan creates `UNLOGGED`,
`pg_constraint` gives every foreign key whose target is that parent and whose
table holds rows (`relkind = 'r'`) and is permanent. A partitioned
referencing table holds no rows. Each of its leaf partitions carries a copy of
the key, so a permanent leaf is named and an unlogged one, which a crash
empties too, is not. A leaf attached with a key of its own keeps that key's
name (measured on 16 and 18), so each copy is followed up `conparentid` to
the key its partitioned table declares, and named through it.

**What is not a referencer.** A key the plan takes away: a table it drops or
makes unlogged, or a key it drops, matched against the leaf's copy or the key
its table declares. Each is compared under the catalog's name: a persistence
switch through its table's rename by uid, a dropped key under the name the
rename leaves, and a dropped table as it stands, since a rename may take the
name it frees. In a transactional plan the removal may sit anywhere, since
both commit or neither does. In a staged plan only one that runs before the
partition's `CREATE` counts: a staged apply commits between statements, and
the persistence switch sorts after table creation, so there making the
referencing table unlogged takes a plan of its own first. A declared
permanent referencer is refused before planning (DEC-1580.1) and is not read
again.

**Why not a probe.** A preflight `Probe` returns a count, and the message has
to name the referencing table and key. A probe that cannot run is also
reported as "the engine will enforce it during the apply", which is not true
here: the engine takes the partition. So this is a catalog read like the
relation-name occupants (#951), and a failed read is an error, never "no
referencers".

**Why again at the apply.** Nothing binds a saved plan to the catalog it was
planned against. A key added after the plan meets the partition all the same.
The read runs only on a fresh start, as the other preflight reads do.

Pinned on 16 and 18 by the CLI's
`an_unlogged_partition_under_an_undeclared_permanent_key_is_refused`:
- an undeclared permanent table's key refuses the plan, naming the table and
  the key, and a partitioned one's leaf copy is named through the key its
  table declares;
- a plan made while only an unlogged table held a key is refused at the apply
  once a permanent key arrives, and nothing ran;
- negatives: the unlogged referencing table is not named, and a permanent
  partition plans, applies and verifies.

Also by the unit `an_unlogged_partition_under_a_permanent_key_is_refused_by_name`.

<a id="dec-1462-1"></a>

**DEC-1462.1. A connected SQL Server plan proves that no referrer of what it
changes is hidden before it reads the catalog's expression edges as complete
(#1462; amends DEC-1431.1).**

**Context.** DEC-1431.1 reads `sys.sql_expression_dependencies` and refuses
or moves a change by the edges it finds. An empty read meant "no edge" whether
there was none or this login could not see the referrer, so an alter of a
function that a hidden computed column calls planned as if nothing called it,
and the engine refused it at apply (3729).

**Measured** on 17.0 with a login that is not `db_owner`:

| The login holds | `sys.sql_expression_dependencies` | the referencing `sys.objects` row |
|---|---|---|
| no `SELECT` on the view (`db_ddladmin` included) | Msg 229 | — |
| `SELECT` on it, no database `VIEW DEFINITION` | no row at all, no error | absent |
| both, schema `DENY VIEW DEFINITION` on the referrer's schema | the edge's row | absent |
| both, object `DENY VIEW DEFINITION` or `DENY CONTROL` on the referrer | the edge's row | absent |
| `db_owner`, with the same schema `DENY` | the edge's row | present: the owner's override |

**Decision.** The edges are read only for a plan with a change they decide:
a function's alter or drop, a computed column's drop, a module's drop beside
another drop `release` may order, or a column's rename, drop, retype or
nullability change on a table with a computed column. `sys.computed_columns`
answers the last for a login holding `VIEW DEFINITION` on the table's schema,
and a table it cannot see counts as having one. A plan that only adds a
computed column, drops a table or one view, or changes a column of a table
with no computed column reads none, and needs no grant for them. Before the
edges are read, `prove_referrers_visible` asks for database
`VIEW DEFINITION`, the grant without which the view answers nothing.
It then looks for an edge whose referencing object `sys.objects` does not
show, onto what a hidden referrer could block: a function the plan alters or
drops, which a computed column anywhere may call, and a computed column the
plan drops, matched by that column, which a schema-bound module may read.
Only a schema-bound reference counts (`is_schema_bound_reference`, which the
row keeps when its referrer is hidden): a computed column's call and a
`WITH SCHEMABINDING` module's read block the change, a plain procedure or view
does not. Either refuses the plan by name: "a referrer of `dbo.f` is hidden from this
login". A column change or a computed column added is judged by the computed
columns of its own table, which are visible with it, so a hidden view over
another column of that table refuses nothing. A `db_owner` member sees through
the `DENY` and passes, as the engine lets it.

**Why not a permission check alone.** DEC-1192.1's schema-level proof answers
for the schemas a plan creates names in; a referrer can be in any schema. A
database grant does not override a schema or object `DENY` (DECISIONS 460),
and the denial's own row leaves which object it hides unsaid. The engine's
own edge row, whose referencing object this login cannot see, names exactly
the object that has a hidden referrer.

Pinned by the live `a_hidden_referrer_refuses_the_plan_rather_than_reading_as_no_edge`
(`crates/pbps-cli/tests/flow.rs`): the login denied `VIEW DEFINITION` on the
referrer's schema is refused by name; as `sa`, and as the login once the
`DENY` is revoked, the edge itself refuses the alter. A hidden schema-bound
view over `dbo.k.c` refuses that column's drop by name, and a computed column
added beside it plans. A hidden plain view over `dbo.k.c`, or a hidden
procedure calling `dbo.h`, refuses neither the drop nor the alter. With
managed-schema `VIEW DEFINITION` only, the alter and a nullability change on a
table with a computed column are refused for the database grant, and adding a
computed column, the same change on a table with none, and dropping one view
plan.

<a id="dec-1460-1"></a>

**DEC-1460.1. A connected SQL Server plan leaves a standing computed column to
the catalog's edges, not the differ's text screen (#1460; amends DEC-1174.1).**

**Context.** DEC-1174.1's screen refuses a change to a column a standing
computed column may read, or to a function it may call, by a text scan that
folds case. That over-approximation is safe offline, where a plan is never
applied (SPEC §7.3). Since DEC-1431.1 a connected plan also reads the
engine's own edges, matched under the database's collation. The screen ran
first, so in a `Latin1_General_100_CS_AS` database a retype of `A`, beside a
computed column reading `a`, was refused although SQL Server accepts it.

**Decision.** The differ takes a `Screen`. Offline paths keep `Screen::Text`.
A connected SQL Server plan diffs with `Screen::Catalog`, which skips the
screen for a computed column that stands throughout the plan, for both its
inputs and the functions it calls. `order_computed_by_edges` then judges
those columns by the edges. Since DEC-1462.1, every change the screen skips
there is one the pass reads the edges for, or refuses without the grant that
makes them complete.

**Why not for an added column.** A computed column the plan adds, new or
again, has no edge for its new text until the plan stores it, so the screen
still judges what it calls (#1459).

*Amended by [DEC-1459.1](#dec-1459-1): a connected plan also compares the
names it calls with the functions the plan changes, under the collation.* PostgreSQL has no computed columns and
keeps `Screen::Text`.

**Why a parameter, not a hint.** `Hints` come from the declarations and never
take part in a comparison. Whether a catalog will be read is the caller's
fact, so the caller passes it.

Pinned by the live `a_connected_plan_does_not_fold_case_for_a_standing_computed_column`
(`crates/pbps-cli/tests/flow.rs`): in a case-sensitive database, retyping `A`
is refused by an offline `plan` and plans and applies connected, and retyping
`a` is refused by the edge. Also by the unit
`a_connected_plan_leaves_a_standing_computed_column_to_the_catalog`: the
catalog screen lets a standing column's input retype and its function's alter
through, the text screen refuses both, and a re-added column's call is refused
under either.

<a id="dec-1609-1"></a>

**DEC-1609.1. A partition's own default whose stored text would be its
parent's is refused at `plan --db`, from a deparse in a temporary table in a
transaction of its own that is always rolled back (#1609).**

Superseded by [DEC-3441.1](apply-guard.md#dec-3441-1) (#3441): a connected
`plan` stores no DDL on the target, and the apply's closing check gives the
answer, naming the partition, the column, both texts and the remedy.

The reader takes a partition's default as the parent's when its
`pg_get_expr` text equals the parent's (DEC-1578.1). A declared own default
written differently from the parent's but stored the same, `(1)` beside `1`,
or `('x'::text)` beside `'x'`, applies, then reads back as no default of its
own, and the apply's closing check refuses it after every statement ran.

Measured on 16.15 and 18.6:
- `(1)` and `1` are both stored as `1`; `'other'` on a text column is stored
  as `'other'::text`. Only the engine knows the stored text.
- A `READ ONLY` transaction refuses `CREATE TEMP TABLE`, so the deparse cannot
  share the spelling reads' transaction and gets its own, rolled back whatever
  happens.
- Without the `TEMP` privilege on the database `CREATE TEMP TABLE` is refused.
- An event trigger on `ddl_command_end` fires on `CREATE TEMP TABLE` and on
  each `ALTER`; its writes roll back with the transaction, but not all it
  does: one calling `nextval` left the sequence three calls on after the
  probe rolled back (#1669).

**The deparse.** Only a candidate is asked about: a partition's own declared
default on a column whose parent declares one, with a declared text that
differs. None, and no DDL runs. Otherwise one temporary table holds a column
pair per candidate, typed as the column is, and each pair gets the parent's
text under the parent's schema path and the partition's under its own, which
is the path the emitter writes each under, built by the emitter's own
`write_path` with `pg_temp` last, so an unqualified name resolves as it will
at the apply: without `pg_temp` on it the engine searches the temporary schema
first, and a name the probe's own table shares would reach that table
(#1659). The transaction first takes every parser setting the
apply pins (`session_pins!`), not only the deparse's: measured on 18, a
database's `transform_null_equals = on` stores `(false = NULL)` as `(false IS
NULL)`, which the apply, pinned off, stores as `(false = NULL::boolean)`. Equal `pg_get_expr` texts are refused, naming the
partition, the column, both texts and the remedy: drop the partition's own
default, it is the parent's.

**One statement, never a batch.** The declared text is the tail of an
`ALTER TABLE` sent through the extended protocol, which the engine refuses
when it holds a second command. Through a batch, a text such as `1; COMMIT;
CREATE TABLE …; COMMIT; BEGIN; SAVEPOINT …` ended the probe's transaction and
committed SQL of its own (measured on 18), while a connected `plan` is
read-only (SPEC §9.8). Such a text is unasked, with its warning.

**Why not `EXPLAIN` or `SELECT`.** The planner folds constants, so the text it
shows is not what `pg_attrdef` stores. Only storing the default gives the
stored text.

**No DDL under an event trigger.** Before storing anything the probe reads
`pg_event_trigger` for one on `ddl_command_start`, `ddl_command_end` or
`sql_drop` that is not disabled; with one, or with that read failing, it runs
no DDL and every candidate is unasked, naming the trigger (#1669).

**Unasked is not clean.** A candidate whose type cannot be named, an enabled
DDL event trigger, or a deparse that fails (no `TEMP`, an expression that does
not resolve yet because the plan creates what it names), is not a finding. It
is a warning that it was not checked before the plan, and the apply's
closing check still refuses a wrong recording. A connected plan reports it
where its other warnings go: on stderr in human output, and in `--format json`
as the warning finding `plan.partition-default-unasked` inside the one
envelope, with nothing beside it (SPEC §9.8; #1660). Pinned on 16 and 18 by
the CLI's `an_unasked_partition_default_is_a_warning_in_the_json_plan`.

Pinned on 16 and 18 by the CLI's
`a_partitions_own_default_stored_as_its_parents_is_refused_before_the_plan`:
- an own `(1)` beside the parent's `1`, and a new partition's `('x'::text)`
  beside `'x'`, refuse `plan --db` naming both and the remedy, write no plan
  file, and leave no temporary table behind;
- negatives: own defaults the engine stores differently (`2`, `'other'`, `'y'`)
  plan, apply and verify, and a row inserted into the partition takes its own;
  so does an own `(false = NULL)` beside the parent's `(false IS NULL)` under a
  database that sets `transform_null_equals = on`.
- a declared text that ends the transaction and creates a table commits
  nothing, and is warned about as unasked.
- an own `('pbps_1609'::regclass)::oid::bigint` beside the parent's
  `app.pbps_1609` reaches the schema's table, not the probe's, and is refused
  as the parent's (#1659).

Also by the CLI's `a_ddl_event_trigger_leaves_the_partition_default_probe_unrun`,
on 16 and 18: with an enabled `ddl_command_end` trigger calling `nextval`, the
plan leaves the sequence where it was and warns naming the trigger; disabled,
the pair is asked and refused as the parent's (#1669).

<a id="dec-1459-1"></a>

**DEC-1459.1. A connected SQL Server plan compares what an added computed
column calls with the functions it changes under the database's collation
(#1459; amends DEC-1460.1).**

**Context.** A computed column the plan adds, new or again, has no catalog
edge for its new expression, so DEC-1460.1 leaves it to the differ's text
screen. That screen folds case and nothing else. Under
`SQL_Latin1_General_CP1_CI_AI` a column re-declared as `([dbo].[cafe]([a]))`
calls `dbo.café`; with `café` altered in the same plan, the screen saw no
call, the column was re-added before the alter, and SQL Server refused the
alter inside the apply (3729).

**Decision.** `refuse_added_computed_calls` reads, from each added computed
column's expression, the two-part names it calls in code, a pair an opening
parenthesis follows (`Dialect::qualified_calls`), and asks the engine which of them name a
function the plan creates, alters or drops under the catalog collation, as
`column_names_alike` does for DEC-1431.1. A match refuses the plan by name:
"computed column dbo.t.c calls `dbo.café` as `dbo.cafe`". It reads no
`sys.sql_expression_dependencies` and needs no grant beyond the connection.

**Why not compile the expression.** Binding it by the engine, by adding the
column inside the planning transaction or on a scratch database, would be
exact, but `plan --db` would then take a schema lock on a live table or need
`CREATE DATABASE`. A computed column calls a function only by a two-part
name, so the names it calls and the collation that compares them decide
which function it calls. The maintainer chose this (2026-10-08).

**A column's method.** `geo.STAsText()` over a spatial column has a call's
shape too. Measured on 17.0 under `CI_AI`, where `[géo]` and `geo` are one
schema: while a function `géo.STAsText` exists the engine rejects the call as
ambiguous (Msg 327), and a function created after the column leaves the
table's computed columns unloadable (Msg 474). One dropped before the add is
gone, and the add binds the method. So a call whose first part is a column of
the table, as declared, is not refused for a function the plan drops, and
still is for one it alters or creates.

Only a column of a type with methods is such a receiver (#1677): `geography`,
`geometry`, `hierarchyid` and `xml`, all there are, since the model's type
catalogue has no user-defined CLR type. On an `int` column `xe`, the call
`[xe].[f]([a])` beside a dropped `[xé].[f]` is the function's, and is
refused; before #1677 any declared column exempted it, and the add failed
inside the apply. Pinned by the live
`a_call_on_a_column_without_methods_is_a_call_to_the_function`.

Pinned by the live `a_readded_computed_columns_calls_are_compared_under_the_collation`
(`crates/pbps-cli/tests/flow.rs`): under `CI_AI`, re-declaring the column as
`[dbo].[cafe]` while `café` is altered is refused at `plan --db`, and
re-declaring it to call `dbo.g` plans; adding `([geo].[STAsText]())` over a
geography column while dropping `[géo].[STAsText]` plans, applies and
verifies. Also by the units
`an_added_computed_column_is_refused_by_the_collations_reading_of_its_calls`
(another schema, a spelling the collation keeps apart and a view's drop
refuse nothing) and `qualified_calls_are_read_from_code_as_written` (no name
from a literal or a comment, across a call, or without a parenthesis, so not
a spatial column's property).

<a id="dec-1461-1"></a>

**DEC-1461.1. The rename search keeps a module drop the computed edges placed
among the drops in its place among them (#1461; amends DEC-1366.1).**

*Amended by [DEC-1680.1](#dec-1680-1): the search now has the edges' own
constraints, and the place is kept only for a module drop no edge orders.*

**Context.** DEC-1431.1's pass moves a function's drop to after the last
removal of a computed column that calls it, and so between two table drops
when the function is schema-bound to the second: `DROP TABLE dbo.u`,
`DROP FUNCTION dbo.g`, `DROP TABLE dbo.lookup`. Where a name only the catalog
holds made DEC-1366.1's search reorder the renames, the search put every
rename and drop of its region first and every other change after them, and a
module drop is neither. `dbo.g` then dropped after `dbo.lookup`, which SQL
Server refuses while `dbo.g` is bound to it.

**Decision.** A module drop placed after the region's first rename or drop is
one of the region's drops. The drops keep their order among themselves in the
search, so the function stays between the two tables, and a rename may still
move around it: a module drop claims no name, and the walk sees the name it
frees. A module drop the edges left
alone runs in class 0, before the first rename or drop, and keeps its place
outside the region.

**Why not the edges as constraints.** Handing the search the edges would
order the drops again, which the differ and DEC-1431.1 have already done, and
needs them carried from that pass into this one. The search's own rule, that
drops keep their order, places the module drop correctly once it is counted
among them.

**Limit.** That rule is stricter than the edges: the module drop is held
among *all* the region's drops, where the edges only need it after its
release and before a table it is bound to. Which name a rename's default
takes depends on what is free when it runs (DEC-981.1), so a function that
holds a default's generated name can need to drop later than its fixed place,
after the rename has taken the fallback. Such a plan is refused at
`plan --db` with DEC-1366.1's remedy, splitting it, and nothing runs. Giving
the search the edges' own constraints is #1680.

Pinned by the live `computed_function_drops_keep_their_place_when_the_renames_are_searched`
(`crates/pbps-cli/tests/flow.rs`): with a default adopted as `s1.c` forcing
the search, `dbo.g` drops between `dbo.u` and `dbo.lookup`, and the plan
applies and verifies. Also by the unit
`a_module_drop_among_the_drops_keeps_its_place_in_the_search`, whose negative
keeps a module drop ahead of the region out of it.

<a id="dec-1545-1"></a>

**DEC-1545.1. An ordinary managed table declared in its parent's `partitions:`
under its own name is attached and keeps its rows, provided it already has
its parent's columns; what it keeps of its own is brought to the declaration
in the same plan, and its column uids leave the ids file (#1545).**

**The declaration.** The maintainer chose it on the issue (2026-10-08). The
table's entry moves from its own file into its parent's `partitions:`, under
the same name and so the same table uid. This mirrors DEC-1544.1's detach.
No identity intent is added: the name does not change, so the declaration's
move, which git records, is the intent. Renaming and attaching at once stays
refused.

Measured on 16.15 and 18.6:

- `ATTACH PARTITION` makes the table's columns inherited (`attislocal` false).
  A table in its parent's column order then reads back as a partition the
  model holds.
- The engine refuses a column the parent lacks, another type or collation, a
  nullable column where the parent's is NOT NULL, a generated column where
  the parent's is plain or the reverse, an identity column on 18, and a
  parent's CHECK the table does not hold under the same name.
- A table in another column order keeps that order, which the reader does not
  hold.
- An index, a primary key, a unique constraint or a foreign key that matches
  one of the parent's is adopted as its clone, under the table's own name and
  whatever its storage parameters; an index whatever its sort order (`DESC`,
  `NULLS FIRST`), though not under another collation, operator class,
  `INCLUDE` list or method. Of several matches, the first by oid is adopted. A foreign key with other referential
  actions is not adopted. One the table lacks is built, under a name the
  engine chooses. A foreign key of
  the table's own stays its own, which no partition holds yet. A parent's
  CHECK on the table becomes the inherited copy, and the table's other checks
  stay its own.
- The table keeps its own defaults and is given none of its parent's.
- A row outside the range, or with a NULL in a key column, fails the attach
  (`partition constraint … is violated by some row`). So does a duplicate
  under the parent's key, a row the parent's foreign key does not find, and a
  row of the parent's DEFAULT partition inside the range.
- A column the table dropped before the attach stays `attislocal`.

**The shape**, refused by name (`AttachedShape`) as a change for an earlier
plan. The table must hold:

- its parent's columns, by name and in order, with the same types (in the
  dialect's spelling), collations, identities and generations; a description
  and a deprecation are annotations the catalog does not hold, and are not
  compared. A generated column is refused when the table is in another schema
  than its parent: the engine does not compare generation expressions as it
  attaches and keeps the table's, so the same text calling another schema's
  function would compute the column differently in each partition (measured
  on 18). The remedy is to move the table to its parent's schema first;
- NOT NULL wherever its parent's columns are;
- no primary key, or one on the parent's key columns;
- no unique constraint or foreign key that is not one of the parent's,
  matched one to one by definition, storage parameters aside as the engine
  matches them;
- each of the parent's checks under the same name. A check and a generation
  expression are compared as the engine compares them, by what they parse to.
  A connected plan reads that from the engine's own spelling of both standing
  objects (`diff_read_back`, the read-back before the recorded texts are put
  in its place): measured on 16 and 18, `n>0` and `n > 0` both read
  `CHECK ((n > 0))`, and the attach accepts them. Offline there is no such
  spelling, so they are matched by name and kind alone. An offline plan is
  never applied, and a refusal there would also keep it from writing the
  identities the connected plan needs;
- no replica identity, no `data:` and no other setting a partition does not
  hold;
- no trigger on it, and no foreign key of another table referencing it. A
  declared trigger is refused as the plan is made. An unmanaged one is not
  in the declarations under `unmanaged: ignore`, and the engine attaches
  over it, but the reader then refuses the whole tree, so a staged attach
  would commit before its checkpoint failed. The pre-flight therefore counts
  every non-internal trigger on the table from the catalog, before the first
  statement, as the reader's purity does (#1642 review).
- no column grant on it. A column-level grant is never declared (SPEC §5),
  so no plan removes one, and the engine keeps it as it attaches, measured on
  16 and 18, while the reader refuses a partition column that holds one. For
  the reason the triggers are counted, the pre-flight counts every column of
  the table with an ACL, whoever holds it (#1642 review). A revoke leaves the
  ACL NULL again.

The parent must be a partitioned table before the plan. Attaching as the
DEFAULT partition, refused here at first, is DEC-1639.1.

**What it keeps of its own** is compared with the declaration as a standing
partition's is (DEC-1581.1). The differ reads the table as the engine leaves
it after the attach:

- the indexes the parent's do not match, storage parameters aside, and the
  checks that are not the parent's;
- its persistence and storage parameters;
- a default whose text is not its parent's, or any default when the table is
  in another schema than its parent, where the same unqualified text may name
  another schema's object;
- a NOT NULL its parent's column does not have.

The table's kinds and `SetPartitionDefault`/`SetPartitionNotNull` then bring it
to the declaration: a drop in class 2 before the attach, everything else
after it. A column with no default where its parent's has one has nothing the
model can hold, so it takes its parent's back (`SetPartitionDefault` with the
fallback) unless it declares its own.

**Which index the engine adopts** is left to no guess. A plan does not know
which of several matches comes first by oid, and an adopted index keeps its
name as the clone. So for each of the parent's indexes, at most one of the
table's matching indexes is left: one whose name the declaration does not
give an index of its own. Every other match is dropped before the attach, and
one the declaration keeps is added after it. With none left, the engine
builds the clone under a name of its own choosing (`t_n_idx`, measured on
18). A declared name that the engine's choice then takes is #1558's class.
An index with an expression or a filter is never left for the engine to
choose, in any schema. The engine matches what each is bound to and how it
parses, which the text does not say: `n+1` and `n + 1` are one index to it,
and in another schema the same text may call another function. So every such
index is dropped before the attach, and one the declaration keeps is added
after.

**A key or unique constraint is not left to compete** with a parent's plain
index either. A parent's plain index adopts a matching index whether or not
a constraint stands on it, while a parent's key or unique constraint adopts
only one that has one. Measured on 16 and 18, a parent's `UNIQUE INDEX (a)`
made before its `UNIQUE (a)` takes the index of the table's `UNIQUE (a)`. The
constraint stays the table's own, and the parent's is built a clone beside
it, a tree the reader refuses. Which comes first is the oid order no plan
knows. So the table's key or unique constraint whose index a parent's plain
unique index could take is dropped before the attach, and the engine builds
both clones; `refuse_partition_changes` admits those two drops on a table
the plan attaches, and only there.

**A function rebuilt in the same plan** reaches the attached table's checks.
Measured on 16 and 18, a check the table holds as its parent's becomes the
parent's inherited copy once attached (`conislocal` false), which the engine
refuses to drop on its own and the parent's drop takes with it. So the
module's dependents leave it out (`its_parents_once_attached`): the parent's
own check, declared, is removed and restored around the rebuild, and both
reach the partition as they recurse. Only when the module's drop comes
before the attach is the table's copy removed by itself, and it is never
put back. A check the partition declaration keeps as its own is no copy:
it stays the table's across the attach and is woven as any declared check.

**The attach validates the parent's foreign keys** over the rows it brings,
as `ADD FOREIGN KEY` does. So the parents a plan attaches to are ordered
with the tables that receive rows (`supply_order`), each after every table
it references. An attach whose parent references a table the plan writes
rows into, or attaches a table to, runs among the row changes at (11, 1), at
its parent's rank. That puts it after what fills the tables its parent
references, and before the rows of a table referencing the parent. Its own alterations of classes 9 and 10 follow it to (11, 2). A
staged plan never holds both, being one logical change. Pre-flight reads a
parent's rows, once a table is attached to it in the plan, as its own and
that table's together, so a foreign key into the parent is not refused for
child rows only the attached rows satisfy.
`refuse_partition_changes` admits these changes on a table the plan
attaches.

**Identity.** A table that holds column uids and is declared as a partition
is the one being attached. Its column uids leave the ids file, and the file's
diff in git records it. This is not a drop: no row or column goes, so there is
no tombstone and no drop intent. The parent's uids are untouched, so none is
duplicated. A plan the differ refuses writes no ids file, so a refused attach
loses no uid. A later detach gives the columns uids again (DEC-1544.1).

**The change.** `AttachPartition { uid, table, parent, bound, shape }`, plan
version 32. It sorts in class 7 with a created partition's `CREATE`, after
the detaches and drops of class 6 that free a range. Its risk is
`constraint`: no row leaves, but the engine checks every row against the
bound and builds or checks the parent's keys and foreign keys over them. SQL
Server refuses it.

**The statement** is one `ALTER TABLE parent ATTACH PARTITION t FOR VALUES …`,
pbps's alone and every name qualified, so it runs on the empty path
(DEC-1564.1). The estimate says it reads every row and holds the table
exclusively. Avoiding the scan with a CHECK that implies the bound was left to
#1638 by the maintainer's choice.

**The pre-flight** asks two counts, before any statement:

- the table's rows outside the range or with a NULL key column, counted
  against the parent's key;
- the DEFAULT partition's rows inside the range, the probe a created
  partition already asks (DEC-1171.1).

A duplicate under the parent's key and a row the parent's foreign key does
not find are not counted. The engine refuses the attach on either, a
transactional apply changes nothing, and the `constraint` risk names the
hazard before approval.

**The apply's hold.** Once the table reads back as a partition, it is held to
the declared shape, as a created table is, and to the parent and range the
plan declares, which another session could change by detaching and attaching
it again. A staged read taken while statements remain, before the attach has
run, compares it as the ordinary table it was; once every statement has run,
an ordinary table there is movement. An attach the plan
leaves `UNLOGGED` is a new unlogged partition under the parent's referencing
keys, refused as a created one is (DEC-1595.1).

**The reader** skips a dropped column when it asks whether a partition's
columns are inherited. Dropping a column is the remedy the shape refusal
names, and the attach otherwise leaves a tree the model would not read
(amends DEC-1170.1).

Pinned on 16 and 18 by the CLI's
`a_table_is_attached_as_a_partition_through_the_cli`:

- an extra column is refused by name and the ids file is left unchanged;
- after the column is dropped, the attach is refused without its risk;
- the pre-flight refuses a row outside the range and a DEFAULT-partition row
  inside it, and nothing changes;
- once those rows are gone, the attach applies, `verify` is clean and the
  next plan is empty;
- afterwards the rows answer through the parent, the parent's default is back,
  the matching index is a clone, the dropped own index is gone, the own check
  stays, and the table's column uids are gone;
- a table already its parent's shape is attached in a staged apply.

Also by the live `an_attach_counts_the_rows_its_range_does_not_take`, which
pins a two-column key, NULL keys and `MINVALUE`/`MAXVALUE` against the
engine's own refusal, and by these unit tests:

- `an_ordinary_table_declared_as_a_partition_is_attached`;
- `an_attached_table_is_held_to_its_shape_once_it_is_a_partition`;
- `an_attached_table_keeps_the_records_of_what_stays_its_own`;
- `a_table_is_attached_in_one_unscoped_statement`;
- `a_partition_change_under_a_standing_parent_is_probed`;
- `an_unlogged_partition_under_a_permanent_key_is_refused_by_name`.

*Amended by [DEC-1632.3](#dec-1632-3): a trigger on the table no longer
refuses the attach. It stays the partition's own, or the plan drops it before
the attach, and the pre-flight counts only one named as a row trigger of the
parent that the plan does not drop first, which the engine refuses to attach
over.*

*Amended by [DEC-1671.1](#dec-1671-1): the three drop rules (every
expression or filtered index, one left per index of the parent's, contested
keys) and the refusal of an own exclusion give way to one loose drop.*

<a id="dec-1680-1"></a>

**DEC-1680.1. The rename search moves a module drop the computed edges ordered
between what it waits for and what waits for it, by the pairs DEC-1431.1's
pass hands it (#1680; amends DEC-1461.1 and DEC-1366.1).**

**Context.** DEC-1461.1 held such a module drop in its place among *all* the
region's drops, which is stricter than its edges. A function holding a
default's generated name can need to drop after a rename into that table's
name: run first, it frees the name, the rename's default takes it
(DEC-981.1), and a check claiming it collides. Its fixed place between two
table drops ruled out that order, and the plan was refused at `plan --db`.

**Decision.**
- `computed_order::drop_precedence` gives, after DEC-1431.1's pass, each pair
  of a change and a drop that waits for it. It uses `release`'s own rule,
  shared through one function: a function's drop waits for each removal of a
  computed column that calls it; a module's or table's drop waits for each
  drop of something schema-bound to it.
- Two waits are added to that rule, because a module drop can now move later.
  A computed column's drop waits for the drop of each module schema-bound to
  it: SQL Server refuses it while such a module stands. The class order runs
  a module drop (class 0) first, but DEC-1431.1's pass, and now the search,
  can move it later. A column's drop waits for the drop
  of each computed column of its table that reads it, which a computed drop
  moved after such a module could otherwise pass, out of the class order
  (2 before 5) that kept it first. `release` moves them as it moves the
  others.
- `order_computed_by_edges` returns the pairs. The plan pipeline passes them
  to the rename search. Nothing reorders the plan between the two passes.
- In the search, a module drop in the region moves like a rename only when
  all three hold:
  - a pair names it;
  - the catalog read found an object under its name, so its drop frees one;
  - a table rename can claim that name under the collation: its target, a
    transfer's stop, a moved default's generated or fallback name, or a
    carried child's name, which is the read's child of the renamed table
    itself, as `carried_destinations` reads it
    (`NameFacts::module_drop_matters`).

  The renames are the only claims among the drops. A claim after them runs
  after every module drop in any order, so no other place can differ.
  A module drop a pair ties to a movable one, directly or through other
  module drops, moves too. A function the movable one is bound to drops after
  it, and held fixed it would pin the movable one in front of it.
  A module drop ahead of the renames and drops (class 0) joins them by the
  same rule when a pair names it. One that must only precede a table it is
  bound to is not moved by DEC-1431.1's pass, yet a rename can need to run
  before it. Every other change ahead of them still runs first.
- A module drop that moves only through a pair, a follower, is never a
  choice of its own. It runs as soon as everything it waits for has run. It
  frees no name a rename claims, so no other place for it can clear what that
  place does not.
- This closes the class the review rounds kept finding: drops are free to
  commute in the walk, since a drop only frees names. So the only drops worth
  branching over are those a rename can tell apart. The search still branches
  over the renames, those module drops and the fixed drops' order against
  them, as DEC-1366.1 does, under its trial bound and its two-plan remedy. Made
  movable without this, a table's drop releasing a dozen functions
  multiplied the orders past the search's bound. That happened with names
  nothing held, and again with names only added checks claimed. A claim the
  list misses leaves the drop in DEC-1461.1's place. Every candidate, renames, these module drops and the region's next
  fixed drop alike, is tried only once everything it waits for in the region
  has run. A pair whose earlier change ran before the region is met.
- Any other module drop keeps DEC-1461.1's place among the drops. So does
  every drop when no edge was read.

**Why the pairs and not the edges.** The search orders positions in one plan;
the pairs say exactly which positions must precede which, by change, and the
catalog names and collation they were decided under stay in DEC-1431.1's pass.

Pinned by:
- `a_module_drop_moves_between_what_its_edges_order_it_after_and_before`
  (`crates/pbps-cli/src/object_order.rs`). It runs #1680's example, and has
  two negatives: without the pairs the plan is refused as before, and with
  the function schema-bound to the table dropped before the rename it is
  refused rather than moved past that drop.
- `a_module_drop_among_the_drops_keeps_its_place_in_the_search`, now also
  with its pairs.
- `a_module_drop_that_frees_no_name_keeps_its_place` and
  `a_module_drop_whose_name_no_rename_claims_keeps_its_place`: a table's drop
  releases eleven function drops. Their names are held by nothing in the
  first test and claimed only by added checks in the second. In both, the
  rename is still free to run first; made movable, the drops exhausted the
  search. The example test's negative keeps a function the catalog does not
  hold out of the movable set, and `a_transfer_claims_only_its_own_tables_children`
  counts only the renamed table's children as a transfer's claims.
- `a_module_drop_tied_to_a_movable_one_moves_with_it`: the example's function
  is bound to another dropped function, which moves with it to after the
  rename.
- `a_follower_module_drop_is_placed_not_searched`: a function the rename
  must run before, bound to eleven functions the plan drops. The followers are
  placed after it without branching; searched as choices, they exhausted the
  bound.
- `a_leading_module_drop_a_pair_names_moves_too`: a class-0 function that
  must only precede the table it is bound to moves after the rename, while a
  class-0 drop no pair names stays first. Without the pair the plan is
  refused.
- `what_a_released_function_is_bound_to_follows_it`
  (`crates/pbps-cli/src/computed_order.rs`), on the pairs themselves.
- `a_computed_drop_follows_the_module_bound_to_it_and_its_inputs_follow_it`
  (the same file). It orders a table's drop, then the function it releases,
  then a computed column the function is bound to, then the column that
  computed column reads, and checks their pairs. Its negative: unbound, both
  drops keep their place. The search test above also refuses to move the
  function past a computed drop bound to it.

<a id="dec-1663-1"></a>

**DEC-1663.1. The partition-default probe runs only on a catalog no
untrusted role can change, and tells a failure by its SQLSTATE, never the
engine's words (#1663, #1707; amends DEC-1609.1).**

Superseded by [DEC-3441.1](apply-guard.md#dec-3441-1) (#3441) for the probe:
there is none to guard. The walk stays for the input-path gate, the
admission rule and the user-type reads, which still use it.

Storing a declared
default parses it as the deployer. Measured on 16 and 18, the parse runs
neither a domain's CHECK for a literal of the domain itself nor a user
cast's function. It does run a domain's CHECK when it reads a literal as a
composite, array or range over that domain: `record_in` and `array_in` call
the element's input function, which for a domain is `domain_in`. A role
with `CREATE` in any schema can own such a domain, and a check that calls
its PL/pgSQL function ran with the deployer's privileges and raised a table
only the deployer could read. The rollback took back no read, and the error
text carried it to the output.

The issue offered two fixes: run the probes as a role with no data access,
or refuse types whose functions an untrusted role owns. The first needs a
role pbps would provision in every target, with `USAGE` on whatever schemas
the declared texts name. The second, as written, reads the wrong functions.
Measured, a non-superuser cannot create a base type or a shell type, so
neither a range's `canonical` nor a type modifier function. Every input
function the parse reaches is a superuser's; what another role can write is
a domain's CHECK.

A check present when the probe looks is not the only one it can meet.
Reading the dangerous kinds of object failed five ways in review (#1706):
between the read and the store, measured on 16 and 18, the owner of a
domain with no check can add a `NOT VALID` one; the owner of a composite or
a table can give it a column of a new domain; a role that can create in a
schema, or create a schema in the database, can create the type a declared
text names; a role holding `ADMIN` on another can grant it with `SET` to
one of its own; and a member that only inherits the deployer was taken for
it, though `current_user` tells them apart under a row security policy.
Catalog lookups see what other sessions commit mid-transaction, and nothing
locks a type against `CREATE` or `ALTER`, so no read of the present state
holds until the store. The rule is instead that the catalog is closed
(#1707): a role is trusted when it is a superuser or can `SET ROLE` to the
current role or to a superuser, and from every other role the probe walks
`pg_auth_members` along memberships granted with `SET`, `INHERIT` or
`ADMIN`. When anything a walk reaches is the current role or a superuser,
owns any object in this database (a `pg_shdepend` owner row, whatever the
object's kind), or holds `CREATE` on the database or on a schema, nothing is
stored and each pair stays unasked with a warning naming the untrusted
roles, as under an event trigger (#1669); the apply's closing check still
refuses a wrong recording. Predefined roles act only through their members,
so `pg_database_owner` counts only under another database owner. The walk
is wider than any one role can use, and it counts a concurrent session's
temporary objects; both only leave the probe unrun more often, never run it
where it should not. Under the single-deployer assumption (SPEC §7.6), a
database pbps manages alone keeps the probe. A function a trusted one calls
by name inside its body is not seen; that body is its trusted owner's to
write, and the apply would run it all the same.

Another session's temporary schema is outside that rule: any role with
`TEMP` on the database, `PUBLIC`'s by default, creates objects there, and
the role can empty it before the read and fill it after. Counting `TEMP`
would leave the probe unrun in nearly every database with a second role.
Measured on 16 and 18 instead, those schemas belong to the bootstrap
superuser with no grant, so a non-superuser is refused `USAGE` on one, and
no `search_path` searches another session's. Only a superuser reaches one,
and only by naming it. So a pair whose declared texts or column type
contain `pg_temp`, `pg_toast_temp` or a `U&` escape, in any case, stays
unasked with a warning (#1706). The text is read, not the parse, since the
parse is what runs the check. An identifier cannot be split by a comment or
quoting, and `U&` can spell one without its letters. A literal that only
mentions the name costs a warning, never a wrong answer.

A failure inside the probe is reported as "the engine refused it (SQLSTATE
22P02)", never the server's text. That text is whatever the code the parse
reached chose to raise, with what it read. The row and bound spelling reads
(DECISIONS 101, 106; DEC-1170.1) cast only to the types pbps spells, under
an empty `search_path`. They run built-in input functions only and keep
their text.

Pinned on 16 and 18 by the CLI's
`an_untrusted_domain_check_leaves_the_partition_default_probe_unrun`:

- a role's domain whose check counts its runs and raises a deployer-only
  table, reached through a composite literal in a declared default, leaves
  the pair unasked with the role named; the check never runs and the
  table's contents appear nowhere in the output;
- each alone leaves the pair unasked with the role named (#1707): a domain
  with no check, a composite and a table it owns in a schema it can no
  longer create in; `CREATE` on the database; `ADMIN` on the deploying role
  without `SET` or `INHERIT`; `INHERIT` on it without `SET`;
- without it, and beside a domain the deployer owns that calls only
  built-ins, the pair is asked and refused as the parent's;
- a default naming a composite over a domain in another session's
  temporary schema, held by the deployer so the catalog is closed, leaves
  the pair unasked, and that check never runs (#1706);
- a default the engine refuses is told as `SQLSTATE 22P02`, without the
  server's words.

The text check's spellings are pinned by
`a_text_that_could_name_a_temporary_schema_is_told_by_any_spelling` and
`a_text_naming_no_temporary_schema_is_still_asked`.

<a id="dec-1687-1"></a>

**DEC-1687.1. A standing range-partitioned parent's columns change as a
table's do, the engine recursing each change into every partition, and each
partition's own default and NOT NULL follow the parent's change on their
column (#1687).**

The first of #1546's four slices (leon, 2026-10-08): columns here, then
indexes (#1688), keys, checks and foreign keys (#1689), and renaming the parent
(#1690). Until DEC-1170.1 every change to a partitioned parent was refused.

Measured on 16.15 and 18.6, on a populated tree:

- `ADD COLUMN` (with a default, NOT NULL, or generated), `DROP COLUMN`,
  `ALTER COLUMN … TYPE` and `RENAME COLUMN` on the parent recurse into every
  partition, under `AccessExclusiveLock` on each. No partition can add, drop,
  retype or rename an inherited column alone.
- A partition-key column cannot be dropped or retyped. It can be renamed, and
  the key follows it (`RANGE (ts)` becomes `RANGE (at)`).
- `SET DEFAULT` and `DROP DEFAULT` on the parent recurse and **overwrite a
  partition's own default** (DEC-1578.1). `ONLY` leaves the partitions alone,
  but then the partitions created earlier lack the parent's default, which the
  reader's tree purity refuses.
- `SET NOT NULL` recurses. `DROP NOT NULL` recurses too, and a partition's own
  NOT NULL that predates the parent's **survives on 18 but not on 16**. A NOT
  NULL a table brought to its attach does not survive it on either version.
- A partition's own default follows a column rename.

**What is planned.** On a parent that stands before and after the plan, the
following are admitted with no new change kind: `AddColumn`, `DropColumn`,
`RenameColumn`, `AlterColumnType`, `AlterColumnNullability`,
`AlterColumnDefault` and `SetColumnDeprecated`. These stay refused by name:
- a key column's drop or retype, a drop asked of the base key and a retype of
  the declared one, since one plan can move a name off the key's column and
  another column into it;
- an identity column added, whose partitions cannot be read back yet (#1681);
- a generation expression changed in place;
- any of these but a deprecation while the same plan attaches a table under
  the parent, or detaches or drops one of its partitions. A dropped
  partition's rows still stand when the pre-flight probes the parent's column. The transition meets the parent's
  columns as they stand at its statement, and the table on its other side
  holds them as declared at the other end of the plan, so each column change
  would need its own place against each transition. The remedy is two plans,
  the columns first or the partitions first.

Three more combinations were refused here as well, because the pre-flight,
the apply guard and the connected passes looked a partition's column up by
the partition's own name: a partition's own check or unique index beside its
parent's change to the column it reads, a name passing from one column to
another, and a function rebuilt under a partition's part on a changed
column. DEC-1699.1 gives each consumer the partition-to-parent relation and
admits all three. The transitions above stay refused: they are a question of
where each column change goes against each attach or detach, not of which
table a column belongs to.

A key column renamed is not a change of the partitioning.

**The partitions' own** (`diff_partition_columns`), compared through the
parent's renames and drops in the same plan, matched by the column's identity
rather than its name, since one plan can drop a column and rename another into
its name:
- **A rename** carries a partition's own entry with it, and plans nothing.
- **A drop** takes the partition's own entries on that column, and plans
  nothing.
- **A default the parent sets or drops** is followed by each declared own
  default on that column, set again. The connected pass
  `after_their_parents_defaults` (#1588) already did this for a `SET`, and
  `DROP DEFAULT` is the case it does not cover.
- **A NOT NULL the parent drops** is followed by every partition brought to
  its declaration: its own NOT NULL set, or dropped where 18 would keep one
  from before.
- **A NOT NULL the parent sets** holds every partition, so a partition's own,
  which validation then forbids the declaration to keep, is left to it rather
  than dropped after.

These partition changes sort at (9, 4), after their parent's change of class 9,
which includes a retype that changes the column's nullability with it. A
partition the same plan creates under a parent whose columns change sorts at
(9, 5): it is created with its own default or NOT NULL on a column the parent
may only now add or retype. The connected pass that holds an added column
behind the function its default calls (`after_their_functions`, DEC-1364.1)
holds such a partition behind the column too, and one whose own index or
check names the column. So it does a standing partition's own default, NOT
NULL, index or check on the column. A default's change names its parent; a
NOT NULL, index or check waits only when the declared schema shows its table
is one of the parent's partitions. A cycle is refused with its two-plan
remedy.

The pass reads the declared partitions for what reads the column through a
partition. A view or routine that names a partition, and a row written into
one, waits behind the parent's added column as one naming the parent does.
Otherwise a view's `*` over the partition would be bound before the column is
added, and would never gain it (measured on 18).

**Why not drop the partition's own NOT NULL before the parent's tightening.**
It would leave no local NOT NULL behind on 18, but it orders a partition
change before its parent's in a class that otherwise follows the parent. And
the leftover is harmless until the parent drops its NOT NULL again, which the
rule above already handles.

**The apply guard.** The undo of a plan's column renames (`Renames::apply`)
renames a parent's key and a partition's own column entries too, and a
partition's own index columns, all looked up under its parent's name, so both
reads compare under one set of names. The differ brings the base forward
through the same function, so a partition's own index the engine's rename
carries is not dropped and added again. A partition of a parent whose column the
plan drops, renames or makes NOT NULL is held field by field, to what the
parent's change leaves it. Otherwise it would be compared whole and called
moved. Where the parent's column names change hands in the plan (DEC-541.1), or a
dropped column's name is taken by a rename or a new column, undoing would put
two columns' own entries under one name or cannot be built, so a partition's
own entries, and the parent's key, are compared under the names the plan
leaves instead, as the parent's columns are. A partition held field by field for its parent's change
alone is still held to being there: one dropped or created by another session
is movement, as the whole-table comparison would have called it.

**The recorded spellings.** A partition's own default is recorded in its
declared spelling under the partition (DEC-1581.1), and the plan names only
the parent's rename or drop. So the apply carries the parent's column rename
or drop into its partitions' records, reading the partitions from the state it
records. Otherwise the next plan overlays nothing on the engine's respelling,
and plans the default again.

**The cost estimate** names the recursion. On a partitioned table it says the
statement recurses into its partitions, how many, and the lock it takes on
each. Rows and rewrite stay unknown, since ADR-0012 did not measure
partitioned tables.

Pinned by:
- `a_partitioned_parents_columns_change_and_its_partitions_keep_their_own`;
- `a_partitions_own_column_overrides_are_its_own_through_a_detach`;
- `a_partition_key_and_a_partitions_own_columns_follow_the_parents_renames`;
- `a_partitions_own_columns_set_by_someone_else_are_movement`;
- the CLI's `a_partitioned_parents_columns_change_through_the_cli`, on 18 and
  on 16.

<a id="dec-1699-1"></a>

**DEC-1699.1. A partition's column is its parent's in every consumer, which
derives the partition-to-parent relation from the schema it already holds
(#1699).**

A partition's columns, types included, are its parent's, and the engine
recurses every change to a parent's column into each partition. The plan
names that change by the parent alone, and a partition's own default, NOT
NULL, index or check by the partition. Every consumer that looked a column up
by `(table, column)` asked the wrong key wherever the two met. The #1692
review found nine instances of it, one subsystem at a time, and DEC-1687.1
refused the combinations instead.

**The relation is derived, not carried** (leon, 2026-10-09).
`pbps_model::Partitions` maps each partition to its parent and each parent to
its partitions, built from a schema with `Partitions::of`. The plan gains no
field, so no plan format or checksum changes. Each consumer builds it from
what it already has:
- the connected passes in `dependents.rs`, from the declarations;
- the pre-flight, through `Dialect::preflight_with`, from the read whose
  checksum matched the plan's baseline. `Dialect::preflight` is the same with
  no partitions. `explain` without a database lists the probes that way, and
  the apply's own pre-flight is the one that runs;
- `check_module_dependents` at apply, from the same read;
- the apply guard, from its two reads, as `Renames::apply` already did.

A tree is one level deep, since a partitioned partition is not held
(DEC-1170.1), so a partition's column has exactly one parent's column.

The connected passes and `check_module_dependents` read only the partitions
that stand through the plan: every one but those it attaches, detaches or
drops (`standing_partitions`). Such a table is a partition on one side of
the plan only, so the declarations and the baseline read disagree about it.
A parent's change reaches it only on one side of its own transition. Read off
the declarations, a parent's `DROP DEFAULT` was taken to release the default
of a table the plan attaches, and its own removal was left out. The apply,
reading the baseline where the table is not a partition yet, then refused the
valid plan (#1728 review). Its own removal is planned instead, as any
table's.

**The pre-flight** gives each partition its parent's renames, retypes, added
columns and recomputed generated columns as its own (`reach_partitions`).
A partition's own check is then skipped over a parent's retype, as a plain
table's is (DECISIONS 410). A unique index reads the partition's stored rows
under the names and types the engine leaves them with.

Two probes assumed a name the plan moves makes the probe fail by itself, and
a name passing from one column to another breaks that for plain tables too.
The catalog still holds the name for the column leaving it, so the probe runs
and reads the wrong column:
- a check is unchecked where the plan renames a column of its table into a
  name it drops or renames away, or adds a column under one;
- a partition's own NOT NULL on a column its parent adds is unchecked. The
  rows are not there to count, or the name is held by the column leaving it.

A filtered index's predicate was already left unprobed beside any rename or
added column of its table.

**The connected passes.** `weave` and `unaccounted` take a parent's change as
reaching a partition's part where the engine recurses it:
- `DROP DEFAULT` releases the partition's default, its own included;
- `DROP COLUMN` takes the partition's default and generated expression;
- a new generation expression replaces the partition's;
- `RENAME COLUMN` renames the column the part is on, so a removal or
  restoration the weave synthesizes is spelled as the column is named at its
  place.

A removal and a restoration stay exact. A parent's `SET DEFAULT` gives each
partition the parent's default, and a partition's own comes back only through
its own `SetPartitionDefault`, which has to be the change placed after the
module. Taking the parent's change as editing the partition's default would
leave that `SetPartitionDefault` unsplit and ahead of the rebuilt function.
When the weave moves a parent's change ahead of a module's drop, the change
keeps the parent's table. With the partition's name it would change the
partition alone. `after_their_parents_defaults` still puts each partition's
own default after its parent's `SET DEFAULT`, which overwrites it (measured
on 16 and 18).

**The apply guard.** A rename's undo is built for each read that holds the
rename's result alone. A read holding both names has not run the rename, or
holds a dropped column under the name the rename takes. Before this, both
reads were left alone when either held both names. So a column renamed into a
dropped column's name kept its index under two spellings, and a valid plan
was refused at apply. That held for plain tables too (measured on 18), and for
a partition's index carried by its parent's rename. A partition's own
entries were already compared under the names the plan leaves (DEC-1687.1).

**What this admits.** The three combinations DEC-1687.1 refused, each planned
like a plain table's, on a tree holding rows:
- a partition's own check or unique index beside its parent's change to the
  column it reads;
- a name passing from one column to another on the parent, the partitions'
  own entries on it following;
- a function dropped or rebuilt under a partition's part on a column the
  parent drops, renames or changes the default of.

Still refused, by DEC-1687.1: a parent's column change beside an attach, a
detach or a partition's drop under it.

**Why not carry the relation in the plan.** Design A on #1699 would serialise
it in the `ChangeSet`, so that the checksum pins it. Every consumer already
holds a schema that states the relation: the declarations at plan time, and
at apply the read whose checksum equals the plan's baseline, so the relation
cannot differ from the one the plan was made over. The field would have cost
a plan-format change and every `ChangeSet` literal, for nothing those
consumers cannot already read.

Pinned by:
- `a_partitions_column_is_its_parents` and
  `a_change_to_a_parents_column_reaches_each_of_its_partitions`;
- `a_partitions_probe_takes_its_parents_column_changes_as_its_own`;
- `a_probe_never_reads_a_name_this_plan_gives_another_column`;
- `a_rebuild_under_a_partition_follows_its_parents_column_changes`;
- `a_table_this_plan_attaches_keeps_its_own_removal_around_a_rebuild`;
- `a_column_renamed_into_a_dropped_columns_name_is_not_movement`;
- `a_partitioned_parents_columns_change_and_its_partitions_keep_their_own`;
- the CLI's
  `a_partitioned_parents_column_changes_reach_its_partitions_own_through_the_cli`,
  on 18 and on 16.

<a id="dec-1688-1"></a>

**DEC-1688.1. A standing range-partitioned parent's indexes are added and
dropped as a table's are, the engine recursing each into every partition,
and three combinations are refused by name (#1688).**

The second of #1546's four slices (leon, 2026-10-08). Measured on 16.15 and
18.6, on a populated tree:
- `CREATE INDEX` on the parent recurses and takes SHARE on every partition,
  each partition getting the engine's clone, which the reader leaves to the
  parent (DEC-1577.1). `DROP INDEX` takes the clones with it.
- A storage parameter given at the parent's `CREATE INDEX` reaches every
  clone. `ALTER INDEX … SET` is refused on a partitioned index, so a change
  to one stays refused, as every other change to a partitioned parent is.
- `CONCURRENTLY` is refused on a partitioned table, building or dropping.
- A unique index lacking a partition-key column is refused: "unique
  constraint on partitioned table must include all partitioning columns".
- A new parent index adopts a partition's own index that matches it, which
  becomes the parent's clone. The method, the keys in order with their
  classes, uniqueness, the predicate and the `INCLUDE` columns must match. A
  key's direction and the storage parameters need not: `(id DESC)` and an
  index `WITH (fillfactor = 70)` were both adopted.

**What is planned.** On a parent standing before and after the plan,
`AddIndex` and `DropIndex` are admitted with no new change kind. An index
under a new name is a drop and an add, as on any table. The pre-flight probes
a new unique index over the parent, which reads every partition's rows. The
cost estimate names the recursion and the lock on each partition, as it does
for a column change (DEC-1687.1).

**Refused by name, before any DDL:**
- **an index change with `strategy: online` on the parent.** The emitter
  would write `CONCURRENTLY`. Dropping the hint silently would lock every
  partition the operator asked to keep writable. The remedy is to remove the
  table's strategy for that plan.
- **a unique index without every partition-key column.** The engine refuses
  it, and the refusal names the missing column.
- **a new index that a declared partition's own index would be adopted
  into** (leon, 2026-10-08, on #1546). The adoption leaves the partition
  without its own index on every later read, and the next plan would create
  it again beside the clone. The remedy is to drop or rename the partition's
  own index in an earlier plan, or in the same plan, whose drop runs first.
  Only an own index standing when the parent's is built is asked: one a
  partition held before the plan and the plan does not drop, and every one of
  a partition the plan creates, which is created with them. Held, not equal:
  an own index kept across its parent's column rename is compared as renamed
  and never dropped, so it stands (#1737 review). One the plan adds to a standing
  partition is its own, because a partitioned parent's `AddIndex` sorts first
  in class 13, at (13, 0), before any partition's own (#1737 review). The
  parent's goes first, not the partition's last: last would put an own index
  after a replica identity naming it. A rank is no edge, and the resolver
  keeps only edges, so its graph carries a structural one from a parent's
  `AddIndex` to each `AddIndex` on its partitions (#1737 review). The
  dependents' weave keeps the plan's order among what it moves. Around a
  rebuilt function it restores the dependents it takes down itself, in the
  reverse of the order it takes them, so it takes a parent's index after its
  partitions' to restore it first (#1745 review).
- **an index change in a plan that attaches, detaches or drops a partition
  under the parent**, the same two plans a column change takes (DEC-1687.1).
  A detach checks its shape against the parent's indexes as they stood, and
  a unique index's probe reads the rows of a partition the plan removes
  before the index is built (#1737 review).

An offline `plan` reads its baseline from git. Until this PR, that baseline
left out the partitions a parent's file declares. Every standing partition
then read as absent: its own changes went unplanned, and its own index read
as one the plan creates (#1737 review). The git baseline now loads them as
the declarations do.

A predicate or an expression key is a possible match whatever its text, as
on the attach path (DEC-1545.1). The engine compares what each parses and
binds to: measured on 16 and 18, `WHERE n > 0` adopted an own `WHERE n>0`,
and `(n + 1)` adopted an own `(n+1)` (#1737 review). The refusal therefore
says the index "can take" the partition's own. It also refuses some indexes
the engine would not adopt, such as different predicates, or the same text
binding to another function under a partition in another schema. That class
of ambiguous adoption is #1671's, the resolver's to rehearse.

`ONLY` is not used. It leaves the parent's index invalid until every
partition's index is attached by hand, which is not one statement.

Pinned by `a_partitioned_parents_indexes_change_and_a_partitions_own_is_not_taken`
and by the CLI's `a_partitioned_parents_indexes_change_through_the_cli`, on 18
and on 16.

*Amended by [DEC-1671.1](#dec-1671-1): a standing partition's own index that
a new one might take is rebuilt around it, not refused.*

<a id="dec-1689-1"></a>

**DEC-1689.1. A standing range-partitioned parent's primary key, unique
constraints, checks and foreign keys are added and dropped as a table's are,
the engine recursing each into every partition, and two combinations are
refused by name (#1689).**

The third of #1546's four slices (leon, 2026-10-08). Measured on 16.15 and
18.6, on a populated tree:
- **Keys.** A primary key or unique constraint added to the parent recurses,
  each partition getting the engine's clone. One without every
  partition-key column is refused: "unique constraint on partitioned table
  must include all partitioning columns". A drop takes the clones with it.
- **Checks.** A check recurses as a clone. A partition's own check under
  the same name and expression is absorbed into it: it becomes inherited,
  and the parent's later drop removes it. With another expression, the
  engine refuses the add.
- **Foreign keys.** A foreign key from the parent recurses. A foreign key
  referencing the parent works. `NOT VALID` on one from the parent is
  refused on 16 and accepted on 18. The PostgreSQL emitter never writes
  `NOT VALID`, so the issue's refusal on 16 has nothing to refuse.
- **A partition's own key.** A parent key adopts a partition's own key, and
  a parent's unique index adopts the index behind one. Neither case is
  reachable: a partition entry declares no key of its own (the loader
  rejects one), and the reader refuses a tree whose partition holds one
  (#1170). So DEC-1688.1's guard needs nothing more.

**What is planned.** On a parent standing before and after the plan:
`SetPrimaryKey`, `AddUnique`, `DropUnique`, `AddCheck`, `DropCheck`,
`AddForeignKey` and `DropForeignKey`, with no new kind of change. A foreign
key from another table referencing the parent was never refused, since its
change is the other table's. The pre-flight probes a new key or check over
the parent, which reads every partition's rows. `strategy: online` asks
nothing of these, as on any table: only an index honours it (`emit.rs`).

**Refused by name, before any DDL:**
- **a primary key or unique constraint without every partition-key
  column**, naming the missing column;
- **a new check under a name a declared partition holds as its own** (leon,
  2026-10-08, on #1546). The remedy is to drop or rename the partition's own
  check in an earlier plan. Only the name is asked, since the engine merges
  or refuses on the name alone;
- **any of these in a plan that attaches, detaches or drops a partition
  under the parent**, the two plans DEC-1687.1 and DEC-1688.1 already
  require.

**A clone is its parent's to a module rebuild.** When a function is rebuilt,
its dependents are read from `pg_depend`. A parent's check or index that
calls the function is found there on every partition too, as clones no
declaration names: a partition's inherited check, and the index attached to
the parent's. Each was refused as unmanaged. The parent's own index, of
relkind `I`, was refused as "a relation of a kind this reader does not
know". The dependents query now reports a partition's clone as the parent's
object: its table, its name and its description. So the parent's drop and
add around the rebuild, or its removal in the same plan, account for every
clone, in planning and in the saved-plan check alike, and the plan never
needs to name the clones (#1745 review). This was not new with this slice:
a parent created with a check or index calling a function met it on that
function's first rebuild.

Two consequences, both from the #1745 review:
- **A rebuild alongside a detach under the parent is refused by name.**
  The parent's drop, placed before the function's, takes every copy while
  the partitions are attached, and its add after the function's create puts
  them back. A detach runs between the two, finds no copy to give its
  declared name, and would leave the detached table without it. The remedy
  is the two plans DEC-1687.1 already asks for. An attach needs nothing: the
  table's check is its own until the attach and the parent's after
  (DEC-1545.1, #1642 review). A partition dropped goes with its copy.
- **A parent's new index goes ahead of the partition indexes it could
  take.** A partition's new own index that calls the rebuilt function moves
  after the rebuild, but ahead of the parent's restoration, which would then
  take it as its clone. The last reordering of `plan --db` moves the
  parent's index, not the partition's: what rests on a partition's index
  (a foreign key on a unique one, a sibling naming it in a literal) keeps
  its place after it. The parent's index takes with it what it rests on
  between them, closed over what those rest on: a relation a literal in its
  text may name, the key a foreign key references, a drop that may free its
  name. Read wide, a dependency imagined only moves a change that could
  have stayed. Moving the partition's index instead was tried first, and
  each fix of what rested on it found another dependent; the closure is the
  general form of both directions. Refused by name: a closure that holds a
  partition index the parent's could take (no order satisfies it), and a
  change between them that could create a table, a column or a module.

Pinned by `a_partitioned_parents_keys_checks_and_foreign_keys_change`, and by
the CLI's
`a_partitioned_parents_keys_checks_and_foreign_keys_change_through_the_cli`,
on 18 and on 16.

<a id="dec-1690-1"></a>

**DEC-1690.1. A standing range-partitioned parent is renamed as any table
is, and its partitions follow it without that being a change of their
partitioning (#1690).**

The last of #1546's four slices (DEC-1687.1). Measured on 16.15 and 18.6, on
a populated tree: `ALTER TABLE ... RENAME` of the parent is the parent's
alone. Its partitions stay attached and keep their rows, their clones of its
indexes and keys stay its clones, and a foreign key referencing it follows
it, as on any table. So the plan is the one `RenameTable`.

What the rename touches beyond the parent's own statement:
- **The partitions' declarations.** Each names its parent, so after the
  rename `partition_of.parent` differs from the base. The base's parent,
  brought forward through the plan's renames, is the same parent, and no
  "change its partitioning". Only the base's: the declared one is already
  under the names the plan leaves, and in a chain across revisions (`b` to
  `c`, then `a` to `b`) bringing it forward too moved it to `c` (#1751
  review).
- **The apply's read-back.** A partition has no change of its own, so the
  apply compares it with what the plan was approved over. Both reads are
  brought back before the plan's renames, its parent included
  (`Renames::apply`), as a foreign key's referenced table already was. The
  parent's own column changes name it as declared, so the field-wise check
  of a partition's own defaults and NOT NULLs takes the parent back to that
  name before matching them (#1751 review).
- **The pre-flight probes.** They read the stored relation and the plan's
  changes, which name the parent as declared, so the stored relation is
  brought under the plan's names first (`Partitions::renamed`). Otherwise a
  retype on the renamed parent did not reach its partitions, and a
  partition's new check was probed against unconverted values (#1751
  review). The apply's recheck of a dropped function's dependents reads
  the baseline's partitions the same way, or a renamed parent's dropped
  generated column left its partition's copy unaccounted for, and a plan
  `plan --db` had made was refused at apply (#1751 review).
- **The parent's own changes in the same plan.** They name it as declared,
  so the standing-parent branches of `refuse_partition_changes` look the
  parent up on the base side under its base name. A rename with a new
  index, a column rename or a check is one plan, each recursing under the
  new name.
- **The catalog reads that take a parent's name.** The DEC-1595.1 check for
  an unlogged partition under a permanent key reads the parent under the
  name the catalog has now, through the plan's renames, as it already read
  the referencing tables (#1613). Before #1690 no plan could hold both, so
  the declared name was always the catalog's.

Refused by name: a rename in a plan that attaches, detaches or drops a
partition under the parent. Each of those changes names the parent on one
side of the rename or the other, and two plans keep each simple, as for the
parent's other changes (DEC-1687.1). A partition's own rename stays refused:
no slice of #1546 asked for it.

Pinned by `a_partitioned_parent_is_renamed`, by
`an_unlogged_partition_under_a_permanent_key_is_refused_by_name` for #1613,
and by the CLI's `a_partitioned_parent_is_renamed_through_the_cli`, on 18 and
on 16.

<a id="dec-1767-1"></a>

**DEC-1767.1. A connected PostgreSQL plan hoists the one later table rename
that moves a carried name's holder away ahead of the cross-schema rename that
carries an object onto that name; nothing else moves, and a holder one hoist
does not clear is still refused (#1767).**

`ALTER TABLE ... SET SCHEMA` carries a table's indexes and owned sequences
under their catalog names, and PostgreSQL refuses one whose name the
destination holds (#1749, #1765). The declarations know neither an owned
sequence's name nor, after a rename, an unnamed key's index name, so
`rename_order` cannot order a move after the rename that frees such a name.
For example, `s2.b`, once `s2.a`, still owns `s2.a_id_seq`, and `s1.a -> s2.a`
carries `s1.a_id_seq` onto it. The differ ran that move first, and the plan
was refused, although running `s2.b -> s3.b` first frees the name.

The replay that refuses these clashes already holds the catalog facts. So at
the first move it refuses, each later table rename is tried just before the
move. The first one that leaves the whole plan with fewer clashes is kept,
and the replay runs again for the next clash.

The rename moves only across other table renames, so no name a rename waits
for is taken from it:

- none of them may free a name it takes on its way. That is its target and,
  when it changes schema and name together, its old name in the target
  schema, where `SET SCHEMA` puts it before `RENAME TO`;
- none of them may take its target on their own way.

A drop or any other change in between keeps the order. Two moves that each
wait for the other are left as they are. Every case that stays is refused
with the two-plan remedy, as before.

The replay that judges an order also checks what each rename takes as it
runs, both names, against the occupants and the tables and views still
there, all read from the catalog (#1785 review). Table names alone did not
show that a hoisted rename's target was an index which a table move it
crossed carries away. With the check, an order that runs a rename before
whatever frees its name has a clash, and the hoist does not keep it. The
same check refuses a rename into a name the differ's own order leaves
held, which used to fail at apply.

The hoist runs where the occupant check runs, before the module passes. It
runs again, over the same catalog reads, after the last pass that reorders
the plan: a view rebuilt beside a dependent view the declarations leave
alone makes `account_for_module_dependents` plan the revision again, in the
differ's order, which undid it (#1785 review).

The alternative was the search DEC-1366.1 gives SQL Server, which tries every
order of the renames among the drops. Sharing it would mean rebuilding a walk
written around `sys.objects` for PostgreSQL's relation namespace, for a case
that needs a table renamed in an earlier plan and a cross-schema shuffle in
this one. A holder that only a chain of moves clears stays refused until a
plan needs it.

Pinned by `a_rename_moving_a_carried_names_holder_away_is_hoisted_ahead_of_the_move`,
by `a_rename_that_moves_a_carried_names_holder_away_runs_first_on_both_servers`,
on 16 and on 18, and by
`a_hoisted_rename_stays_ahead_when_a_view_rebuild_plans_again`.

<a id="dec-1547-1"></a>

**DEC-1547.1. A range partition added beside a standing DEFAULT partition is
made as a plain table of its parent's shape, filled with the DEFAULT's rows
of its range, and attached, whether or not any row moves (#1547).**

`CREATE TABLE ... PARTITION OF` refuses over a DEFAULT partition holding rows
of the new range (DEC-1171.1). Three ways round it, each measured on 16.15
and 18.6 with the locks read from `pg_locks` (the issue has the tables):

- **Rows set aside in a temporary table** (B). The rows move twice, and the
  parent is held at ACCESS EXCLUSIVE throughout, reads included.
- **The DEFAULT detached and reattached** (A). It takes the strongest locks
  for longest, and the reattach rescans the whole DEFAULT.
- **A plain table, filled, then attached** (C). The parent is held at SHARE
  UPDATE EXCLUSIVE, so its other partitions stay readable and writable. The
  DEFAULT goes to ACCESS EXCLUSIVE only at the attach, which scans it.

leon chose C (2026-10-10). Two further choices were made on the issue:

- **Always, not only over rows.** The plan reads no rows (SPEC 7.2), so it
  does not depend on whether any are there. An offline plan and a connected
  one agree, and a row arriving after planning is moved rather than refused.
  The attach's lock is also the lighter one even with nothing to move. This
  amends the issue's line "with no such rows, the plan is #1171's plain
  create".
- **No index before the move.** Measured with 1,000,000 rows moved, the move
  and the attach took:
  - on 16, 1.6–2.2 s with no index on the plain table, against 2.6–3.9 s with
    the parent's indexes made first;
  - on 18, 3.4–4.6 s against 9.8–15 s.

  The attach builds the clones over the loaded rows, under the new table's
  own lock, which no other session can reach.

**The statements**, in one change, `CreateTable` with `beside_default`
naming the DEFAULT, and the first four in one `DO` block. Its declared name is the right one, because renames run
in class 1, before every create. Only a DEFAULT the base and the
declarations both hold under that parent counts. A DEFAULT the plan drops or
detaches is gone in class 6, and a new one starts empty.

1. `LOCK TABLE ONLY <default> IN SHARE MODE`, so no row of the range can
   arrive in it between the move and the attach.
2. `CREATE TABLE <new> (LIKE <parent> INCLUDING DEFAULTS INCLUDING GENERATED
   INCLUDING CONSTRAINTS INCLUDING STORAGE INCLUDING COMPRESSION) USING heap`,
   with the partition's own persistence and storage parameters.
   - The attach refuses a table that lacks one of its parent's checks.
   - Storage and compression are what `PARTITION OF` copies.
   - Read back after the attach, the table is what `PARTITION OF` makes,
     field for field: every check and NOT NULL is inherited (`conislocal`
     false, `coninhcount` 1), every column is inherited with its parent's
     default and generation, and the key and indexes are clones.
3. A `DO` block that reads the parent's stored columns and its key from the
   catalog when it runs, asks again what the delete would set off (below),
   then moves the rows with one `DELETE ... RETURNING` into an `INSERT`.
   - A column change earlier in the plan cannot leave the column list stale.
   - A generated column is the engine's to compute, so it is not copied.
     It is computed again in the new table, which can take another value:
     measured on 16 and 18, a column of `tableoid` took the new
     partition's. So, under a parent with a generated column, each moved
     row's values are kept and compared with the inserted row's, as text,
     and a changed one raises and undoes the move, which would otherwise
     rewrite stored values no change of the plan names (#1763 review). A
     DEFAULT attached with an expression of its own would compute another
     too, but it leaves the whole tree out of the pull, measured on 18.
   - The predicate is the one the #1171 probe counts with
     (`range_predicate`), so the rows counted and the rows moved are one
     set.
   - It runs on the empty path. If a comparison picks other rows than the
     range does (say, a key type whose operators live outside `pg_catalog`),
     the attach refuses: it checks the new table against its range and the
     DEFAULT against the rest. The result is the right rows or a rolled-back
     plan.
4. `ALTER TABLE <parent> ATTACH PARTITION <new> FOR VALUES ...`. Then, in
   statements of their own, the partition's own defaults, NOT NULLs, checks
   and indexes, as after #1171's create.

**One statement.** The lock, the create, the move and the attach are one
`DO` block. A `DO` block is one statement wherever it runs, and a failure
anywhere in it undoes all of it (DECISIONS 328). Measured on 16 and 18:
`LOCK` is accepted inside it outside any transaction, and a refused attach
takes the table and the move back with it. So no apply can stop with the
rows out of the DEFAULT and the table not yet attached. A staged apply is no
exception, and `a_range_beside_a_default_takes_its_rows_through_the_cli`
applies one staged.

Two weaker shapes failed:
- **Four statements.** Run one at a time outside a transaction, `LOCK`
  failed (`LOCK TABLE can only be used in transaction blocks`), and a staged
  run would have committed the moved rows outside the parent.
- **One batch of four commands.** A driver sending it as one query runs it as
  one implicit transaction. But a `plan --sql` script is read by `psql`
  command by command (SPEC 7.3), where it is four statements again (#1763
  review). The same test runs that script through psql.

**What the move sets off.** A `DELETE` from the DEFAULT is a delete. Measured
on 16 and 18:
- A foreign key referencing the parent has a clone on every partition, the
  DEFAULT among them. With `ON DELETE CASCADE` the move deleted the
  referencing rows; with `NO ACTION` the move refused.
- A key to a table above the parent reaches the DEFAULT the same way, down a
  chain of clones. The last references the DEFAULT itself and owns the
  delete trigger on it. With that trigger disabled, or `O` under
  `session_replication_role = replica`, the delete left the referencing rows
  alone.
- A row trigger cloned from the parent ran once per moved row, and the
  insert into the plain table fires nothing to answer it.
- A statement trigger or rule on the DEFAULT itself ran even when no row
  moved. The parent's own statement triggers did not run.
- Measured on 18 with a subscriber, under a publication of the parent with
  `publish_via_partition_root`: the delete reached the subscriber, and the
  insert did not, into a table no publication named. Nor did the attach.
  The subscriber lost the moved row while the publisher kept it (#1763
  review).
- A publication of every table, or of every table of the new table's
  schema, takes the plain table in as soon as it is created. Measured on 16
  and 18 with a subscriber holding the tree: under `FOR ALL TABLES` or
  `TABLES IN SCHEMA` publishing inserts, with or without
  `publish_via_partition_root`, the insert reached it under the new table's
  name. Its apply stopped on "logical replication target relation … does
  not exist", and the rows after it never arrived. `FOR TABLE` on the
  parent, or a publication of updates only, left it replicating (#1763
  review).

So the apply's pre-flight asks six counts, under the names the catalog
has before the plan runs:
- **The rows referencing a moved row.** These are rows referencing the
  DEFAULT's rows in the range, counted as #1171 counts the rows referencing
  a dropped partition. A key is asked down its clones for the DEFAULT's own
  delete trigger, firing in this session, rather than by the table it names.
  `confrelid IN (parent, default)` missed a key to a grandparent and
  counted one whose action is off (#1763 review). A key or a table the plan
  removes first is left out, and so are the rows of a referencing table's
  partitions the plan drops first, as for a detach. A key with nothing
  pointing at a moved row fires nothing, so it does not refuse the plan.
  Nor does a row of the tree that the same delete moves, through a key of
  the tree to itself. Measured on 16 and 18, with both sides moved, the move
  kept the reference under every action. With a referencing row outside the
  range, `NO ACTION` and `RESTRICT` refused the move, and `CASCADE` and
  `SET NULL` rewrote that row, so it is still counted (#1763 review).
  Each column of the key is compared as the engine's referential check
  compares it, under the referenced column's collation and through the
  constraint's operator (DECISIONS 352). A bare `=` between columns
  collated differently fails to compare, and inside the moving statement
  that failure aborted a move the engine takes (#1763 review). With a
  column retyped or a generated column recomputed in the same plan, the
  count is unchecked rather than taken over the old values, as a deleted
  row's is for a recomputation (DEC-1168.1). The new values may be written
  before the move, and the moving statement asks the values it meets.
- **The referencing tables the session cannot fully read.** These are
  tables with such a key on which row-level security is active, or that
  the session cannot read the key's columns of: `SELECT` on the table, or
  on each of the key's columns, is enough, as for a deleted row (#1763
  review). They are counted when there are rows to
  move. The count above reads zero through either, which would mean "cannot
  see" rather than "nothing there", and an unreadable table fails the count,
  which the runner reports as unchecked and does not stop on. It is the
  rule `hidden_children_probe` keeps for a deleted row (DECISIONS 333, 335),
  asked by table (#1763 review).
- **The rows moved under a delete row trigger.** These are the DEFAULT's
  rows in the range, when a row trigger on the DEFAULT fires on delete.
- **Statement triggers and rules.** These are the DEFAULT's statement
  triggers and rules that fire on delete.
- **Publications.** These are publications that publish deletes from the
  DEFAULT, through itself or any table above it, counted when there are rows
  to move. `pg_publication_tables` expands `FOR ALL TABLES`, a schema and a
  partitioned table into what each one sends. A row filter sends only the
  deletes of the rows it holds, so a publication whose filter holds none of
  the moved rows is not counted. An unlogged DEFAULT publishes nothing,
  through itself or a root above it, and is not asked about: measured on
  16 and 18, its delete under a publication of the parent via the root
  decoded to nothing, and was not held to a replica identity (#1763
  review). pbps does not manage publications (DEC-1444.1); it reads them
  so as not to break one silently.
- **Publications of the new table.** These are publications that publish
  inserts, of every table or of every table of the new table's schema,
  counted when there are rows to move. A publication naming its tables
  cannot name one the plan has not made yet. An unlogged new table is in no
  publication and is not asked about: measured on 16 and 18, its
  subscriber went on replicating.

"Fires" is asked as `data_triggers` asks it:
- `A` always fires; `O` fires outside, and `R` under,
  `session_replication_role = replica`; `D` never fires.
- A trigger the plan drops (class 0, before the move) is not asked about.
  That covers a trigger on the DEFAULT, and one on the parent, whose clone
  goes with it (#1763 review).

Any of them refuses by name, with the remedy #1171 gave: repoint or delete
the rows, or drop or disable the trigger, or move the rows, and plan again.

**Asked again inside the statement** (#1763 review). A probe that cannot run
is reported as unchecked and the apply goes on (SPEC 7.5): the engine
enforces, inside the transaction, what the probe asked. Here the engine enforces nothing: a cascade
is the engine doing what it was told. So the `DO` block asks the same six
questions before its delete, from the catalog as the plan leaves it at that
point, and raises over any of them. An answer it cannot get, such as a
referencing table it has no `SELECT` on, is an error too. Either way the
statement aborts, and the plan with it, before a row moves. The pre-flight
stays: it refuses before any statement runs, and names the rows.

The block counts the rows to move `FOR UPDATE` before it asks about their
references, as the delete guard locks its row (DECISIONS 129, 326). A row
referencing one of them, inserted by a session that has not committed,
holds `FOR KEY SHARE` on it. The lock waits for that session, and the next
statement of the block, under the apply's READ COMMITTED, sees what it
committed. Unlocked, the question was asked before the insert was visible,
and the delete then waited for the same session and cascaded into its row
(#1763 review).

The names matter. A parent renamed in the same plan (DEC-1690.1 refuses only
attaches, detaches and drops beside a rename) is found under its old name.
Under the new one the key is not found, the count reads zero, and a cascade
deleted the referencing row. #1171's own count for a plain create had the
same gap; the engine's refusal was its backstop, and it now reads the old
name too.

**The rest of the plan.**
- **The DEFAULT's own tightenings follow the move.** A NOT NULL of the
  DEFAULT's own that the plan tightens comes at (9, 6), after every create
  that moves rows out of it. The create is at (7, 2), or at (9, 5) under a
  parent whose columns change, where a tightening at (9, 1) or (9, 4)
  counted, and the engine refused, the NULL the move takes away. Its own
  checks, uniques and unique indexes are of class 13, after every create
  already (#1763 review, leon's choice of one ordering rule).
- **The create that moves is never held back.** A new partition's own
  default calling a function the plan creates later holds its create
  behind that function (#1578). Held so, a create that moves rows let
  past it what must follow the move, and review found them one at a time:
  the DEFAULT's tightenings, a foreign key into the tree, a trigger on the
  DEFAULT, a row write before the move. So a create beside a DEFAULT keeps
  its place, and its own default is split off into a `SetPartitionDefault`
  right after the last function its text may call (`split_moving_defaults`
  in `dependents.rs`; leon's choice, #1763 review). The move inserts every
  column of the rows it takes, so it never evaluates the default. Nor is it
  held with a column its parent adds behind a function the column's default
  or expression calls: its own default and NOT NULL on that column are split
  off too, into a `SetPartitionDefault` and a `SetPartitionNotNull` that the
  reorder holds behind the column instead, the NOT NULL's risk with them. An
  own index or check naming such a column cannot be split off, and that plan
  is refused by name, with the remedy of adding the column first (#1763
  review). The apply guard holds the created partition's own defaults and
  NOT NULLs to the `CREATE` plus what the plan sets after it, as it holds a
  created table's columns (DEC-942.1).
- **Probes of the DEFAULT after the move.** A change the plan makes to the
  DEFAULT after the create, such as a check of its own, would be counted
  over rows the move has taken away by then. A check that only a moved row
  breaks refused a plan the engine takes. Which rows stay is the catalog's
  to say when the move runs, so such a change is reported unchecked
  (SPEC 7.5), and the engine enforces its constraint inside the apply's
  transaction. A change before the create is counted as before (#1763
  review).
- **Risk.** The partition's own checks and uniqueness are a `constraint`
  risk, and its own NOT NULLs a `not_null` risk. An unlogged partition is a
  `destructive` risk: it takes rows that were durable, as a switch to
  unlogged does (DEC-1443.1). The change does not carry whether the DEFAULT
  is unlogged too, so the gate asks even then (#1763 review). An empty partition faced
  neither, and the moved rows face both. The parent's hold already, since
  the rows come from a partition of the same parent.
- **Estimate.** Made on the DEFAULT: ACCESS EXCLUSIVE, every row read.
- **Plan version 34.** It carries the field.

**What the move does not need to ask.** These were checked before review
found them:
- **A partition key with a collation or opclass of its own.** The range
  predicate compares through the column's collation and default operators.
  A held tree's key carries neither: the tree is held only while
  `pg_get_partkeydef` reads `RANGE (` and the bare column names. Measured on
  18, a key with `COLLATE` or an opclass of its own reads back with it. So
  does a key whose collation differs from its column's. A key whose
  collation matches its column's reads bare, and there the predicate's
  collation is the key's.
- **A DEFAULT that is partitioned, or a foreign table.** Every child of a
  held tree is a plain table (`relkind = 'r'`), so such a tree is not held,
  and no move is planned for it.
- **A temporal foreign key.** The model leaves it out, so only the catalog
  holds it, and it is counted with its own operators, `&&` for its `PERIOD`
  part. Measured on 18, a key over a period accepts no `ON DELETE` action
  but `NO ACTION`. Every referenced row of one `(key, partition key)` lies
  in one partition, so a referencing row that overlaps a moved row has lost
  all it was covered by. The count and the engine's check then refuse
  together, and a referencing row with another key is counted by neither.
- **A publication created during the apply.** `CREATE PUBLICATION` locks no
  table, so one created by another session after the moving statement asked
  could take its insert. pbps does not manage publications (DEC-1444.1).
  This is a second writer, which SPEC 7.6 assumes away.

What the catalog cannot answer is left to a human by #1788's move intent
(DEC-1788.1):
- a logical slot that decodes without a publication;
- an application that reads a row's `xmin`;
- a table too large to move in one transaction.

Pinned by `a_range_added_beside_a_standing_default_names_it`,
`a_range_beside_a_default_is_filled_from_it_and_attached`,
`a_partition_beside_a_default_asks_what_its_move_would_fire`,
`a_partition_beside_a_default_risks_what_its_own_parts_ask_of_rows`,
`range_partitions_are_added_and_dropped_on_populated_trees`, which checks the
moved rows against the engine's routing for two-column bounds, and on 18 a
temporal key's count against the engine's refusal, and the CLI's
`a_range_beside_a_default_takes_its_rows_through_the_cli`, on 18 and on 16.

<a id="dec-1788-1"></a>

**DEC-1788.1. A DEFAULT partition's rows move into a new range partition only
as far as a human allowed: `pbps move-rows` records a bound and a reason in the
identity file, and the apply refuses any row of a move nobody allowed, and more
rows than the bound (#1788).**

**Why intent.** A move is a delete from the DEFAULT and an insert into the new
partition (DEC-1547.1). The catalog answers what that sets off inside the
database, and the pre-flight refuses those. It cannot answer what reads the
database's changes from outside: a logical slot decoding without a
publication, an application holding a row's `xmin`. Nor can it say how many
rows one transaction may move with the DEFAULT locked. Those are an
environment's facts, so they are recorded as intent, as a drop's reason is
(SPEC 6.5).

**Where it lives.** The identity file gains `moves`, by the new partition's
uid: `max_rows`, `allowed_at`, `reason`, `operator`. It is a compatible
evolution under version 1, as `roles` was: a file without the section allows
no move, and an empty one is not written. `validate` refuses a move whose uid
has no live table. A table's drop removes its move, and a state recorded for a
database without the table keeps none. A uid, not a name, so the move follows a
rename of the partition or of its parent.

**Why at apply, not at plan.** An offline plan cannot see the DEFAULT's rows,
and the plan is the same whether any row moves (DEC-1547.1). So the change
carries the bound, `CreateTable.moves_at_most`, and the apply checks it twice:
- **The pre-flight** counts the rows of the range and refuses more than the
  bound, `0` when no move was allowed. It counts once, and compares before
  clamping to the runner's `int4`, so a bound above it is compared with the
  true count.
- **The moving statement** compares again, on the rows it has just counted
  and locked `FOR UPDATE`, before any other question and before its delete. A
  count seen by the pre-flight does not bind the rows the statement meets,
  and the `plan --sql` script has no pre-flight at all.

Both refusals give the same text. With no move allowed, it gives the command
that allows one and the move written out to run by hand: lock, create, move,
attach, in one transaction. Past a bound, it gives the same move, a batch at a
time with the last batch and the attach together, or a larger bound. No row in
the range needs nothing allowed. Plan version 35 carries the field, since an
older build would read a bounded move as one without a bound.

**The command.** `pbps move-rows <partition> --max-rows <N> --reason <why>`,
with `N` at least 1. Identity resolution records it and refuses, by name, a
table that is not a range partition whose parent declares a DEFAULT partition.
It does not ask whether the partition is new: that is the database's to say,
and an entry for one that exists is never consulted, since no plan creates it
again. The same bound and reason allowed again keep the entry as it was, so
the command converges; another replaces it, with the new operator and date.
There is no annotation and no prompt: no offline plan knows there is a
question to ask.

**Publications and slots.**
- A publication that would send the move's delete or the new partition's
  insert is still refused, whatever was allowed: a subscriber is known to lose
  the rows (DEC-1547.1).
- A logical replication slot of this database is listed by `plan --db` as the
  connected check `logical_slots`, with its plugin, and never refused. Its
  consumer may take a delete and an insert in its stride; the operator
  allowing the move is the one who knows. Measured on 16 and 18 with
  `test_decoding`:
  - the move decodes as the DEFAULT's delete and the new partition's insert;
  - a physical slot, and a logical slot of another database, are not this
    database's;
  - a role without any privilege reads `pg_replication_slots`.

**Rejected.**
- **An apply flag such as `--allow-move`.** It would be decided at deploy
  time and recorded nowhere in git, and it carries no bound. The risk gate
  approves a kind of change, not a number of rows.
- **Refusing the plan outright whenever the DEFAULT might hold rows.** Every
  range beside a DEFAULT would then need intent, rows or not. DEC-1547.1 made
  the plan independent of the data so that an offline plan and a connected one
  agree. A refusal that only a connected plan could lift would break that.

Pinned by `moves_join_the_file_and_belong_to_a_live_table`,
`a_move_is_recorded_against_the_new_partition_and_converges`,
`a_move_for_a_table_no_rows_can_move_into_is_refused`,
`a_move_follows_its_partition_and_goes_with_its_drop`,
`the_move_a_human_allowed_reaches_the_create_beside_the_default`,
`a_move_is_bounded_by_the_rows_a_human_allowed`,
`a_partition_beside_a_default_asks_what_its_move_would_fire`,
`logical_slots_are_listed_not_refused`,
`range_partitions_are_added_and_dropped_on_populated_trees` on 18 and 16, and
the CLI's `a_range_beside_a_default_takes_its_rows_through_the_cli` on 18 and
16.

<a id="dec-1771-2"></a>

**DEC-1771.2. SQL Server CHECK probes do not read a name passed to another column.**
Measured on 17.0.4075.5: with `n = -1` and `m = 1`, dropping `n`, renaming
`m` to `n`, and adding `CHECK (n > 0)` succeeds. The old probe read the
outgoing `n` and counted one violation. Renaming `n` away and adding a new
`n` with default `1`, or a persisted computed `n AS m`, has the same shape.
The pure probe builder has no catalog collation: on a measured
`Latin1_General_100_CI_AI` database, dropping `n` and renaming `m` to `N`
or `ń` also passes its name to another column. Record the relinquishing
owners by table, including computed columns without a uid. An added column
or a rename by a different owner may take any relinquished name under that
collation. A CHECK on that table is unchecked, as in DEC-1699.1: arbitrary
SQL is not rewritten to guess which column its text will bind to. A lone
drop or rename leaves the ordinary CHECK count intact; the uid proves that
a case-only rename still reads the same column. Live tests compare each
case with applying the emitted plan and retain the failing CHECKs as negative
controls. Filtered
indexes already refuse a projection across added or renamed columns, so they
need no additional handoff rule.


<a id="dec-1402-1"></a>

**DEC-1402.1. A column has one value source, with unchanged persisted spelling.**
`Column.value_source` is a closed `ValueSource::{None, Default, Identity,
Generated}`. Separate options allowed impossible combinations and made a new
source invisible to consumers that asked only about identity or default
(#1402, #1286, #1287). Source-sensitive decisions match every named variant;
there is no wildcard or general source getter that silently chooses policy for
a future variant. Defaults may be added and removed, generated text may change
in place, and unsupported identity or generation-kind changes retain their
existing refusals. A generated source is still not a guarantee of a non-NULL
value for required-column preflight.

The internal enum does not change YAML or JSON. A private model wire adapter
serializes the historical `default`, `identity`, `generated` keys in their
original position and omits absent sources. It rejects conflicting JSON sources,
unknown fields and duplicate fields (including a duplicate after explicit NULL).
Valid artifacts keep their canonical bytes and approval checksums; full plan,
state, schema and declared-expression fixtures captured from the implementation
base pin that contract. A tagged wire enum would unnecessarily invalidate
already approved plans. Source payloads remain verbatim SQL or identity options,
with no parser or preapproval evaluation added.

Generated expressions retain `Surface::Default` as their physical `pg_attrdef`
identity, inline CREATE/ADD generation, and typed same-text
`AlterColumnExpression` reconstruction. Those resolver repairs already existed
on the implementation base (#1339); this migration preserves them. They do not
make a retained generated expression's function droppable: DEC-1168.1's
release and version restrictions still apply.

<a id="dec-1966-1"></a>

**DEC-1966.1. A table rename cycle is refused at diff time, by name, as a
column rename cycle is.** Skipped revisions that each run can net to one:
`a -> c`, then `b -> a`, then `c -> b` leaves `a -> b` beside `b -> a`, and no
order of the two is one an engine performs without a third name. So can one
revision that moves two tables across schemas, since each move passes through
its old name in the destination (`SET SCHEMA` and `TRANSFER` run before the
rename on both engines): `s1.a -> s2.b` beside `s2.a -> s1.c` shares no final
name, yet each holds the other's way through. DEC-536.1 left the cycle's
closing edge out and let "the engine refuse it as before", but nothing
refused it by design. An offline plan without `--json` failed on the address
tracker's collision, an invariant with no remedy. With `--json` it wrote
`--out` and `--sql` first, so a script no engine runs was left on disk. The
intermediate-name cycle passed offline altogether. A connected PostgreSQL plan
refused it only through the name-clash check, whose remedy (the rename in a
plan of its own) does not serve a swap.

`rename_order` now returns every cycle of renames that wait on one another
through exact names: a target, a cross-schema intermediate name, or a name the
move carries out of its source schema. The differ reports each as
`TableRenameCycle`, listing the renames, with DEC-541.1's remedy: separate
deployments, or a temporary name the deployer chooses. Being a diff error, it
stops every path at the same point, before any file is written. Only exact
waits count. A link through a name equal only after case folding, or through
an engine-generated name, may not be one name to the engine: a case-sensitive
database takes `a -> B` beside `b -> A` in either order. The connected plan
decides it there (DEC-981.3, DEC-1366.3). A chain is ordered as before.

The resolver never receives a swap now. DEC-1498.1's pairing through recorded
UIDs, which one spelling naming two tables in turn needs, is pinned on a chain
instead (`chained_table_names_pair_bindings_through_recorded_uids`).

<a id="dec-1961-1"></a>

**DEC-1961.1. A plan's steps are operations held beside it in memory, each
keyed by recorded identity and lowered by `emit`, and never serialized.** A
logical change is not always one step: the resolver splits a `CreateTable`
into the bare table and the defaults, checks and indexes set after it,
appends a teardown and a restoration for each surface its evidence rebinds,
and splits a rebuilt module into its drop and its create. What reads a plan's
effects (#1954) or who owns a name at each step (#1871) has to read it per
step, from that step's own payload; read from the desired model, the bare
table claims the indexes a later step adds. An `Operation`
(`pbps_model::operation`) is that step: its payload, the logical change or
rebinding it came from, and its role (whole, split part, teardown,
restoration). Its id is the source's number and its place among that
source's parts, so it is the same on every run and is not a position.
Three obvious alternatives are wrong. Adding the operation to the saved plan
changes every saved plan's bytes and checksum for a layer nothing on disk
reads, so no type in the module derives `Serialize`, and `plan` is
`plan_operations` with the operations dropped. Keying an object by its
spelled name gives one check two keys, because DEC-1498.1 spells a teardown
by its base name and its restoration by its final one, and gives a dropped
table's check and the check of the table renamed into its name one key
(DEC-1851.1); an `ObjectKey` therefore holds the uid its object or owning
table was recorded under, through a `Recorded` that has no public
constructor, so no caller makes one up for a check, index or row the model
gives no uid. And lowering by its own rules is a second copy of the
emitter's: whether an index is built concurrently depends on the strategy,
and the rule lives in `emit`. `lower` is `emit` on the operation's change
under a strategy, regrouped as one indivisible group, with whether each
statement runs inside the transaction and whether it needs its own batch kept
apart, because SQL Server's `CREATE VIEW` needs a batch of its own inside the
transaction. The one fact the emitter knew and did not say, which module a
`DROP` releases, is now on the statement (`Statement::releases`). The
connected PostgreSQL plan's weave of module teardowns and restorations is not
expressed as operations yet: the passes after it reorder and split by
position, so a provenance attached there would not survive them; it waits for
the expansion mechanism of #1958.

<a id="dec-1961-2"></a>

**DEC-1961.2. An incarnation is an instance of an object, base or final, and
an alteration in place is not one.** Within one plan an object is at most
two instances: the one the baseline holds and the one the plan leaves. A
drop or teardown ends the first; a create, re-add or restoration produces the
second, and a replay refuses a plan that needs a third, which is a plan
reading one instance as another. The obvious alternative numbers every
rewrite of an object as a new incarnation, so that two `ALTER`s of one column
are told apart. That conflates two problems: two writes of one attribute are
ordered by the rule for two writes, whatever their count, and a numbered
rewrite would make every ordinary alteration a lifetime event that a
dependent then has to name. A module edit is a new instance only where the
engine rebuilds it (`Dialect::rebuilds_modules`): PostgreSQL drops and
creates it, SQL Server's `CREATE OR ALTER` keeps it. What a step ends or
produces is read from its own payload alone; whether a dropped table's parts
went with it, or a partition held its parent's default, is the baseline's to
say (#1954).

<a id="dec-1773-1"></a>

**DEC-1773.1. Dependency consumers filter one exhaustive classification of
parts, while retaining their own removal and rebinding questions.** The
eight-consumer matrix on #1773 records every Change variant before this
refactor. `Change::part_effects` classifies dependency-bearing declarations
in the model and reuses `columns_redefined` for column-field facts. A new
Change kind must be classified there; there is no wildcard or defaulted
per-consumer boolean. This is not the operation-level ordering effects or
scheduler of #1954/#1968.

A default transition retains its own `from` and `to` and a partition's
`fallback`: no own default does not mean no inherited catalog expression.
Replacing an own default with an inherited one releases its old binding
while retaining an effective default. An unsplit normal default rewrite is
an in-place edit to weaving, but the resolver's release filter consumes
prepared changes whose rewrite was already split. Neither question changes
to match the other's answer (DECISIONS 170). An inline expression created
with a table or column is a provided surface, not a separate restoration
step that weaving can move.

Parent reach and standing-partition selection remain in weaving
(DEC-1699.1); catalog class selection, physical-source lookup and
absent-versus-unreadable handling remain in PostgreSQL. No effect facts
are serialized in a schema or plan, and the classifier does not choose
ordering edges. The old and new predicates are compared over every kind
and the matrix's field-dependent cases before the old predicates are
deleted.


<a id="dec-1981-1"></a>

**DEC-1981.1. Dependency-part facts are materialized once per change in each
immutable planning pass, not once per input comparison.** DEC-1773.1's
exhaustive classifier remains the source of facts. Resolver rebuild selection,
lightweight assessment and prepared-graph construction each borrow their own
change slice and reuse its facts. CLI dependent lookups reuse the facts beside
each physical-source view; splitting, inserting or moving a change ends that
view, and the next one derives its facts again. No cache crosses preparation
or survives a mutation, and no fact is serialized. A UID-keyed cache across
passes would be wrong: the same identity can have different effects after a
rewrite is split. PostgreSQL catalog removal already classifies once per
change and needs no cache.

The trade-off is retaining one vector per change and its part addresses until
the pass ends, instead of repeatedly allocating them in nested comparisons.
Consumer policies are unchanged; they filter borrowed facts. Tests count
actual classifier invocations through production planning, assessment and
saved-plan dependent checks, rather than imposing a host-dependent timing
threshold. The prepared-graph regression verifies that a split default's
removal and creation get their own facts and restoration edge. Runtime
reversions of each repeated-projection site make the count regressions fail.

<a id="dec-1955-1"></a>

**DEC-1955.1. A plan's order is finished in one place, `schedule`, from the
plan, what the declarations say and the facts a catalog supplied; a pass that
needs a fact the caller lacks is skipped and named, never run over an empty
read.** Each call site used to remember which reordering passes to run.
`plan --db` ran them all, bootstrap re-ran three, and the offline preview ran
none, so the preview of a new table whose default or generated column calls a
new function showed the table created first (#1598), a script no engine runs.
`dependents::schedule::schedule` (`crates/pbps-cli/src/dependents/schedule.rs`)
now holds the list: it takes the plan by value and returns it in the order
`plan --db` runs the passes, so a refusal leaves no half-ordered plan behind.
`plan --db`, bootstrap, the offline preview and the dev rehearsal's baseline
call it; the resolver's answer reaches it through `plan --db`, whose
`schedule` runs before the plan is sealed (#1516), so a step that moves the
order after sealing cannot arise from it.
This changes which call sites order a plan, not how a plan is ordered.

What a catalog said and what nobody asked are different values. `Facts` holds
each fact as an `Option`: `Some` once it was read, even when what was read is
empty, `None` when no one asked, and `Facts::default()` is the offline case.
A pass that needs a fact it does not hold is not run: `weave` (with the set of
columns it leaves released, read from what it found) needs the dependents of
every module the plan drops or rebuilds, and the member ordering of role drops
needs the roles' members. The result names each skipped pass, and the preview
prints what its output lacks, as it already did for a dropped role's members;
a JSON report carries the same as a note, `plan.module-dependents-unread` or
`plan.role-members-unread`, so the two reports hold the same evidence (SPEC
§9.8).
Running `weave` over an empty read would say a module has no dependents when
nobody looked; the three states (read and found, read and empty, not read) are
three outcomes. The passes that read nothing run in every case, so bootstrap
now also runs `split_moving_defaults` and `before_its_partitions_indexes`,
which `plan --db` always ran. Into an empty database neither has anything to
act on in the usual declarations; where one does, bootstrap now orders the
plan as `plan --db` would have, and the preview shows it. A refusal a pass
makes is the one `plan --db` gives, by name and with its two-plan remedy, so
the offline `plan` refuses a plan no order performs, as bootstrap does,
instead of previewing it in an order the engine would reject.
The facts are not the whole input: the declared schema, the baseline's and the
final identities and the `depends_on:` edges are known offline too, and travel
in `Declarations`.

Enforcement is two-fold, because visibility reaches only so far. The passes
that live in `crates/pbps-cli/src/dependents.rs` (`weave`, `split_new_tables`,
`split_moving_defaults`, `after_the_rebuilds`, `after_their_parents_defaults`,
`before_its_partitions_indexes`, the `PUBLIC` decisions' take and settle, and
`released`) are private to that module, and `schedule` is its child, so the
compiler refuses a call from any other module of the crate. A pass in another
crate has to be `pub` for `schedule` to reach it, so it is listed here, and
`no_pass_is_called_outside_the_schedule` scans the workspace and fails when a
listed pass is called outside `schedule` and its own crate's tests:

- `pbps_diff::order_role_drops` re-ranks the role drops by membership once
  the members `plan --db` read are written into them (DECISIONS 127, 139). It applies
  `member_depth`, the rank the differ's sort uses, so it stays beside it;
  moving it to the CLI would copy the rank or export it, and either leaves two
  answers to one question. It is `pub` because the CLI is another crate.

Two things are not on the list. The resolver's own `after_their_functions`
(`pbps-pg/src/resolver/reconstruct.rs`) orders the compile steps of the
scratch build, not a plan, and is private to its crate; it is named so that no
one takes it for the plan's pass. And the passes that read the catalog
themselves, over the planning transaction, stay `plan --db`'s own calls after
`schedule`: `release_generated_inputs`, `order_computed_by_edges`,
`order_created_object_names` and the carried-moves ordering. Each takes a
connection and reads inside the pass, so a `schedule` that reads nothing
cannot own them until their reads become facts supplied ahead.
Each exception has a slice that removes it. S3 (#1956) replaces
`order_after_releases` and `computed_order`'s release, which
`release_generated_inputs` and `order_computed_by_edges` run. S4 (#1957)
turns `object_order`, which `order_created_object_names` runs, and
`order_carried_moves` into proposed edges. S7 (#1959) converts
`order_role_drops` and makes "nothing outside `pbps-diff::order` moves
operations" the rule that closes the list.

<a id="dec-1632-1"></a>

**DEC-1632.1. A PostgreSQL table may be LIST- or HASH-partitioned, under the
same rules as a RANGE tree: declared in its parent's file, read whole or not
at all, its partitions holding only their bound and what #1577–#1580 allow
them (#1632).**

Measured on 16.15 and 18.6:

- `pg_get_partkeydef` prints `LIST (k)` and `HASH (a, b)`; `partstrat` is
  `l` and `h`.
- `pg_get_expr(relpartbound)` prints `FOR VALUES IN (…)` with the values in
  the order written and a repeated one dropped, `NULL` bare, a boolean bare (`true`) and every other
  value quoted, a number included (`'-5'`, `'1.5'`); and `FOR VALUES WITH
  (modulus 4, remainder 0)` in lower case.
- The engine refuses a LIST key of more than one column ("cannot use "list"
  partition strategy with more than one column"), a value two partitions
  take ("would overlap partition"), a DEFAULT under HASH ("a
  hash-partitioned table may not have a default partition"), and moduli of
  which one is not a factor of the next larger ("every hash partition
  modulus must be a factor of the next larger modulus").
- A NULL key goes to the LIST partition listing NULL, else to the DEFAULT. A
  HASH tree routes NULL like any value. `satisfies_hash_partition(parent,
  m, r, cols…)` is the engine's own routing.
- A LIST partition created beside a DEFAULT holding its values is refused
  ("updated partition constraint for default partition … would be violated
  by some row"), as a range is.

**The model.** `PartitionBy` gains a `strategy`, RANGE by default and not
written when RANGE, so every existing file, plan and state reads as before.
`PartitionBound` gains `List { values }`, a set of values, each the
engine's text or NULL, and `Hash { modulus, remainder }`. A set because
neither order nor a repeat changes which rows a partition takes: a list
written in another order is the same bound, and plans nothing, where a
sequence would compare unequal and refuse the plan as a changed
partitioning (#1632 review). The values are written and emitted in the
set's order. In YAML, `partition_by: [ts]` stays
RANGE, and `{list: [k]}` and `{hash: [a, b]}` name the others; a partition is
`{in: [...]}` or `{modulus: m, remainder: r}`. A whole number or a boolean
may be written bare, and YAML `null` is SQL NULL: `'NULL'` quoted is the
text. Nothing else changes shape: there is no new change kind, and
`CreateTable`, `AttachPartition` and `DetachPartition` carry the bound as
they carry a range (#1776).

**Validation** refuses what the engine refuses, above, and a bound of
another strategy than its parent's. LIST values are compared as declared
text: two spellings of one value are both accepted here, and the connected
spelling check names the one the engine spells otherwise, as for a range
(DEC-1170.1). Text equality is not the key type's, though: `1.0` and `1.00`
for a `numeric` are each the engine's own spelling and one value, as are two
spellings of one timestamp. So the connected spelling check also asks the
engine to group every LIST value of a parent by `CAST(... AS type)`, the
type's own equality, and refuses two partitions that take one value; one
partition listing two spellings of a value is taken (measured on 18). This
replaced a first fix that re-ran validation on the engine's spelling of
dates and times only: that caught the timestamp and not the numeric, the
same mechanism on another type. Hash overlap is decided exactly: two partitions overlap
when the remainder of the larger modulus, taken by the smaller, is the
smaller's remainder. A modulus is at most 2147483647: the grammar reads it as
a signed int, and a larger one is a syntax error (measured on 16 and 18).
A partition key of any strategy is at most 32 columns, the engine's
`PARTITION_MAX_KEYS`; a range key had the same limit unchecked since
DEC-1170.1, and one check now covers all three.

**A strategy change is refused**, as a changed key or bound is: "change its
partitioning". The engine has no statement for it.

**Pull** reads the three strategies and parses the two new bound shapes; an
unquoted word other than a number, a boolean or `NULL` leaves the tree out
named, never guessed at.

**The range-only paths.** Each either gains its LIST and HASH reading or
refuses by name:
- The rows a bound takes, which the pre-flight counts and the DEFAULT move
  moves, are one predicate (`bound_predicate`): a range's as before; a
  list's `k IS NOT NULL AND k IN (…)`, `OR k IS NULL` when it lists NULL —
  never NULL itself, since the attach probe counts the rows `NOT` inside it;
  a hash's through `satisfies_hash_partition`.
- A LIST partition added beside a standing DEFAULT takes the DEFAULT's rows
  of its values exactly as DEC-1547.1 moves a range's, under the same
  questions and the same allowed move (DEC-1788.1). A HASH parent has no
  DEFAULT, so the question of rows already in it is not asked of a HASH
  partition, created or attached.
- An attached table's rows outside a list or a hash bound are counted, a
  NULL key among them where the list does not take NULL.
- The engine's spelling of each LIST value, and whether a session reads it
  two ways, are asked as a range's are, on its one key column.
- `partitions extend`, the series reader and the runway check stay RANGE-only
  and say so by name; the runway check answers "not applicable" for a LIST
  or HASH parent, as it did.

Plan format 41, state 25 and schema set 47 carry the strategy and the new
bounds.

**Not here.** A partition's own foreign keys and triggers stay limitations;
#1632's second part proposes their design.

Pinned by `list_and_hash_partition_trees_round_trip_and_take_rows` (live, 16
and 18: read back, the misspelt and ambiguous value, rebuilt, routing, a LIST
partition beside a populated DEFAULT refused without and moved with an
allowed move, a HASH partition planned under a populated tree, list and hash
attach counts against the engine's refusal),
`range_partition_trees_round_trip_whole_or_not_at_all` (a LIST parent is no
longer left out), `list_and_hash_partitions_are_held_to_what_the_engine_takes`,
`list_and_hash_partitions_load_as_written_and_render_back`,
`list_and_hash_trees_are_created_with_their_strategy_and_bounds`,
`a_deparsed_bound_comes_apart_and_nothing_else_does`,
`the_engines_reading_replaces_only_the_texts_it_was_read_for`,
`a_parent_that_is_not_partitioned_or_is_external_or_is_a_partition_is_refused`
and `a_partition_tree_is_created_then_gains_and_loses_partitions_only`.

<a id="dec-1954-1"></a>

**DEC-1954.1. Every operation declares what it creates, removes, rewrites
and requires, in an exhaustive match over its own payload; the verifier and
the edges read those declarations and never decide an order.**
`pbps_model::operation::effects` is the requires table of
`docs/ORDERING.md` in code. A `Change` kind without effects does not compile,
and `ordering_audit` compares the last column of that table with what the
code reports, kind by kind. The baseline and the desired state are asked only
for the other end of a change: what a drop takes with it, what stands over a
column, what a created partition must rely on. The obvious alternative reads
the desired model for the step, which hands a bare table the indexes a later
step adds (DEC-1961.1). Requirements are `Exists`, `Is(key, Base|Final)`,
`Absent` and `Bound`, which only the resolver's evidence builds, plus
`Reads` (DEC-1954.2). `Owners` gained `role`, so a grant requires the role
the plan creates or renames: the role holder S1a left open is here, not in
#1871, because grants are the first step to need it. A requirement on a key
nothing creates and the baseline does not hold is reported as unmet, not
dropped; a key the baseline model cannot say anything about (rows,
permissions, a role the cluster owns) is unknown, and unknown is never read
as absent.
A step that only annotates an object (a column's deprecation) is not a
rewrite of it, and a replica identity moving to an index that already stands reads
its old index as it stands (`Is` of the base incarnation) instead of rewriting
it: a rewrite orders every
reader of the object after the step, which refused valid plans.
A revoke reads the module that stands (`Is` of the base incarnation), so it
may precede an in-place alteration of it. A replica identity reads its old
index only when the target is usable in the baseline as it is and the plan
leaves it as it is, which is the differ's own test for switching early. A row
waits only for a foreign key that stands throughout, since one the plan adds
is installed after the rows it checks, and names a parent row only through the
referenced primary key. A dropped column ends what it
owns, its default and its NOT NULL.

<a id="dec-1954-2"></a>

**DEC-1954.2. NOT NULL is a key of its own, and a step that reads the values
under a key says so with `Reads`, a fifth requirement.** A relaxation has to
precede what writes a NULL and a tightening has to follow it, so no single
"the column changed" resource orders both: a recomputed generated column must
come after the relaxation and before the tightening (DEC-1168.1), and a rewrite
of the column read by an expression would put the tightening first. The
obvious alternative gives the column one definition resource; it either invents
the cycle (DEC-1364.1) or leaves one of the two unordered. `ObjectKey::NotNull`
is produced by a tightening and ended by a relaxation, and what needs a NULL
or none requires `Absent` or `Is` of it. A check, a key, a foreign key and a
data-mode change validate or depend on the rows as the plan leaves them, which
`Exists` of the table cannot say (every step on a table requires it): they
`Reads` the table, and a step that writes a column's values or a row is what it
reads. Two writes of different columns of one table are not one write. A tightening reads no values: a non-NULL write is valid on either side of
it, and what may produce a NULL, a recomputed expression, is ordered before it
by `Absent` of the NOT NULL it produces.

<a id="dec-1954-3"></a>

**DEC-1954.3. What only the engine's lexer or catalog knows is
`Dialect::engine_effects`, pure, merged beside the portable effects.** A
check, a filtered index or a computed column that may name a column stands in
the way of dropping, renaming or retyping it; a function a computed column
may call cannot be altered or dropped while it stands (3729, measured on
17.0); on PostgreSQL `SET SCHEMA` rewrites the indexes and keys it carries.
They are `Absent` requirements and rewrites, found by the dialect's
over-approximating lexer (DEC-174, DEC-1174.1) and built through the owners
(`base_table`), so a dialect cannot make a key up. A dependency only a
connected plan's catalog reads is the `Catalog` edge source's (S6a), and a
body or an expression read by the lexer is `Lexical`: neither is produced
here. Owned sequences moved by `SET SCHEMA` have no key until name slots.

<a id="dec-1954-4"></a>

**DEC-1954.4. A step is ordered against the renames of what it reads by the
name it spells, never by position; two removers of one object are ordered by
the first.** A rename rewrites an address, and "rewrites before reads" would
put every reader after it, including the steps the differ places before it
and spells with the old name (a replica identity at (0, 1), a teardown spelled
by its base name). The direction is the reader's spelling (DEC-1961.1): a
base spelling reads before, a final one after, a name in force at a boundary
by the boundary. Several steps that remove one object (a foreign key dropped
explicitly and with its table) are one `Absent`: once the first has run the
object is gone, and the others follow it as a second write of the same
resource. `Exists` of an object the plan both ends and produces draws no edge
(a step that means one instance says `Is`) and is counted as ambiguous; the
base instance ends before the plan's produces under one address.

<a id="dec-1954-5"></a>

**DEC-1954.5. A parent's default or NOT NULL reaching a partition is an
ordering requirement of the partition's own entry, and attach and detach move
the entries.** The parent's `SET DEFAULT` recurses into every partition and
overwrites its own default (DEC-1687.1), so what sets the partition's default
follows whatever the plan does to the parent's. The first reading was a write
of the partition's key by the parent, ordered by the base order of the two;
that is wrong where the plan appended the parent's change after the
partition's, and the direction is a fact of the engine, not of position. The
partition's step therefore requires the parent's default as the plan leaves it
(`Is`) or gone (`Absent`), and likewise its NOT NULL. This is in the portable
effects because partitions are in the model, not an engine's. Attach ends the
table's own columns and produces the partition's entries; detach ends the
entries and produces the table's own columns, so what releases one runs before
the move and what restores one after. The partition's own alterations keep
their order after an attach as writes of the same entry (DEC-1545.1). The partition's default and its NOT NULL are separate attributes of
the entry: setting one does not order the other.

<a id="dec-1954-6"></a>

**DEC-1954.6. The effects and the verifier run beside every order in tests
and debug builds; a violation fails the test that made the order.**
`pbps_diff::order` replays the operations from the baseline and refuses a
requirement not satisfied at its step, an `Absent` dependency still present, a
broken `depends_on:` annotation, and an edge the effects imply that the order
runs the other way. A requirement nothing in the plan provides and the baseline lacks (an identity
file naming a column the base declarations lack), or a dependent that stands
throughout and that no operation removes (a check the lowering rebuilds around
a retype, a computed column the catalog judges by its own collation, #1460), is
recorded as `unprovided` and does not fail: no order could meet it, so it says
nothing about the order. A function a computed column calls that the differ's order alters or drops
ahead of the column's own removal is recorded as `connected`: the connected
pass moves it afterwards from the catalog's edges (DEC-1431.1), so the order
the differ made is not the one that runs. It is not failed at the differ's or
`schedule`'s output, where the connected pass has yet to run; it is failed
where the order that runs is complete (`deploy`, after the last pass that
orders the plan, `Stage::Final`). A column change in the same position fails
at every stage.
A foreign key the plan drops and adds again is read as absent by the rows
written in between; a report file that cannot be written fails the run that was
measuring, with the I/O error on stderr, rather than reading as an empty report. They run where an order is made: the differ's, the
resolver's, `schedule`'s (#1955) and a connected plan's final order. The resolver's intermediate ordinary plan is not observed, because
it is not an order anything runs. With `PBPS_ORDER_SHADOW` set to a file they
write their findings and never fail, which is how the go/no-go report is
measured. The edge check holds by construction once `settle` produces the
order and is then dropped; the replay stays independent of the scheduler.
Write-write pairs take the direction of the operations' ids, which a plan's
logical order assigned (DEC-1961.1): swapped from it they are refused. Three
guard flags turn the baseline, the incarnations or write-write off for the
tests that show each negative then passes wrongly.

*Amended by [DEC-1956.3](#dec-1956-3): the edge check is `settle`'s now.
The effect graph, settled over the order observed, must give it back; the
replay is unchanged.*

<a id="dec-1954-7"></a>

**DEC-1954.7. Every edge `graph::constraints` emits is classified against the
effects' edges, and none is required to be contained.** Some edges only keep
the original order, and reproducing them would carry the over-constraint
into the new graph. The classes are *covered* (implied by effects, directly or
through others), *binding* (evidence the resolver supplies, which stays in
`graph.rs` for S7a), *position only* (order kept between steps whose effects
do not interact), *slot* (an address released and claimed again: S1b-ii),
*execution* (the executing principal must hold a permission when the step
runs: an execution requirement, not an effect) and *missing* (a real
dependency effects do not imply: an `effects` correction made in this slice).
The classifier runs in tests and debug builds on every resolver plan; the go
criterion is no *missing*. Edges the effects add that the graph lacks are
listed with their reason.

<a id="dec-1954-8"></a>

**DEC-1954.8. A numbering change declares the nullability and default orders
DEC-1889.1 measured, and nothing about the column's values.**
`AlterColumnNumbering` requires the column and its table. An identity put on a
column a tightening makes `NOT NULL`, or taken off one a relaxation frees,
reads that nullability state; a plain default turned into a source requires the
default gone. The retype, the owned sequence's names and the rows the new
source numbers stay with the class ranks DEC-1889.1 gave them: reading the
column's values would order every row write before the numbering, which the
engine does not require.

A kept identity retuned (`Identity` to `Identity`) does not wait for its
column's rewrites in the portable effects: whether it follows a retype or goes
before it is the engine's to say. PostgreSQL's `engine_effects` makes it wait
unless the retype narrows, which DEC-1921.1 measured (the engine refuses a
narrowing while a bound for the wider type stands, and a bound for the wider
type on the narrower column). SQL Server has no such retune, so there the
retune is free of the retype, which is too narrow and refuses no valid plan.

<a id="dec-1954-9"></a>

**DEC-1954.9. The verifier on the order that runs refused six kinds of valid
order; each effect is narrowed to what the engine requires.** The first live
run of the final-order check (`Stage::Final`) failed nine tests that pass on
`master`, none a misorder:

- A computed column, check or filtered index the plan replaces under its own
  name with text that no longer reads what the step changes does not hold the
  step back: a requirement that its baseline incarnation be gone could not
  tell it from the new one. A replacement that still reads it keeps the
  requirement.
- A numbering source given up goes before the column's retype (DEC-1889.1,
  rank -3 before -1), so only one put on waits for the column's rewrites.
- `Replaces` orders an ending before a making only for a key the baseline
  holds. For any other key the ending ends what a plan step made, so an edge
  runs from each making that precedes the ending in the plan's own order to the
  ending (a detach makes a table's own default, which a later change ends); a
  making after it is a later incarnation, as a default dropped and set again
  around a module change.
- A `SetPartitionDefault` follows the parent's change only when it writes a
  default of its own. A step with no own default writes only its fallback, the
  parent's final text, which the parent's recursive `SET DEFAULT` writes again
  in either order. Measured as emitted: the parent's change is plain `ALTER
  TABLE`, not `ONLY`, so an own default is still overwritten by a later one.
- A partition's `CREATE` requires its parent table and nothing of its columns
  or defaults. Created before the parent's `ADD COLUMN` or `SET DEFAULT`, the
  partition is reached by the recursion; created after, it copies them. Both
  orders run on the engine (`partitions_are_added_and_dropped_through_the_cli`,
  `a_partitions_default_taken_back_resolves_under_its_parents_schema`).

What the narrowing gives up is recorded in #1998: a rewritten computed column
whose function is altered before its drop is not refused.

<a id="dec-1964-1"></a>

**DEC-1964.1. A step's names are the model's; their namespace and whether
two spellings are one name are the dialect's, and a missing fact is skipped,
never read as "different".** (#1964, S1b-ii of #1776)

`pbps_model::operation::names` lists, for every kind of change, the names a
step claims and releases, each with its kind, its schema, the table that
scopes it and the object that holds it. Like `effects`, it is an exhaustive
match with no wildcard arm. The model never says which namespace a name is
in. `pbps_dialect::slots::slot` maps an address to its slot from the
dialect's existing answers, so no namespace is written down twice:

- `indexes_share_namespace_with_tables`;
- `constraints_share_namespace_with_tables`;
- `shares_namespace_with_tables`;
- `overloads`.

A table's own names are four namespaces, not one: its columns, its indexes,
its constraints and its triggers (review of #2052). A named key is a
constraint backed by an index, so it holds its name in both namespaces. On
SQL Server those are the schema's objects and the table's indexes. On
PostgreSQL they are the schema's relations and the table's constraints.

Two spellings in one namespace are one name when the engine compares them
equal. `Dialect::compares_names_exactly` says whether that is the spelling
itself:
- PostgreSQL: yes. Identifiers are compared byte for byte once quoted, and
  pbps quotes every one.
- SQL Server: no. Names are compared under the database's collation. There the
  answer is a catalog fact (`object_names_alike`). Without it the comparison
  is recorded as skipped, with the engine and whether the plan was connected.

**Why not:**
- **Case folding:** a fold is a guess about a collation that a
  case-sensitive database contradicts (DEC-981.3).
- **Treating absence as distinct:** that would pass the misorder the check
  exists to find.

Only declared names are slots. A name the engine generates is one alternative
of several (review of #1346): an unnamed primary key's, or a SQL Server
default constraint's. A PostgreSQL array type is not a slot at all (#1503).
Such names reach the check only as catalog occupants.

<a id="dec-1964-2"></a>

**DEC-1964.2. Name slots run beside the order, as the effects do: evidence
edges for a name's first and last holders, a replay of the order given, and
a statement-level check of intermediate names.** (#1964)

`order::slots` reads the slots three ways and decides no order.

- **Edges.** A name's first holder only gives it up; every other claim follows
  that release. Its last holder only takes it; it follows every other
  holder's release. An object that takes the name and gives it up again in
  between has no place the evidence fixes, so it gets no edge. Ordering two
  such borrowers from their positions would invent an order. Proposing one is
  S4's search (#1957).
- **Replay.** The replay walks the order given and refuses a claim on a name
  another object still holds. The names held at the start are of three kinds
  (review of #2052):
  - those a step gives up before taking;
  - the catalog's occupants;
  - what the baseline holds, unchanged, at a name some step claims or passes
    through. The baseline names are selected by the engine's comparison, not
    by spelling, so a name it cannot tell apart is asked and recorded as
    skipped.

  A catalog row at a name a baseline object holds is that object, which its
  own claims and releases track: a table, a part, a view, a routine or a
  trigger.
  - If that object gives the name up later in the plan, the order is wrong.
  - If it never does, the declarations collide and no order fixes them. The
    claim is recorded as contested and fails nothing; the collision is the
    loader's to refuse (`check_constraint_names`).
  - A part the plan drops is not carried by its table's move, as
    `rename_order` reads it (review of #1346).
  - A catalog occupant goes with its table: it leaves when the table is
    dropped and claims its name again in the schema the table moves to.
  - An occupant that belongs to a column leaves at the first step that may
    drop or rename it: an owned sequence, or a SQL Server default constraint.
    Such a step drops, renames or retypes the column, gives it another
    default or numbering, or renames its table with that default. Whether the
    step really gives the name up is the engine's walk to say (`object_order`,
    `order_carried_moves`). Reading it as given up can let a misorder pass,
    and never refuses a valid plan.
- **Statement level.** A move to another schema passes through its old name in
  the new schema, between `SET SCHEMA` and `RENAME` on PostgreSQL and between
  `TRANSFER` and `sp_rename` on SQL Server. That name is in neither the
  baseline nor the plan, so only the operation's lowering (`Lowered::
  intermediate_tables`, #1961) shows it. The replay claims it at that
  statement.

The connected plan's catalog reads become the replay's facts:
- **PostgreSQL:** the occupants `relation_name_occupants` found.
- **SQL Server:** the occupants `object_name_occupants` found, every name
  `object_names_alike` compared, and the pairs it reported alike.

Column and role names are compared by reads these facts do not carry
(`column_names_alike`, `names_alike`), so a slot check on one is skipped on a
connected SQL Server plan too.

A claim on a held name and a broken handover fail the run as an effect
violation does (DEC-1954.6). Skipped comparisons, contested claims and steps
whose names or statements cannot be read are recorded in the
`PBPS_ORDER_SHADOW` file.

<a id="dec-1632-2"></a>

**DEC-1632.2. A partition declares its own foreign keys under its entry, as
its own checks; one equal to a parent's foreign key is refused by name (#1632
Part 2a).**

Leon chose the shape on #1632 (issuecomment-6202190069): `foreign_keys:`
under the partition's entry, an absorbed one refused by name, and the
partition's triggers left to a second PR.

Measured on 16 and 18, with the same results on each:

- An own foreign key added to a standing partition has `conparentid = 0`. The
  parent's clone beside it keeps the parent's name and has a `conparentid`.
- One **equal** to a parent's (same columns, referenced table and columns,
  and actions) stays apart when added to a standing partition. It is taken
  for the parent's clone, gaining a `conparentid` and keeping its own name,
  when the table is attached or when the parent's key is added after it. With
  another `ON DELETE` it is never taken.
- One named as the parent's foreign key is `constraint ... already exists`.
- A detach makes the parent's clone local and keeps the partition's own
  under its names.

**What is declared and validated.** `foreign_keys:` under the entry, written
as a table's. `Dialect::validate_partition` holds the foreign keys to the
parent's columns as a table's are held to its own. It refuses one named as a
parent's check or foreign key, as it refuses an own check so named. It also
refuses one equal to a parent's: whether that one survives would depend on
how the partition came to be, and once taken it reads back as nothing of the
partition's own. `validate`, `plan --db` and `bootstrap` refuse them; the
offline preview leaves validity to `validate`, as for every declaration.

**What is read.** The tree predicate admits a foreign key with no
`conparentid`; the constraint query already reads no clone. Each one is read
in the second pass, as a table's are, so a referenced uniqueness that pull
leaves out is reported as for any table.

**What is planned.** A created partition's own foreign keys are
`AddForeignKey` changes after the tree, as a table's are. On a standing
partition, adding and dropping one is the partition's own change (DEC-1581.1):
a clone is never in the model to be confused with it. A partition dropped
under its standing parent drops its own foreign keys first, as a table does. A detach matches them
by name before the parent's by definition, as an own check, so one declared
otherwise is refused by name. An attach takes the table's foreign keys that
match none of the parent's as the partition's own, which the plan then
compares with what the entry declares. One matching a parent's becomes the
clone, as the engine does, keeping its own name (measured on 16 and 18); one
whose name the entry declares again, for an own check or foreign key, is
dropped before the attach, so the engine clones the parent's under the
parent's name, and the own one is added after. So is each of two or more
equal to one parent's: the engine takes one of them by an order the model
does not hold (measured: the later-created `a_fk` over `z_fk`), and which one
stays local cannot be planned. Both compare the foreign keys
as this plan leaves them, so one whose referenced table is renamed in the same plan is declared
under the new name.

**Schema set 49; the plan and state versions stay.** The declaration schema
gains the entry's `foreign_keys:`, so the published schema set is 49. `Table`
always had `foreign_keys`, and a partition's reach a plan only as
`AddForeignKey` and `DropForeignKey` changes. An older
build emits those as it emits a table's, unlike DEC-1577.1's checks, which
`create_table` emitted and an older build dropped. An older build reading a
newer project or tree refuses it: the loader rejects the unknown key, and
validation or the reader refuses the foreign key.

Pinned on 16 and 18 by the CLI's live
`a_partitions_own_foreign_keys_change_through_the_cli`. It covers bootstrap,
pull, adding and dropping on a standing partition, both refusals, detach and
re-attach, and it fails with any one of the predicate, the read, the
validation, the detach match, the attach carry-over or the standing-change
rule reverted. Also pinned by the units
`a_partitions_own_foreign_keys_round_trip_under_its_entry`,
`a_partitions_own_checks_and_indexes_answer_to_its_parents_columns`,
`an_ordinary_table_declared_as_a_partition_is_attached`,
`a_partitions_own_foreign_key_follows_a_renamed_target_through_a_detach`,
`an_attached_tables_own_foreign_key_follows_a_renamed_target` and
`a_partition_with_its_own_foreign_key_is_dropped_under_its_parent`.

<a id="dec-1956-1"></a>

**DEC-1956.1. Each edge a schedule settles carries one sealed `OrderReason`,
chosen by the effect behind it; its source stays internal.** (#1956, S3 of
#1776)

`OrderingProof` version 1 seals six reasons, and they do not change. The
sources (`Effect`, `Declared`, `Lexical`, `Catalog`, `Binding`, `Search`) say
where an edge was found and are never sealed. `order::schedule::reason` maps
an effect edge with an exhaustive match, so an edge kind without a reason
does not compile:

- **What depends on an object** (`Creates`, `Removes`, `Frees`, `Precedes`):
  by the object's kind. A row is `Data`; a role or a grant is
  `Authorization`; a table, column, default, NOT NULL, part or module is
  `Structural`.
- **A rewrite** is `Identity` when either end is a rename, since the rename
  moves the address its reader spells (DEC-1954.4), and otherwise the
  object's kind.
- **Values written before they are read** (`Writes`) is `Data`.
- **Two writes of one resource** (DEC-1954.6) are `Identity` when the
  resource is an object, which decides which instance stands, and `Data`
  when it is values or rows.
- **An address passing from the baseline's instance to the plan's**
  (`Replaces`) is `Identity`.
- **An annotation** (`depends_on:`) is `Structural`.

The source decides only where it is the whole story: evidence is `Binding`,
and an edge a bounded search proposes (#1957) is `Identity`, the reason of the
handover it orders. The source is kept beside the reason, so a refusal and
`explain` can tell a proposed edge from a derived one.

The resolver keeps its own edges and their reasons until #1968 (S7a). Its
proof is unchanged: every resolver test that pins `OrderingProof` edges and
reasons passes as it did. An ordinary plan's proof is still not sealed.

*Amended by [DEC-1968.2](#dec-1968-2): the resolver is settled over the effects
now, and its proof holds their edges.*

Pinned by `each_edge_maps_to_one_sealed_reason_by_the_effect_behind_it`.

<a id="dec-1956-2"></a>

**DEC-1956.2. `settle` breaks ties by the lowest position first: a change an
edge holds back sinks to right after what it waits for, and nothing else
moves.** (#1956)

Kahn's algorithm leaves the choice among ready changes open. Lowest position
first sinks a successor. Run from the end, highest last, it hoists a
predecessor instead. Over A, B, C with an edge C → A, the first gives B, C, A
and the second C, A, B. Where A and B interact (A → B), both give C, A, B.

The choice is the first, for two reasons:

- It is the order every pass `settle` replaces already made. The resolver
  took the lowest position first. `order_after_releases` ran a change
  "right after the last change it waits for, so nothing moves earlier than
  the differ put it" (DEC-1391.1). `computed_order` moved a drop "to right
  after the last change it waits for". Hoisting would move the release, the
  function create or the resolver's appended steps ahead of changes the
  differ placed before them.
- Measured over the full local gate (unit, doc and live suites on both
  engines), `settle` produced 116 orders that moved something: 92 in the
  resolver, 16 in `order_after_releases` and 8 in `computed_order`. Lowest
  first kept every one of them as the pass it replaced had made it, except
  the two `computed_order` plans DEC-1956.3 lists. Hoisting would have
  changed 19 of them (12, 5 and 2).

Two writes of one resource keep their base order under either choice: their
edge runs by the operations' ids, so neither tie-break reverses it
(`two_writes_to_one_resource_settle_in_their_base_order_under_either_tie_break`).
This is a fixed choice, not a preference rule that can fail (#1776's planning
contract). Pinned by
`a_held_step_sinks_after_what_it_waits_for_and_nothing_else_moves`.

<a id="dec-1956-3"></a>

**DEC-1956.3. `settle` orders only where an order is moved today, keeps what
a moved change must not pass, refuses only the obligations its caller hands
it, and is the verifier's edge check everywhere else.** (#1956)

The conversions are behavior-preserving. Each old pass ran beside its
replacement over the full local gate, and their outputs were compared:

- `order_after_releases`: 776 calls, 16 of them moving changes and 11
  refused. Every order and every refusal text was identical.
- The resolver: 208 calls, 92 moving and 4 refused by both. Every order was
  identical.
- `computed_order`: 23 calls, 8 moving. 21 were identical, and 2 differ in
  one way. The fixpoint moved one drop at a time, so a drop it moved could
  land behind an unrelated drop it had already moved. `settle` keeps two
  drops that no edge relates in the order the differ gave them.
  - In `computed_function_drops_follow_the_catalogs_edges` (live), the
    fixpoint ran `x.f` before `g`. `settle` runs `dbo.g` before `x.f`, the
    module sort's order.
  - In `what_a_released_function_is_bound_to_follows_it`, the fixpoint ran
    `lookup` before `g`, and `settle` runs `g` before `lookup`.

  Neither pair has a catalog edge. Each drop still follows everything it
  waits for, and both orders apply. The rendered script, and so the saved
  plan's checksum, changes only for such a plan.

**Where it runs.** In every build, it runs where a pass moved changes by
edges:

- the resolver, over `graph::constraints`;
- `order_after_releases`, over DEC-1391.1's waits: the catalog's live
  readers are `Catalog` edges, a new text that may read the retyped column
  is `Lexical`, and the default written for the new type is `Effect`;
- `computed_order::release`, over `waits_for`, as `Catalog` edges.

Its hold-and-insert loop, `passes` and the n²+1 fixpoint are gone. The
catalog edges are read once over the plan as it stands. They do not depend on
the order, which is DEC-1391.1's own premise.

The effects are not computed in a release build. Whether the verifier
becomes a release-build gate, and with it whether `settle` orders every plan
over the effect graph, is #1776's to decide after #1965's benchmark.

*Amended for required inserts by [DEC-2174.1](#dec-2174-1): their declared row effects now carry their consumers through this settlement.*

**What a moved change must not pass is kept, not sunk.** `passes` refused a
held drop or retype that would move past a change that needs it first:

- an insert into its table, where the column is NOT NULL with no default;
- a change taking its name;
- after a retype, a row, key, module or grant that may need the new type.

Kahn's algorithm would instead sink that change after the held one. That is
safe only when every constraint on the sunk change is an edge, and two kinds
are not edges yet:

- name slots arrive with #1957 (S4): a view naming a column added under the
  dropped column's name would bind the old column;
- lexical edges arrive with #1967 (S6a): a function a release calls, sunk
  after the release, would not exist when it runs.

So each such fact is a `Keep`: an order `settle` must not reverse, refused by
name with the text `passes` gave. Sinking waits for S4 and S6a. The insert
case also lacks an effect (an `InsertRow` declares nothing about the NOT
NULL, no-default columns it leaves unwritten), deferred to #2086.

**Unmet obligations.** `settle` refuses the obligations its caller hands it,
by name and with the caller's remedy. The effect graph's own unmet
requirements are not handed to it. DEC-1954.6 records them as `unprovided`
and those plans stand: a SQL Server check the lowering rebuilds around a
retype, #1460's computed column, a grant on an unmanaged view. The refusals
the passes make today (`generation_support`, `computed_order`'s refused list,
the reader of a dropped input) stay where they are.

**The verifier.** Its replay stays independent of the scheduler: requirements
against the state, `Absent`, the baseline and a broken `depends_on:` edge.
"Every edge is respected" is no longer checked edge by edge. In tests and
debug builds the effect graph is settled over each observed order, which
must come back as given. Where it does not, each edge the order runs the
other way is named, with both operations, as the verifier named it before
(`Violation::Edge`). `verify_with` keeps its signature.

**A cycle of annotations alone.** A strongly connected component made only of
`depends_on:` edges is planned today, in the order the module sort gives it.
`settle` keeps that order and does not refuse it: it sets the annotations
aside and keeps the members in the order given. A step ordered against any
member is held outside their span: an edge into any member holds the first,
and an edge out of any member leaves from the last. A step unrelated to every
member keeps its place in the order given, which may fall between them, as it
does today. The replay still reports the broken annotation, and the policy
is #2083's. Any other cycle is refused by name, with its members and each
edge's reason and source.

Pinned by `a_kept_order_the_edges_would_reverse_is_refused_not_repaired`,
`a_cycle_of_annotations_alone_keeps_the_order_given_and_any_other_is_refused`,
`a_cycle_is_refused_by_name_not_ordered_arbitrarily`,
`an_unmet_obligation_is_refused_by_name_with_its_remedy`,
`settling_is_idempotent_and_deterministic`,
`every_settled_order_passes_the_replay_and_settles_to_itself` and
`a_released_input_is_retyped_or_dropped_after_its_release`.

<a id="dec-1632-3"></a>

**DEC-1632.3. A partition tree's triggers are modules on the parent and on
each partition; a clone of a parent's row trigger is never declared (#1632
Part 2b).**

Leon chose the shape on #1632 (issuecomment-6202190069): triggers as modules
on the parent and on partitions, the engine's clones never declared.

Measured on 16 and 18, with the same results on each:

- A parent's row trigger, a constraint trigger among them, is cloned onto
  every partition under its own name, with a `tgparentid`; a statement
  trigger is not cloned. A constraint trigger's clone also has a
  `pg_constraint` row under that name, with no `conparentid`.
- A clone cannot be dropped or renamed (`trigger ... on table p requires
  it`). Renaming or dropping the parent's renames or drops every clone, a
  partition created later gets one, and a detach takes it away.
- A clone's enabled mode is its own: `ALTER TABLE p1 DISABLE TRIGGER` changes
  it alone.
- A partition's own trigger, or a table being attached that holds one, named
  as a parent's row trigger fails as `already exists`, whatever it does; the
  table's trigger is never taken for the clone, unlike a foreign key
  (DEC-1632.2). One named as a statement trigger is free. A check or foreign
  key named as a parent's constraint trigger fails the same way.
- A clone has its own dependency edges to the routine it runs and to its
  partition's columns, beside its parent's edges to the parent's; a refusal
  names the parent.

**What is read.** The tree predicate admits a parent's triggers, a
partition's own, and a clone in its parent trigger's enabled mode; a clone in
another mode leaves the tree out, named, since no declaration holds it. It
admits a constraint trigger's `pg_constraint` row, which its trigger answers
for. A trigger on a table of a held tree is read as a module, as on any
table, and every trigger arm of the module readers leaves clones out.

**What is validated.** `check_partition_triggers` refuses a partition's own
trigger named as a row trigger on its parent, and an own check or foreign key
named as a parent's constraint trigger. `Dialect::clones_to_partitions` says
which triggers clone: on PostgreSQL a `FOR [EACH] ROW` at the top level of
the definition, read with strings and comments blanked.

**What is planned.** No new change kind. A trigger is created, rebuilt and
dropped by its module changes, and every name a clone takes or frees changes
hands by a drop before a create: `DropModule` is class 0, before a detach
(6), an attach (7) and `CreateModule` (14). A table's trigger the declaration
drops is gone before its attach, and one declared again under a parent's
trigger's name on a detached table is created after the detach. The name
slots of DEC-1964.2 do not see clones, so they neither refuse nor order by
them; validation keeps a declared state from holding a collision, and the
class order covers the hand-offs. A trigger on a table being attached no
longer refuses the attach in the differ, and the attach pre-flight counts
only the table's triggers named as one of the parent's row triggers that the
plan does not drop first, from the table or from the parent: until now both
refused any trigger, since the reader could not hold a partition with one.

**What runs beside the plan.** The dependents walk of a rebuilt routine
leaves a clone out: its parent is the dependent, and the parent's drop and
create take it. What a clone holds of its own, its enabled mode, a comment,
a security label or an extension tie, and for a constraint trigger what is
attached to its constraint, a rebuild of the parent would lose, so the
parent's check before a rebuild reads each clone's too and refuses it by
name. A clone on a partition the plan drops or detaches (class 6) is gone
before the rebuild (class 14), and is not asked. The reference-data trigger guard authenticates a clone a
write reaches as its parent's trigger, by the parent's table, name and
definition, and approves that parent trigger with it. Before each row
statement it then accepts a clone whose parent trigger it approved, with the
same routine, so a partition the plan adds or attaches before the write
brings clones it accepts. A parent trigger the plan drops removes its clones
from the guard's reach and from its widening scan alike.

**The schema set stays.** A trigger module's file is unchanged; only which
tables it may be on has widened.

Pinned on 16 and 18 by the CLI's live
`a_partition_trees_triggers_go_through_the_cli`. It covers the pull, the
disabled clone, the bootstrap, a routine rebuild, moving an own trigger, the
refusal, a detach and an attach with triggers on the table, and a
reference-data delete that cascades into the tree. It fails with any one of
the predicate, the clone mode, the clone filter, the held tree, the
validation, the constraint-trigger row, the dependents walk, the data guard,
the differ's attach rule or the attach pre-flight reverted. The live
`a_table_is_attached_as_a_partition_through_the_cli` pins the pre-flight's
count of a trigger under a parent's row trigger's name, and not of another,
and the live `a_dropped_parent_trigger_takes_its_clones_out_of_the_data_guards_widening`
the widening scan's.
Also pinned by the units
`a_trigger_is_row_level_only_by_its_own_for_each_row`,
`a_partitions_own_names_stay_clear_of_its_parents_cloned_triggers`,
`a_partition_change_under_a_standing_parent_is_probed` and
`an_ordinary_table_declared_as_a_partition_is_attached`.

<a id="dec-1965-1"></a>

**DEC-1965.1. The commutation suite holds a listed sample to the engine, and
lists the pairs it finds wrong rather than skipping them.** The verifier
checks an order against the declared effects, so it cannot see an effect
nobody declared. Each engine's live tests carry at most 30 scenarios. Each
names a pair of steps the effects call independent, and runs the plan three
times, each on its own database: in its own order, in the order
`order::commute::swapped` gives, and made with new uids. The three runs must
agree on the catalog as a pull reads it, the grants and owners, and the rows
the base seeded. Choices:

- **The swap moves only what it must.** Steps between the pair that lead to
  the later one go before it, in their own order; the rest stay after the
  earlier one. No step between them can both follow the earlier step and lead
  to the later one, or a path would join the pair, so every edge still holds.
- **One core, two engines.** The engine-independent half is
  `pbps-diff/tests/support/commutation.rs`, included by path from each engine
  crate's `live.rs`. The engines supply only how to run SQL and how to read
  grants and rows. `order::commute` is public because those tests are outside
  the crate; it plans nothing and changes no plan.
- **A gap stays in the sample.** A pair the engine shows the effects wrong
  about names the issue that tracks it. The suite requires it to keep showing
  `Differs`, so the day the effects order the pair, the list has to change.
  Dropping it would hide the gap the suite exists to show.
- **The equivalence negative runs on SQL Server only.** A dependent pair
  forced into both orders must fail the row check. PostgreSQL's `ADD COLUMN`
  with a default fills the rows already there, so a column added before and
  after an insert ends with the same value either way. SQL Server's does not
  fill them for a nullable column. A default the insert's postcondition does
  not pin, a non-constant one, leaves the row `NULL` in one order and filled
  in the other.
- **The PostgreSQL sample runs in `live-pg (capture)`.** `dialect` was
  already the longest live shard. `docs/CI-PERFORMANCE.md` records both
  samples' times.
- **The benchmark is an ordinary test, small by default.** Every `#[ignore]`
  test needs a CI job that runs it, and the full-size shapes take minutes.
  Small, the shapes must plan and the effects must find no violation in the
  pipeline's order; a negative runs the chain backwards. `PBPS_ORDER_BENCHMARK`
  selects the full size for a report.

<a id="dec-1998-1"></a>

**DEC-1998.1. Where an effect asks whether a dependent stands in a step's
way, it answers with the differ's own rule, so it requires gone exactly what
the plan drops.** (#1998, a deferral of #1954) Effects that are too narrow
let the verifier accept a bad order. Effects that are too wide refuse a plan
the differ made, because the replay reports a dependent that stands
throughout as `StillPresent`. Two of the narrow effects sit where a guess
would be wide:

- **A constraint replaced under its own name.** A row has to wait for the old
  check, unique constraint, foreign key or unique or filtered index to go,
  as it waits for a dropped one. "Replaced" is what `diff_constraints`
  compares: the baseline's table brought forward through the plan's renames
  (`Renames::apply`, read from the two identity files by uid), with storage
  parameters set aside, since they change in place (DEC-1442.1). A unique
  constraint over a renamed column, or one with a new `fillfactor` only, is
  kept and requires nothing.
- **What a retype, a collation change or a nullability change must have out
  of its way.** It is the dialect's answer that `recreate_retyped_dependents`
  rebuilds by. `RetypeDependents::of_retype` gives that one answer to both the
  differ and `engine_effects::retype_blockers`.
  - Keys and indexes are those over the column.
  - Checks and filtered or expression indexes are those whose text may name
    it, by the lexer.
  - Foreign keys are those on either side of it.
  - So `int` to `bigint` on SQL Server requires the index over the column
    gone. A `varchar` widening, which keeps checks, does not require a check
    gone. Before, the textual rule required it whatever the policy said.

Pinned by `a_row_update_waits_for_a_check_replaced_under_its_name_and_not_for_one_kept`,
`a_unique_constraint_kept_through_a_rename_or_a_parameter_change_is_not_replaced`,
`a_storage_type_change_waits_for_every_key_and_index_over_its_column` and
`a_varchar_widening_requires_no_check_gone_and_a_base_type_change_does`.

<a id="dec-1957-1"></a>

**DEC-1957.1. A name's handover is an `Identity` edge `settle` orders by:
from the plan's names, the names a move passes through, and a catalog
occupant the plan takes away at exactly one step.** (#1957, S4 of #1776)

`order::slots::edges` keeps DEC-1964.2's rule: a name's first holder only
gives it up and every other claim follows that release; its last holder only
takes it and follows every other release; a holder that takes the name and
gives it up again in between gets no edge from its position. S4 adds two
kinds of holder:

- **A catalog occupant** (`order::slots::carried`) is a first holder: it holds
  its name from the start, and the plan takes it away at the step that drops
  or moves its table, or drops, renames, retypes or re-defaults its column, as
  DEC-1964.2's replay reads it. Carried to another schema, it takes the name
  it lands on there. A step that moves or drops its table, or drops its
  column, takes it away on every engine. The other column changes only may:
  a column rename keeps a PostgreSQL sequence's name. A table has at most one
  move or drop, and a column one drop, so the step that frees the occupant's
  own name is decided by kind, not position (review of #2119):
  1. its table's move, which carries it out of the schema whatever its
     column does after;
  2. else its table's drop;
  3. else its column's drop;
  4. else the one step that may.

  A column dropped before the move frees the name earlier still, so the edge
  holds the claim longer than it must, never too short. With no certain step,
  an occupant that two steps may take away, a column given another default
  and then renamed, has no step the evidence fixes, and so no edge. Which one
  frees it is the engine's walk to say.
- **A move passing through a name** between its two statements (`SET SCHEMA`
  before `RENAME TO`, `TRANSFER` before `sp_rename`) holds it for that step
  alone: it waits for the name's first holder, and the last holder waits for
  it.

Two spellings are one name only by a catalog fact (`alike`). Without one,
nothing is ordered by a guess.

Each edge is `Identity` (DEC-1956.1). Its source is `Catalog` when an
occupant is one end, and `Effect` otherwise. `order::slots::handovers` builds
a plan's schedule from them, for a pass that orders by them.

The verifier's slot edge check leaves occupants and passed-through names to
the replay, which already refuses a claim on one still held. An edge would
name the same fault twice.

Pinned by `a_catalog_occupant_hands_its_name_to_what_its_owners_move_lands_there`,
`an_occupant_two_steps_may_free_is_ordered_by_neither`,
`a_certain_step_decides_beside_a_column_change_that_only_may`,
`a_tables_move_frees_its_occupant_before_a_later_drop_of_its_column` and
`a_move_waits_for_what_frees_the_name_it_passes_through`. The existing
`only_the_first_and_last_holders_of_a_name_are_ordered_by_evidence` pins that
two claims with no evidence between them are not ordered by position.

<a id="dec-1957-2"></a>

**DEC-1957.2. A connected PostgreSQL plan orders its carried moves by the name
handovers, keeping the result only where table renames alone pass one another
and the replay finds fewer clashes; this replaces DEC-1767.1's hoist.**
(#1957; amends DEC-1767.1)

`order_carried_moves` still runs only where the replay (`name_clashes`) finds
a move landing on a held name. It then settles the plan over
`order::slots::handovers`, with the occupants `relation_name_occupants` read.
The order settled is kept on two conditions:

- **Only table renames pass one another.** A release build computes no
  effects, so the schedule holds the names alone. Two table renames meet only
  through the names both see, which the edges and the replay hold. Any other
  change has an address or a value a rename can move, which only the effect
  graph orders. A move that would pass one keeps the order and the refusal,
  as the hoist did.
- **The replay finds fewer clashes in it.** This is the hoist's own
  acceptance rule, kept as the judge of every order. After the
  passed-through names became edges, no known input trips it: its revert
  fails no test. It stays as the backstop for a step whose names cannot be
  read.

Otherwise, and on a cycle, the plan keeps its order, and
`refuse_uninventoried_occupants` refuses it with today's text.

**What the hoist covered, and what covers it now.** The hoist is deleted,
behaviour by behaviour:

| The hoist | Now | Pinned by |
|---|---|---|
| A later rename moving the holder away runs before the move | the occupant's handover edge | `a_move_runs_after_the_rename_that_moves_its_carried_names_holder_away`; live `a_rename_that_moves_a_carried_names_holder_away_runs_first_on_both_servers` |
| Only across other table renames | the crossing rule above | the same unit test's `between` negative |
| None it passes may free a name it takes on its way | the plan's names and the passed-through names as edges | the same unit test's `through_a` case |
| Two moves that wait on each other keep their order | `settle` refuses the cycle | the same unit test's `cyclic` negative |
| A plan already clear is left as it is | the replay's gate before anything is settled | the same unit test |
| Ordered again after a module pass plans again | unchanged: the pass runs twice | live `a_hoisted_rename_stays_ahead_when_a_view_rebuild_plans_again` |

**Where the result differs.** `settle` sinks the move to right after the
rename it waits for (DEC-1956.2), where the hoist moved the rename up to the
move. Table renames between them now run before both. Both orders are
valid: only table renames pass one another, and the names each takes are
free when it runs, by the edges and the replay. A holder chain that needs more
than one move, which the hoist refused ("one hoist cannot clear this"), is now
ordered by the same evidence, as #1776's holder chains require. Pinned live
on 16 and 18 by `a_chain_of_carried_name_handovers_is_ordered_on_both_servers`.

**Side by side.** The hoist ran beside the new pass over the full local gate
(unit, doc and the live suites on both engines), on every plan the replay
found a clash in: 17 calls. 13 were identical: 7 moved the same way, and 6 were
refused by both with the same text. The other 4 were refused by the hoist and
are planned now, each a holder chain:
- the unit test's chain and its pass-through case;
- the live chain test on 16 and on 18.

No order differed by the tie-break: the gate has no plan with a table rename
between the move and the rename it waits for.

**The name `Keep` of DEC-1956.3 stays.** Sinking a claim past a held drop
would move it past changes whose other constraints are still not edges in a
release build.

<a id="dec-1957-3"></a>

**DEC-1957.3. On a connected SQL Server plan the rename search proposes its
order as `Search` edges and `settle` applies them; the search stays.**
(#1957)

`object_order`'s search is unchanged: it walks the region's orders (the table
renames, the drops of classes 2 and 6, and the module drops the computed
edges placed) over the catalog's `sys.objects` names, depth first, under
`TRIALS`. It no longer moves changes itself. The order it finds becomes
edges:

- each change of the region before the next one it ran;
- every change ahead of the region before the region's first;
- the region's last before every change after it.

They have the `Search` source and `Identity` reason. Beside them, the computed
edges' order of the drops is `Catalog` and `Structural`. These edges are the
order the walk cleared, so `settle` returns that order, and the walk runs
again over the result. A drop on a renamed table is addressed for where it
runs, as before.

**Why the search stays.** On SQL Server the name a generated default takes on
a rename depends on which names are free when it runs (DEC-981.1). So the
walk's state decides an order, and handover edges alone cannot. Each
behaviour it covers keeps its test, and nothing replaces it yet:

- the generated name a default holds: `the_generated_name_a_default_holds_decides_the_order`;
- a rename that would strand a later one: `a_rename_that_would_strand_a_later_one_waits`;
- catalog-only holders: `an_adopted_default_name_is_free_once_its_table_moves`;
- collation pairs: `the_databases_alike_pairs_order_a_case_chain`;
- module drops (#1461, #1680): the `a_module_drop_*`, `a_leading_module_drop_*`
  and `a_follower_module_drop_*` tests.

**Column renames.** `order_column_renames` orders each table's renames over
their handovers, through `settle`: `Effect` where the spellings are equal,
`Catalog` where the collation reads them alike. The renames keep the
positions they had and trade them, as before. A cycle, such as `a -> B`
beside `b -> A` on a case-insensitive database, is refused with DEC-1366.3's
text, naming every rename left unordered
(`column_renames_trading_names_under_the_collation_are_refused`).

**Side by side.** The old list mover and column loop ran beside their
replacements over the full local gate. All 21 search results were
identical. So were all 21 column-rename results, orders and refusal texts
alike; 2 of them moved renames or refused.

**#1558 assessed.** An engine-chosen clone name handed between two detaches
is a catalog occupant's handover under DEC-1957.1, once the connected plan
reads each detached partition's clone names. That read is #1558's, so the
issue stays open.

Pinned by `the_search_proposes_its_order_as_edges_and_settling_again_proposes_nothing`.
It checks:
- the proposal's source;
- that a change the search does not move stays after the region;
- that a settled plan clears the walk and is left as it is.

<a id="dec-1638-1"></a>

**DEC-1638.1. A staged attach validates a CHECK that implies its bound before
it attaches, so the attach skips its scan; a transactional plan keeps the
single statement (#1638).**

Leon chose the staged-only form on #1638 (2026-10-16). Measured on 16 and 18:

- **Only separate commits help.** `ADD CONSTRAINT … NOT VALID` takes ACCESS
  EXCLUSIVE on the table, held to the commit. In one transaction a concurrent
  `SELECT` waited from the `ADD` until the commit, and `VALIDATE` scanned
  under that lock. Committed one by one, `VALIDATE` scans under SHARE UPDATE
  EXCLUSIVE, and the attach logs `partition constraint … is implied by
  existing constraints` and leaves `seq_scan` where it was.
- **The CHECK spells the bound** as the engine's own partition constraint
  does: every key column `IS NOT NULL`, a range's ends compared column by
  column (`(a > 1 OR (a = 1 AND b >= 'x'))`), a list by `IN`, a list's NULL by
  `IS NULL`. Untyped literals take the columns' types, and a `MINVALUE` or
  `MAXVALUE` end leaves out the columns after it. Each form was implied:
  - LIST with and without NULL, and NULL alone;
  - single- and multi-column RANGE, with and without infinite ends;
  - integer and date keys;
  - a parent with a DEFAULT partition.
- **HASH keeps the single statement.** `satisfies_hash_partition` over a
  text key column is not proved by the same call in a CHECK, with or without
  `COLLATE`, though an integer key is. A CHECK not proved costs a second scan.

So the change carries its parent's key (`AttachPartition::key`, which moves
the plan format to 42), and
`Dialect::emit_staged` writes four statements where `emit` writes one:
1. add the CHECK `NOT VALID`;
2. validate it;
3. attach;
4. drop it.

Its name is `pbps_attach_<uid>`, the table's own identity. Nothing finds it by
prefix, and no declared constraint of any kind may start with
`pbps_attach_`: the name is pbps's, so a CHECK that stands under it is the
run's to remove, not a user's. This declaration check cannot see a live key
or foreign key that the attach adopts as its parent's clone. Connected staged
planning also reads the attaching table's constraint names and keeps the
single statement when the exact temporary name is held (DEC-2126.1).

**What runs beside the plan.**
- *No checkpoint after the `ADD`.* Measured, a `NOT VALID` check makes every
  read of its table refuse as a fact the model cannot hold, so the
  `VALIDATE`'s checkpoint covers both statements.
- *A failed `VALIDATE` takes the check out.* It removes only a `NOT VALID`
  CHECK of that name on that table, as the failed concurrent index build's
  recovery does (DECISIONS 463). The database is then as the last checkpoint
  recorded it, and the run starts again, or resumes from an earlier
  checkpoint.
- *The checkpoint comparison leaves the CHECK out of both reads.* The plan's
  changes do not hold it, and its statements name it. The checkpoint itself
  records it as the database holds it.
- *Later failures keep it.* A run stopped after the `VALIDATE` keeps the
  validated CHECK for `--resume`, whose last statement drops it.
- *Abandoning goes through `baseline`.* Leon chose this route. `baseline`
  first drops a CHECK named after a table's identity in the project's ids
  file, on that table, and its recorded reason says what it removed where
  the bounded `reason` column holds both; a reason that fits only on its own
  is kept whole, and the removal is printed once it has committed. The
  drop, the read and the ledger insert are one transaction on PostgreSQL:
  dropped on its own, a baseline that then refused left the database
  without the CHECK while the newest staged checkpoint still recorded it,
  and `--resume` refused that drift (#2127). A baseline with no such CHECK
  reads its snapshot as before. It asks
  the ledger nothing: a run that dies between the `ADD` and the `VALIDATE`'s
  checkpoint records neither a checkpoint nor a failure, and `baseline` is
  the remedy for an entry this build cannot read (DECISIONS 203).

Against #1776 it adds no change kind and no order. The attach stays one
operation, and the temporary name is claimed and released inside it.

Pinned by the live
`a_staged_attach_skips_its_scan_and_leaves_its_check_to_nobody` (on 16 and
18):
- a `VALIDATE` stopped by an event trigger leaves no CHECK and no checkpoint;
- an attach stopped after its checkpoint leaves the validated CHECK, which
  `baseline` removes by name, and which a refused `baseline` leaves in place
  with no entry recorded;
- a `NOT VALID` CHECK left with no checkpoint after it is removed by
  `baseline` too, also under a newest entry of an obsolete version;
- the same stop resumed drops it, and the next plan is empty;
- a staged attach scans its table as often as a transactional one, which a
  CHECK that does not imply the bound fails (3 against 2).

Each mechanism fails the test when reverted. Also pinned by the units
`a_staged_attach_validates_a_check_its_bound_implies_first` and
`a_declared_constraint_cannot_take_the_staged_attachs_name`, and by the staged
step of `a_table_is_attached_as_a_partition_through_the_cli`, which fails
without the comparison filter.

<a id="dec-1639-1"></a>

**DEC-1639.1. An ordinary table is attached as its parent's DEFAULT
partition, and the pre-flight names what the engine would refuse.** (#1639)

Declaring an ordinary table as `t: default` under a standing parent plans the
same `AttachPartition` as a range attach (DEC-1545.1), with the DEFAULT
bound. It used to be refused by name.

Measured on 16 and 18:
- the attach holds the table ACCESS EXCLUSIVE and the parent SHARE UPDATE
  EXCLUSIVE, and locks no other partition;
- it scans the table alone, for `NOT (key IS NOT NULL AND (each other
  bound))`, and reads no other partition;
- it refuses a row another partition takes with `partition constraint of
  relation … is violated by some row`, and a second DEFAULT with `conflicts
  with existing default partition`.

The pre-flight asks two questions before the first statement, beside the
trigger and column-grant counts every attach asks:
- *The table's rows another partition takes.* It reads each standing
  partition's own constraint with `pg_get_partition_constraintdef`, so the
  count is the engine's predicate rather than a copy of it. The parent's
  current DEFAULT and any partition the plan detaches or drops are left out,
  since those go in class 6, before it. A partition the plan creates or
  attaches beside it is counted by its bound, in either order, because the
  engine refuses whichever comes second. A NULL key counts only where a list
  takes NULL.
- *A DEFAULT the parent keeps.* A declared second DEFAULT is already refused
  before any plan (`check_partitions`), so this counts the one the
  declarations do not hold, and leaves out one the plan detaches or drops.

No CHECK can imply "outside every other bound" for the engine to skip its
scan, so a staged plan keeps the single statement (DEC-1638.1).

Against #1776 it adds no change kind, no order and no pass. "Detach or drop
the old DEFAULT first" is the existing class 6 before 7.

Pinned by the live `a_default_attach_counts_the_rows_another_partition_takes`
(on 16 and 18): range and list counts, a planned and a detached sibling, a
kept and a detached DEFAULT, and the engine refusing and then taking the
attach. Also by `a_table_is_attached_as_the_default_partition_through_the_cli`
(on 16 and 18), which fails with the engine's own error when the rows probe
is removed, and by the units `an_ordinary_table_declared_as_a_partition_is_attached`
and `a_partition_change_under_a_standing_parent_is_probed`.

<a id="dec-1967-1"></a>

**DEC-1967.1. An addition whose text may call a function the plan creates
waits for the last function create by a `Lexical` edge.** (#1967, S6a of
#1776)

`after_the_rebuilds` used to cut the additions it moves out of the plan and
put them back right after the last function create, in the order they had.
It now draws a `Lexical` edge from that create to each of them, and `settle`
places them: right after it, in their order, ahead of what followed it. The
set is unchanged: a check, a default, a partition's default, an index or a
generation expression whose text names a function the plan creates or
rebuilds (DEC-1364.1's `may_call`), and what validates a column such a
generation expression recomputes.

**Why the last create, not the functions each names.** An edge from each
named function would place an addition right after its own functions, and
that loses what the old order kept without saying so. Four rounds of review
on #2125 each found another such loss:
- a function calling another the plan creates after it, as a mutually
  recursive pair is, or through a function the plan leaves alone;
- a check or key, on the table or a partition inheriting the column, ahead
  of the recomputation it validates;
- a change resting on another moved addition: a check naming a delayed
  index, a new table whose default names one, with its rows after it;
- a default the rows take, which must stay ahead of them.

The barrier keeps them all, because the old pass's order is what kept them.
A narrower placement is a separate change, with these as its cases.

**Side by side.** Over the full local gate, every plan the pass saw was
ordered by the old move and by the edges and compared: 1983 plans, 122 of
them with an addition moved, all byte-identical.

Pinned by `an_addition_naming_a_created_function_follows_the_last_function_create`.

<a id="dec-1967-2"></a>

**DEC-1967.2. A partitioned parent's new index is ordered ahead of a
partition's index it could adopt by an edge to that index, not by moving the
parent's.** (#1967, S6a of #1776)

`before_its_partitions_indexes` used to hoist the parent's index, with what
it rests on, to the first adoptable partition index. It refused when a change
in between could not be crossed, or when the parent's rested on an adoptable
index. Now:

- an `Effect` edge goes from the parent's `AddIndex` to each partition index
  `pbps_diff::schema_diff::adopts` says it could take (DEC-1688.1), and to no
  other;
- across the stretch between them, an edge goes from each change to what
  rests on it (`rests_on`): a literal naming a relation it brings, a foreign
  key on a key or unique index of the table it references, a replica identity
  on the index, a change taking a name a drop may free;
- `settle` sinks the partition's index to right after the parent's, carrying
  what rests on it.

What the parent's needs already runs before it, so nothing it needs has to
cross. A change between the two is passed, since the partition's index needs
nothing it brings unless an edge says so. What the partition's index may
carry is narrower: a change that could create a table, a column or a module
(the old `crossable` test) keeps an edge to the parent's index, because
`rests_on` does not read what rests on such a change in turn, as a function
calling one carried. Carrying one is therefore a cycle, refused with the old
text, "it would pass a change to …" (round 5 of review). The other refusal is
the parent's index resting on an adoptable partition index, also with the
old text.

**Side by side**, over the full local gate:
- 3 calls ordered alike (2 moved, 1 unchanged);
- 3 calls ordered differently: the partition index sank instead of the
  parent's rising, which is the same pair order with the other changes in
  the differ's place;
- 1 call the old pass refused ("it would pass a change to
  app.f(integer)") is now planned: the function rebuild between them no
  longer blocks.

Pinned by `a_parents_new_index_goes_ahead_of_the_partition_indexes_it_could_take`,
which checks:
- the sink;
- the foreign key and replica identity carried with a unique index;
- the negative (a partition index on another column, not adoptable, keeps
  its place);
- idempotency;
- the passed function rebuild;
- a function resting on the partition's index, with a caller after it,
  refused;
- the cycle refusal.

#1998 item 11 (the verifier's effect for this pair) is in #1968's slice, S7a.

<a id="dec-1958-1"></a>

**DEC-1958.1. The rule driver allows two rewrites per operation the plan
asks for: its own changes, and one per obligation it states before any
rewrite. Exhausting that refuses the plan, naming the budget, the factor and
the size.** (#1958, S6b of #1776)

The budget is a backstop, not a measure of progress. Each rewrite must
already discharge the obligation it names, or the plan is refused. What the
budget catches is a rule whose rewrites keep stating new obligations.

The obligations are counted with the plan's changes because a rule's work
does not scale with the changes alone. A plan of one rebuilt function can
leave dozens of dependents to tear down and restore. A budget counted from
that one change would refuse a valid plan. The count is fixed before the
first rewrite. A budget recounted as steps are added grows with each rewrite
and would never run out.

`weave` meets each obligation in one rewrite and states no new ones, so it
spends at most one rewrite per obligation. The factor of two leaves room
without letting a rule that does not converge run long. Pinned by
`a_budget_below_what_the_plan_needs_refuses_it_naming_the_budget_and_the_size`.

<a id="dec-1958-2"></a>

**DEC-1958.2. `weave` is an expansion: it adds teardowns and restorations at
an anchor and states edges, and `settle` orders the plan after each rewrite.
A removal the plan already has is hoisted to the module's drop, not the drop
sunk to it. The `after_its_release` fixpoint is replaced by edges.**
(#1958, S6b of #1776)

Each dependent of a dropped module is up to three obligations, met in
`found`'s order (deepest first, a partitioned parent's index last):

| Obligation | When | What the rewrite does |
|---|---|---|
| Split | A view's `AlterModule`, or a default changed between two expressions | Splits the change in place into its removal and restoration, two split parts of the change |
| Removed | The dependent is not gone before the module's drop | See the removal cases below |
| Restored | The dependent is kept and not back after the module's create | See the restoration cases below |

A **Removed** obligation is met in one of two ways:
- the plan's own later removal is respelled with the names in force at the
  drop, and given an edge to every step from the drop to where it was;
- or a teardown is added before the drop, with an edge to it.

A **Restored** obligation is met in one of two ways:
- the plan's own earlier restoration is respelled for its new place, and
  given an edge from every step between it and the create;
- or a restoration is added after the create, with an edge from it.

The edges are `Catalog` edges.

The stretch edges keep weave's placement. With an edge from the removal to
the drop alone, the `Sink` tie-break (DEC-1956.2) would move the drop down to
the removal. Each step it then passed would run with the module gone, against
an order the differ chose. The removal comes up instead: a drop needs less in
place than what the differ ordered around it.

The `after_its_release` fixpoint moved the drop of a module after what
releases its generated columns, and after the drop of a module that depends
on it. It is now one `Catalog` edge from each release to the drop, re-derived
from the finished plan and settled once. Under `Sink` that is the old
placement. The edges are transitive, so no fixpoint is needed.

The same final schedule re-derives what the rewrites placed: an edge from
each removal to the drop and from the create to each restoration, wherever
the order already runs them forward. A function rebuilt in place that sinks
after a release then takes its restorations with it, rather than leaving a
restored check ahead of the rebuild (review of #2145). The differ's class
order puts an in-place rebuild (class 14) after the alterations that release
a generated column, so no plan measured here sinks one. The edges hold the
order for a release that comes later, and the driver checks the obligations
again after this schedule and refuses a plan it leaves unmet. Pinned by
`a_rebuild_sunk_after_a_release_keeps_its_restorations_after_it` and
`a_final_order_that_unmeets_an_obligation_is_refused`.

**Kept as it was:** the refusals that come before any rewrite: an unmanaged
or unrepresentable dependent, and a rebuild while a partition is detached.

**Side by side.** The old pass ran beside the new one in a throwaway build,
over the workspace tests and the live PostgreSQL suite. All 825 calls gave
the same plan, so the same SQL and checksum. 27 of those calls added steps.
None of the calls differed, so there is no difference to list.

<a id="dec-1958-3"></a>

**DEC-1958.3. A step a rule adds carries its origin on the `PlannedChange`
for the plan output, never sealed. The JSON plan output gains an optional
`origins` list, and the schema set advances to 50. The wire version stays
1.** (#1958, S6b of #1776)

An origin has four parts:
- the rule;
- the step's role (split part, teardown or restoration);
- the subject of the logical change it serves;
- the reason.

It lives in a `#[serde(skip)]` field of `PlannedChange`, so it travels
through every pass that moves the change after `weave`. A table keyed by
position would be lost to the first reorder.

`PlannedChange`'s equality leaves the origin out. A plan read back from its
file has none, and is still the plan that was written. The saved-plan format
and its checksum are unchanged.

The output:
- **Human:** each added step shows a line `added by <rule>: <role> of
  <source> — <reason>` under it.
- **JSON:** `PlanData.origins` lists each added step with its position. The
  field is optional and new, which SPEC §9.8 allows without a wire-version
  bump. It changes the published envelope schema, so the schema set
  advances.

#1945's UI types do not read `PlanData`, so the UI contract needs nothing.

`explain` renders a saved plan, so it shows no origin. Origins reach it after
#1945.

<a id="dec-1958-4"></a>

**DEC-1958.4. `drop_parameter_changes_of_rebuilt_indexes` stays after the
expansion, as a named subsumption outside its contract.** (#1958, S6b of
#1776)

An index rebuild that `weave` adds carries the index's declared parameters in
its `CREATE`, as the differ's own rebuilds do (#1483 review). So the separate
`SetIndexStorageParameters` change has nothing left to do, and is removed.

That removal deletes a logical change, which an expansion cannot do. So it
runs after the driver, as before. The parameter change is subsumed by the
rebuild, not lost: the rebuilt index has the declared parameters.

Stopping the differ from emitting the change would need the differ to know
which indexes the catalog will make `weave` rebuild. That knowledge exists
only after the catalog read.

<a id="dec-1553-1"></a>

**DEC-1553.1. A partition's drop or detach waits for the row updates and
deletes of a table with a foreign key to its parent, where it passes nothing
that may need it done.** (#1553, after S6a of #1776)

The engine refuses to detach a partition while a row references one of its
rows through a foreign key to the parent, and a partition's drop detaches it
first. The class order runs both in class 6, before the row updates and
deletes of classes 11 and 12. So a revision that deletes or repoints the
referencing rows and drops the partition was refused, by the pre-flight and,
in that order, by the engine. The remedy was two revisions.

`after_the_rows_that_leave`, in `schedule`, adds an edge from each update or
delete of a table with a declared foreign key to the parent to the drop or
detach, and `settle` sinks the drop to right after the last of them. Every
such row change is waited for, not only the ones that move a reference: which
rows reference the partition is their content. A row change that keeps its
reference is counted by the pre-flight wherever the drop runs.

The drop is held only where every change between it and that last row change
is one it may pass: a row deleted anywhere; a row written, or a column
changed, in a table other than the parent and the partition; another table's
drop. A partition created or attached over the range, a rename taking a name
the drop frees, a numbering source naming a sequence, a row written into the
parent, which may land in the range: any of them in the stretch keeps the
class order. That is the issue's condition, that no partition created over
the range has to follow the drop, read as a list of what may be passed rather
than as an overlap of bounds. A plan it does not reorder is refused by the
pre-flight as before, so the narrow list costs a second revision, never a
wrong apply.

The pre-flight counts the referencing rows as they will be when the detach
runs, as the delete probe does (`plan_moves`): a row the plan deletes or
updates away first is left out, one it puts onto the partition is added. The
count is the delete probe's (`counting_expression`), so a key is compared
through its own operator under the referenced column's collation. The probe's
bare `=` was refused between two column collations, measured on 16 and 18
(`could not determine which collation to use for string hashing`), and the
probe went unchecked (#1551).

<a id="dec-1968-1"></a>

**DEC-1968.1. The grants a resolver's binding steps need are evidence the
resolver states, as a source of their own, `Execution`; no effect derives
them.** (#1968, S7a of #1776)

A restored grant on a schema goes before the steps that make an observed
surface and before the rows. A grant on a routine, or `PUBLIC`'s execution of
it, goes before the rows and the expressions that call it. The principal
that runs a statement has to hold the privilege when it runs, and no effect
of any step says so: the grant creates nothing the step requires. So
`resolver::graph` keeps these edges, read from the observations, beside the
bindings. They are `Source::Execution`, sealed as `Authorization`
(DEC-1956.1).

Like a `Binding` edge, the verifier cannot re-derive them: its replay
reads effects. `settle` takes them as obligations of their own source, so a
cycle through one is refused by name, never dropped
(`a_cycle_through_an_execution_or_binding_edge_is_refused_by_name_not_dropped`).
A resolver for another engine must supply them with its bindings; S7's
(#1959) new-engine contract lists them.

<a id="dec-1968-2"></a>

**DEC-1968.2. The resolver orders its plan through `settle` over the effects
an ordinary plan is checked against, the name slots' handovers, the
`depends_on:` annotations and its evidence. The rules `resolver::graph`
derived by hand are gone.** (#1968)

`graph::constraints` states only the bindings and the executions of
DEC-1968.1. The effects are read in every build here, as DEC-1956.3 allows
where an order is made. Replacing the hand rules showed orders they kept
that the effects did not, each now an effect or an edge, and none refusing
a valid plan:

- **A reader of the base incarnation is ordered against the rename of what it
  reads by the name it spells**, as `Exists` is (DEC-1998.1 added the edge
  to `order::edges`). A retype is no such move, and the old default still goes
  first by `Absent` alone (DEC-1168.1). The release of a partition's own
  default is spelled by its parent's column, so it reads that column the
  same way (DEC-1699.1).
- **A partition's index follows the indexes its parent ends with**, because
  the parent's built after it would take it as its clone (DEC-1688.1). It
  over-approximates by shape, as the hand rule did.
- **A foreign key the plan drops, over a retyped column or into it, goes
  before the retype**, found through the column's uid, since the step spells
  the name the column ends with.
- **A row update names the columns its guards read**, the cells it leaves
  alone and its key, so a rename of one goes first. The update half of
  #2079 closes with it, so the commutation suites drop their
  `a_row_updated_beside_a_new_column` gap (DEC-1965.1); the insert half
  stays open.
- **Rows are ordered by the foreign keys between their tables, and no value
  is read.** An insert or update makes the written side of its table's rows
  (`ObjectKey::Rows`) and a delete ends the held side. A child's insert or
  update requires the parent's written side, and a child's delete or update
  requires the parent's held side, so a parent's rows come first and a
  child's rows leave first. A delete also waits for a foreign key into its
  table that the plan drops, a rebuild's too (the baseline `analyse` reads is
  no longer one without the keys the plan drops and adds again: the differ
  puts a parent's rows first around a rebuild, so rows need no exemption), and a row written waits for
  whatever the plan takes away from its table, a check, key or index, by the
  name and whatever its text: a check the resolver rebinds is torn down and
  put back around the rows (`RowSide::Released`, a key per part, so two drops
  are not ordered by it). A foreign key counts if it
  stands throughout, compared through the plan's renames as the differ
  compares. The first design named
  the row a reference needs by its key, unique-key or default value; each
  value the effects could not read (a literal default of some type, a
  payload's key column, a tuple, a renamed or retyped key) was an order the
  hand graph kept and the effects lost, and they were found one review
  round at a time (#2140). Two tables in one cycle of foreign keys, a table
  and itself included, draw no edge from the keys: the differ plans their
  rows in name order and does not refuse the cycle (`data::supply_order`), so
  the resolver must not either. Their rows keep the order given, as writes of
  one resource that all of them share, which the effect graph orders by the
  operations' ids. The two sides
  are two keys because a key both made and ended would put the first
  ending before every making.

**Differences from the hand graph**, measured side by side over the unit
suites and both engines' live suites, before the rows were ordered table
against table (no plan of either was unowned):

- **Order.** In 56 of the 118 plans the live suites made, one mechanism: a rebuild's
  `DropCheck` and `AddCheck` of one name, its `DropIndex` and its default
  pair each leave the same-table bracket (every removal first, every
  installation last). The check is added right after its drop, and a column
  added in the same plan keeps its place. These are different objects with no
  effect between them, so both orders apply. Their scripts and checksums
  change. `resolver_publishes_its_rechecked_plan_in_the_exact_order` pins the
  new order. A column's deprecation is no longer between the two halves of its
  default's change (#1954): it emits no SQL.
- **Proof.** The edges are the effects' direct ones, not the closure the hand
  rules drew. The edges that went either order a pair whose effects do not
  meet (two rows, two deprecations, objects that share a table) or are implied
  by those that remain. `Restoration` is no longer produced, as DEC-1956.1's
  mapping has no effect for it: a rebuilt object's drop and creation are
  `Identity`. The reasons the tests pin are unchanged.
- **An annotation-only cycle** plans in the order given, as DEC-1956.3
  decided (#2083); the resolver refused it before. A cycle through a binding
  or an execution is still refused by name.

A step whose names the models cannot own has no effects and keeps its place
among the others (`Shadowed::unowned`). None of the measured plans had one.
The hand graph ordered it by the names it shared.

Pinned by `a_binding_edge_is_respected_where_the_effects_allow_the_other_order`,
`a_resolver_plan_with_a_cycle_through_the_evidence_is_refused_by_name`,
`a_base_spelled_reader_precedes_the_rename_of_what_it_names_and_not_a_retype`,
`a_default_removal_in_a_column_rename_chain_reads_its_column_uid`,
`a_child_row_waits_for_the_parent_rows_whatever_its_reference_names`,
`the_rows_of_two_tables_referencing_each_other_keep_the_order_given`,
`two_reference_tables_referencing_each_other_plan_and_settle_in_the_differs_order`,
`a_parents_new_index_precedes_its_partitions_own_under_the_resolver`,
`a_delayed_child_rename_does_not_lose_its_foreign_key_drop_dependency` and
`an_appended_teardown_belongs_to_its_base_table_in_a_rename_chain`.

*Amends [DEC-1956.1](#dec-1956-1) and [DEC-1954.7](#dec-1954-7): the resolver
no longer keeps its own edges and reasons, and the comparison with the hand
graph is retired with it.*

<a id="dec-1489-1"></a>

**DEC-1489.1. A switch to unlogged is refused, naming the publication, when
a publication lists the table itself (#1489).** PostgreSQL refuses `ALTER
TABLE … SET UNLOGGED` on such a table with `cannot change table "t" to unlogged
because it is part of a publication`. Until now nothing asked about
publications before the apply, so a plan saved with that switch was refused
partway through. Publications are outside the declarations, so the remedy is
the operator's: drop the table from the publication, or keep it logged.

What the engine refuses was measured on 16 and 18, and it is narrower than the
issue assumed:
- refused: a table a `FOR TABLE` publication lists, which is a row of
  `pg_publication_rel`;
- taken: a table published only through `FOR TABLES IN SCHEMA` or `FOR ALL
  TABLES`, which then simply stops being replicated, and a partition of a
  listed parent, whether or not `publish_via_partition_root` is set.

So the read asks `pg_publication_rel` for the tables the plan makes unlogged,
under the names the catalog has them by when the plan starts, and nothing
else. Refusing for the schema-wide and all-tables publications would refuse
a switch the engine takes. A partitioned table cannot be declared `unlogged`
(DEC-1443.1), so its own listing never comes up.

The read runs in `plan --db`, beside DEC-1595.1's referencer read, and again
in the apply's preflight, because a publication can list the table between
the plan and the apply. A failed read is an error, never "unpublished".

Pinned by `a_table_a_publication_lists_is_refused_unlogged_by_name` in
`crates/pbps-cli/tests/flow_pg.rs`, which covers the listed, schema-wide,
all-tables, unpublished and listed-after-the-plan cases on 16 and 18, and by
`a_table_made_unlogged_is_refused_by_the_publication_that_lists_it` in
`crates/pbps-cli/src/deploy.rs`.

<a id="dec-2080-1"></a>

**DEC-2080.1. Columns added to one table go in their declared order, and the
effects keep that order as two writes of the table's column order.** (#2080,
a run deferral of #1776)

The engine appends each column it adds, so the order of a table's
`AddColumn`s is the table's column order: what a pull writes, what
`SELECT *` returns, and what a positional `INSERT` binds to. Nothing decided
it. The differ's sort key tied every `AddColumn` of one table on its subject,
the table, and the change's rendering broke the tie, which begins with the
column's random uid. So two plans of the same declarations could add the
columns in different orders, as #1965's commutation suite found on SQL
Server.

- **The differ** ranks a table's `AddColumn`s by the column's position in the
  declared table, after the subject and before the rendering. A generated
  column still goes later, at (9, 2), because the engine refuses its
  expression before its inputs exist (DEC-1168.1); among themselves the
  generated ones keep their declared order too. A computed column comes after
  every ordinary one (9, 3), in name order, which is the order of the
  `computed:` section's map.
- **The effects** give each table a key of its own, `ObjectKey::ColumnOrder`,
  which `AddColumn` and `AddComputedColumn` rewrite and nothing requires. Two
  writes of one resource are ordered by the plan's order (DEC-1954.1), so the
  verifier refuses a swap; since no step reads the key, it orders nothing
  else. A rewrite of the table itself would have ordered every step that
  requires the table.

The commutation suites drop their `two_columns_added_to_one_table` pair,
listed with this issue as a gap and as a uid-order difference: the effects
now order it, so it is no longer a pair they call independent.

<a id="dec-2158-1"></a>

**DEC-2158.1. The resolver uses `Keep` for every pair involving an unowned
step, refusing a reversal by name because unrecorded owners leave reordered
dependencies unverified.**

<a id="dec-2091-1"></a>

**DEC-2091.1. Each effect has a unit pin; the commutation audit swaps every
independent pair, on plans held outside the sample's cap.** The #1965
mutation audit deleted 20 effects one at a time and 15 left every test
green. Deleting an effect only makes the verifier more permissive: today's
passes still order the plan, so no output moves. The commutation sample
lists pairs that are already independent, so the pair a deletion frees is
not on it.

Two guards, at two costs. A unit pin in `order::tests` per effect: a
two-step plan that nothing else orders, refused when run backwards. It runs
in `quick`, and `scripts/effect-mutations.py` deletes each effect and checks
a test notices. And an audit mode of the commutation suite,
`PBPS_COMMUTE_ALL=1`, which swaps every pair the effects call independent in
each scenario's plan and runs it on the engine. It also runs a `HELD` list
per engine: plans that hold one effect's dependency. Those are audit-only,
so the sample's cap of 30 (DEC-1965.1) and the merge group's cost are
unchanged. `effect-mutations.py --audit` checks that the engine notices each
deletion.

Not every effect can be shown on an engine. An effect that makes a step wait
for rows it reads, such as a check or unique key after the rows, or a
retype's or new column's values, ends the same in either order on a valid
plan. A new table's foreign key is never inside its `CREATE`, because the
differ splits it out. A primary key's drop waits on foreign keys the differ
always drops first, with a step that needs the key itself. For these the
unit pin is the guard, and the script lists them as `UNSHOWABLE` so a change
there is noticed. A module edited in place is listed until #2192 gives a
caller's reference an effect. The audit found that gap on SQL Server.

Pinned by the 15 pins from
`a_new_table_s_foreign_key_waits_for_the_table_it_references` to
`a_computed_column_s_drop_follows_the_drop_of_an_index_over_it`
(`crates/pbps-diff/src/order/tests.rs`), and the `HELD` lists in
`crates/pbps-pg/tests/support/commutation.rs` and
`crates/pbps-mssql/tests/support/commutation.rs`.

<a id="dec-1172-1"></a>

**DEC-1172.1. Row-security flags and policies are table state, with PUBLIC a
dedicated target and predicate text kept as authored.** (#1172 PR A.)
`row_security: {enabled, forced}` holds the two flags independently;
`row_policies:` holds policies by table-local name, without uids (ADR-0002).
A policy holds its command, restrictive mode, target and optional USING and
WITH CHECK. Omitted WITH CHECK stays absent even when PostgreSQL would use
USING in its place. Expressions are authored strings, never parsed. The
model's target is `PolicyRoles::Public` or a set of role names: lowercase
`public` in a list is refused because PostgreSQL discards the other roles,
while uppercase `PUBLIC` remains a legal named role. Omitted `to` is Public,
as CREATE POLICY without TO is. Session-dependent targets are refused.
The separate role/grant format is unchanged.

The loader refuses WITH CHECK on SELECT or DELETE, USING on INSERT, an empty
role list, and `data:` beside either flag or any policy, including disabled
policies. PostgreSQL refuses RLS on a partition tree; SQL Server refuses
non-default flags and nonempty policy maps. Explicit no-op keys erase to the
default, as `unlogged: false` does.

PR A represents and formats this state but does not execute it. Until the
later PRs of #1172 supply planning, the common differ refuses either input
with flags or policies, and saved-plan validation refuses every operation
carrying such a table shape (create, attach or detach). Both refusals name
that delivery boundary. PR B reads the metadata while keeping adoption
excluded until PR C (DEC-1172.4). Declared expression tracking, create-only
change kinds, emission, dependent refusals and filtered-probe wrapping belong
to PR C.


PR C of #1172 implements DEC-1172.1's created-table planning boundary with
CreatePolicy and SetRowSecurity, checked against their table creation. Policies
follow modules and bootstrap inserts, then independent ENABLE/FORCE flags.
Standing-table differences name #1173; unchanged adopted policies do not block
unrelated migrations. Authored predicates overlay only matching presence;
untouched catalog predicates remain exact drift state. Predicate binding proof
is still #595's named limitation, not a reason to omit an otherwise supported
table. Resolver reconstruction explicitly leaves policy/flag setup to the
deployment plan: neither operation adds a nameable lookup candidate, policy
predicates are not captured surfaces, and scratch need not reproduce their
recipient roles. The connected role check reads every named recipient of each
policy creation, including recipients outside the managed role declarations,
and refuses a missing one by policy and role name before producing an artifact.
PUBLIC is its own target and needs no role lookup. Bootstrap and saved-plan
apply share that check. Exact declared policy catalog rows and their dependency rows
belong to the UID-proven table for closing ownership; this grants no predicate
binding proof or ownership of referenced objects. The created-only operations
have no intrinsic risk. A catalog-proven policy dependency is released by a
whole owner-table drop in the same plan, before the referenced column edit,
table drop or routine removal. Relation-only edges block table drops without
being mistaken for references to every column. The central schedule settles
these catalog edges with existing structural, name-slot and module-catalog
constraints, rather than inventing positional edges between table drops.
This preserves routine releases and name handovers, accepts dependency chains,
and refuses cycles that need individual policy removal. A retained owner still
refuses by policy name with #1173. Apply reads dependencies again and refuses
a saved plan whose owner removal follows the dependent change; it never
repairs the approved order.
Column renames with managed policy bindings join that named #1173 refusal: offering a
plan the closing guard must roll back is not useful. A table rename refuses
only the policies whose catalog deparse changes: relation references, explicit
row-type casts, and owner whole-row or correlated aliases. Ordinary local
scalar predicates remain valid, as does a schema-only move of a whole-row
predicate whose owner alias stays the same. This reads engine node trees with
the existing versioned decoder, without parsing authored SQL or certifying
policy bindings for #595. Renaming a routine's declaration is a drop/create,
and a retained policy caller already refuses it, just like a routine rebuild;
unbound column renames and unrelated routine changes remain applicable.
Policies on unmanaged owners also follow table and column renames cleanly:
those predicates are outside the typed closing comparison. Only rename facts
are scoped to the managed policy names; drops, retypes and routine rebuilds
still read every physical policy dependency. The table-rename reader skips
unmanaged policy trees before decoding, so unrelated expression coverage
cannot become a refusal.


<a id="dec-2104-1"></a>

**DEC-2104.1. The commutation suite lists no exception for a plan whose
result depends on its uids.** A scenario's plan made with new uids must end
as the plan does, and nothing excuses it. The `uid_order` field that once
did is removed. It listed the issue of a plan that ordered a pair otherwise
when its uids compared otherwise, as #2080's two added columns did. Nothing
told that a listed exception had gone stale: new uids are minted at random,
so the difference showed only about one run in two.

The alternative was a deterministic check: a second identity set whose uids
compare in reverse, required to differ while the exception is listed. It
costs a database per scenario for a field no scenario uses since #2080 was
fixed. A plan whose result depends on its random uids can deploy one
declaration differently in two projects. Such a bug is fixed when it is
found, or the scenario waits until it is, rather than being listed.

Pinned by `a_plan_that_ends_otherwise_with_new_uids_fails_whatever_is_listed`
(`crates/pbps-diff/tests/support/commutation.rs`, run by both engines' live
test binaries).

<a id="dec-2178-1"></a>

**DEC-2178.1. An input a trigger may fill counts as required where the plan
drops or rewrites a trigger on its table.** The release pass reads which
generated-column inputs a row cannot be inserted without from the catalog.
An enabled row-level `BEFORE INSERT` trigger made every input fillable
(#1397), but that reads the trigger as it stands before the plan. A plan
that drops the trigger, or rewrites it (on PostgreSQL a `DROP` and a
`CREATE`), may run the insert without it. The pass then let the input's drop
pass the row, and the engine refused the row mid-apply.

The catalog now also says which inputs only a trigger fills
(`Dependence::filled_by_trigger`). Those count as required for a row the
plan inserts after a change that drops or rewrites any trigger on the table,
and the plan is refused by name as for an input nothing fills. A trigger
rewritten after the row, where the differ puts a module change, still fills
it. Any trigger counts, not only the one that
would fill: which trigger fills which column is the trigger's code, which
the pass does not read. A plan that only creates a trigger changes nothing:
the input was already required without one.

Pinned by `a_released_input_is_retyped_or_dropped_after_its_release`
(`crates/pbps-cli/src/engine.rs`), the live
`a_released_input_a_trigger_fills_is_required_once_the_plan_drops_the_trigger`
(`crates/pbps-cli/tests/flow_pg.rs`) and
`a_generated_columns_inputs_leave_out_its_own_column`
(`crates/pbps-pg/tests/live.rs`).

<a id="dec-1986-1"></a>

**DEC-1986.1. A connected PostgreSQL plan settles the handover of an identity
sequence's catalog name with the effects, delaying the new holder and its
consumers while keeping other steps in their relative order.** (#1986.)
An identity's backing sequence goes with `DROP IDENTITY`, whether the column
then has no source or takes an owned sequence under another name. The differ
cannot order a creation taking that name: the engine named the sequence,
and may since have renamed it. Measured on PostgreSQL 16 and 18, dropping
the identity first lets a table take that name; creating the table first is
refused. The existing connected `order_carried_moves` only accepted table
renames passing one another, so it refused this valid plan.

The same pass reads the existing slots' `Catalog` handover edges. Only a
numbering change that actually gives up an identity and frees the catalog
occupant admits a creation to the additional route. A kept or retuned
identity frees nothing. The owners' table and column renames are replayed
before matching, as in `name_clashes`; no generated sequence name is guessed.
The portable and dialect effect edges join the handovers in `settle`, so a
creation delayed past its consumers carries them after it. Other operations
keep their relative order through `Keep`; unknown owners, a cycle or a
reversed kept order retain the original order and refusal. The existing
rename-only route is unchanged, and the final name replay must still find
fewer clashes. Both existing calls run it, before and after module passes.

A new rank would encode a catalog fact in the offline differ. Another hoist
or reorder pass would duplicate the handover mechanism and could undo the
existing order. Neither is needed. Pinned by
`an_identity_release_precedes_the_relation_claiming_its_catalog_name`,
`settling_an_identity_handover_preserves_the_claims_dependents`, and the CLI
live flows `an_identity_release_hands_its_catalog_name_to_a_new_table_on_both_servers`
and `an_identity_conversion_hands_its_catalog_name_to_a_new_table_on_both_servers`.
The live flows check the original and renamed backing names, kept and
retuned negatives, apply, row preservation, verify and an empty next plan.


<a id="dec-1986-2"></a>

**DEC-1986.2. A PostgreSQL identity release states its catalog-name
handover directly, including when the column is also retyped.** (#1986,
PR #2212 ready review.) The generic slot walk conservatively treats both
`AlterColumnType` and `AlterColumnNumbering` as possible releases of a
column's catalog occupant. With both in the plan it cannot select a
unique leaver and supplies no `Catalog` edge. Requiring that edge to seed
DEC-1986.1's additional settlement route refused a valid plan: widen the
identity column from integer to bigint, give up or convert its identity,
and create a table at the backing sequence's name.

`order_carried_moves` already knows which numbering change actually gives
up the identity and which catalog sequence belongs to its owner and
column. Its existing name replay now connects that exact release to each
creation claiming the released name before the first settlement, and
seeds the delayed creation from the same evidence. Table and column
renames are followed as before; no generated name is inferred. The
existing effects, dependent closure, `Keep` constraints and final clash
replay still decide whether the order is retained. The generic slots
remain conservative; a retype alone, a kept identity and a retune prove
no identity-name release.

Measured on PostgreSQL 16 and 18. Pinned by
`a_retyped_identity_releases_its_catalog_name_before_the_new_holder` and
the CLI live flows
`a_retyped_identity_release_hands_its_catalog_name_to_a_new_table_on_both_servers`
and
`a_retyped_identity_conversion_hands_its_catalog_name_to_a_new_table_on_both_servers`:
integer to bigint, the renamed catalog sequence, kept and retuned
negatives, release before creation, dependent index ordering, row
preservation, continued numbering after conversion, verify and empty
replanning. The unit pin also checks the generic edge is absent,
idempotency and the retype/numbering steps' relative order.

<a id="dec-1890-1"></a>

**DEC-1890.1. A connected PostgreSQL plan that adds an identity or `serial`
column to a table already there lists the publications over the table and
the database's logical slots, as the check `numbered_column_fills`, and
refuses nothing.** (#1890; beside DEC-1788.1's `logical_slots`)

The engine numbers every row already there in the table's rewrite, and that
rewrite reaches no stream. Measured on 18.6 with `wal_level = logical`:
- a `test_decoding` slot shows an empty transaction for each add;
- a `pgoutput` slot, the plugin built-in replication and Debezium read,
  shows no message;
- a subscriber, which adds the column itself since DDL is not replicated,
  keeps it empty for those rows while the publisher has 1, 2, 3;
- a row inserted afterwards arrives with its number.

So the check names the column, each publication that covers the table or
any of its partitions, and each logical slot. For a publication without a
column list or a slot, it says that a consumer keeps those numbers empty
until it takes a new snapshot of the table. With neither a publication nor
a slot it passes.

- **A table the plan creates is never named.** It is a `CreateTable`, empty
  when made, and its rows stream as they come. The table is found under the
  name the catalog has it by (`PlanNames::stored` before the add), so a
  table this plan renames first is asked by its old name. A table the plan
  creates has no stored name.
- **Listed, not refused, and no risk class.** Whether a consumer can
  re-snapshot is its operator's to answer, which `logical_slots` already
  leaves to the operator for a row move. A risk class would add an approval
  that pbps cannot judge.
- **No row count.** An empty table already there is named too. Counting its
  rows would read data at plan time, and a row inserted between the plan and
  the apply would still be missed.
- **Publications through `pg_publication_tables`,** which expands `FOR ALL
  TABLES` and `FOR TABLES IN SCHEMA`. Over the table itself and the rows of
  `pg_partition_tree`, which measured on 18 is empty for a plain table. A
  partition's publication and one under `publish_via_partition_root` are
  both found.
- **A publication with an explicit column list needs the new columns added
  to its list first.** A new snapshot alone cannot publish them. Measured on
  16 and 18, after `ALTER TABLE t ADD COLUMN n serial`,
  `pg_publication_tables.attnames` stays `{v,w}` for a publication listing
  `(v, w)` and becomes `{v,w,n}` for a whole-table publication;
  `pg_publication_rel.prattrs IS NOT NULL` is true exactly for the listed
  one. The check gives each listed publication its own clause, and promises
  no snapshot remedy when only listed publications exist.

Pinned by `a_numbered_column_fill_lists_the_streams_that_miss_it` (unit:
publications and slots listed, slots alone listed, neither passes) and, live
on 16 and 18, by
`a_numbered_column_added_to_rows_names_the_publications_that_miss_it`. That
test covers a publication named for an identity and a `serial` added
together, a table with none left unnamed, a created table not named, the plan
applying, and the pass once the publication is gone.

<a id="dec-2100-1"></a>

**DEC-2100.1. A constraint trigger's companion constraint names, its clones'
included, are slots held and released by its module.** Measured on PostgreSQL
16 and 18: a check or foreign key cannot take the companion's name until the
trigger is dropped or rebuilt as an ordinary trigger. `AlterModule` was in
class 14, after a check's class 13, so the valid handover failed at apply.

`pbps_dialect::slots::names` supplements the portable names through the existing
`declares_a_constraint` and `clones_to_partitions` answers; the model does not
parse a trigger definition. The companion and each standing partition clone
hold a `NameKind::Constraint`, scoped by the table's identity and held by the
parent trigger's `ObjectKey::Module`. The baseline seeds the same names.
The old kind comes from the baseline and the new kind from the operation's
payload, so a kept constraint gives up no slot, and an ordinary trigger claims
none. There is no new object kind or fabricated identity.

Only these module-to-constraint handover edges join `after_the_rebuilds`'
existing `Schedule::settle`. It keeps DEC-1956.2: the claimer sinks after the
release. A plan without such a handover keeps its bytes and its existing
function-ordering behavior. There is no new pass, rank or hoisting mode.
A cycle is refused through `Refusal::describe` with the steps named and the
plan unchanged. Before the shared schedule runs, the debug verifier records
these particular edges as pending; the scheduled and final orders enforce
them. Generated key-name replay remains #2101's separate question.

Pinned by `a_constraint_trigger_releases_its_own_and_its_clones_constraint_slots`,
`ordinary_modules_checks_and_rows_without_a_handover_keep_their_bytes`,
`a_constraint_slot_cycle_is_refused_with_its_steps_named`, and the live
`a_constraint_trigger_rebuild_frees_its_name_before_a_check_or_foreign_key`.

<a id="dec-2100-2"></a>

**DEC-2100.2. A trigger release covers prospective partition clones, and a
partition arrival claims only the clones its parent then creates.** Review
of #2100 found that a new or attached partition with its own check could
reach the parent's old constraint trigger before its conversion to an ordinary
trigger. Measured on PostgreSQL 16 and 18: create fails with 42710 for the
constraint name, and attach with 23505 on the constraint catalog's unique
index. Releasing the constraint trigger first permits both operations.

The dialect's name analysis reads the operation list as well as the baseline.
A release includes the clone slots of partitions the plan creates or attaches,
scoped through the parent's and partition's identities. An arrival reads the
parent's trigger kind after the preceding module operations: it claims a
companion only while the trigger is a constraint trigger. A module creation
claims clones only on partitions already introduced. The baseline still seeds
only standing clones, never ones whose table does not yet exist.

An attach restates a competing own constraint as it stands at that operation,
replaying portable names through the prefix. Its final `shape` is not evidence
that a later check already exists, nor that a removed check still stands.
Inherited clone claims remain visible to replay, but do not make their
standing parent trigger a new independent holder: that trigger's release
still precedes another holder's competing claim.

`CreateTable` and `AttachPartition` join the existing companion handovers in
`after_the_rebuilds`' sink settle. Across an arrival delayed by such an edge,
the existing `needs` constraints keep readers behind it. Rows through its
parent may route into the partition too. A row still precedes module changes,
so a row that would have to cross the release is a named cycle, refused without
changing the plan, rather than being run under a different trigger. No new
ordering pass, rank or hoisting mode is added. Plans without a handover keep
their existing order. A kept constraint trigger remains a named refusal by
the connected plan's existing validation; this change adds no intake rule.

Pinned by `an_arriving_partition_claims_a_constraint_clone_only_until_its_parent_releases_it`,
`an_attach_claims_its_standing_checks_instead_of_its_final_checks`,
`a_delayed_partition_keeps_its_readers_after_it_and_refuses_a_row_cycle`, and
the live `a_created_partition_takes_a_constraint_trigger_name_after_its_release`
and `an_attached_partition_keeps_its_check_after_a_constraint_trigger_releases_its_name`.

<a id="dec-2100-3"></a>

**DEC-2100.3. A constraint-slot claimer that sinks keeps its effects graph's
dependents behind it.** Review of #2100 found that sinking an added unique
or primary key after a trigger conversion left its referencing foreign key
ahead of both. PostgreSQL 16 and 18 refuse that order with 42830: no unique
constraint matches the referenced columns. A replica identity selecting the
key is another reader with the same requirement.

Before the existing `after_the_rebuilds` settle, the shared schedule reads
the portable and dialect effects through `shadow::analyse`, `edges::graph`
and `Schedule::of_graph`. Starting only at claimers a companion-name handover
delays, it adds their outgoing constraints and follows their dependents.
Each reader's `Is(Final)` requirement produces the key's `Creates` edge to
the FK or replica identity. Identity ownership comes from `PlanNames` and `PlanOwners`,
including rename history; SQL text is not used to infer these dependencies.
Unknown ownership is refused rather than read as independence.

This adds constraints to the existing sink settle, not another ordering
pass. A check has no such readers; a foreign key on another standing key
keeps its place. A handover already satisfied imports no edges, and plans
without a companion-name handover keep their existing bytes. The existing
partition-reader constraints and named cycle refusal remain in force.

Pinned by `a_deferred_key_keeps_its_dependents_without_carrying_unrelated_foreign_keys`
and the PostgreSQL 16/18 live
`a_deferred_unique_or_primary_key_keeps_its_referencing_foreign_key_after_it`,
including check and unrelated-FK controls, a replica identity on each key,
and an already ordered trigger-drop control in the unit test.

<a id="dec-1959-1"></a>

**DEC-1959.1. Connected role drops settle membership and compatibility
constraints within their original role slots.** S7 PR4 (#1959) replaces
`order_role_drops`' stable sort with `order::role_drops`. The catalog
memberships have already been written into `DropRole` payloads by the
shared CLI schedule. A holder precedes a dropped member, as before
(DECISIONS 127, 139), through `Catalog` edges with `Authorization` reasons.
Members not themselves dropped add no edge or depth.

The existing `member_depth` remains the one depth calculation, also used
by the differ's initial class sort. Holder edges alone do not preserve its
global layering across separate branches: a ready child could run before
an unrelated root. Constraints between adjacent depth layers keep that
policy: peers are chained in their input order by `Constraint` entries,
and the last peer of one layer precedes the first peer of the next.
Transitivity supplies the remaining cross-layer orders, so a linear number
of compatibility edges suffices. Non-adjacent depth constraints and
same-level `Keep` entries are redundant and omitted; duplicate holder and
compatibility edges coalesce. The operations passed to `settle` are never
pre-sorted.

Only role drops are projected into the schedule, in their input order.
`Schedule::settle` is the only step that reorders them. Its result fills
their original slots, retaining the complete planned-change payloads and
every non-role step's exact position. There is no expansion or new rank,
and no saved-plan format change. An inconsistent membership cycle is
refused by the existing named cycle path rather than emitted in a wrong
order; SQL Server cannot supply a valid cyclic role hierarchy.

The connected read and its error propagation remain unchanged. `Some`,
including an empty map, permits this ordering; `None` skips it and retains
`plan.role-members-unread`. Unread memberships are never used to clear a
payload. Removing the old cross-crate mover retires DEC-1955.1's last
listed exception and its now-empty scanner; the CLI's other pass visibility
restrictions remain, and S7's later compiler-enforcement PR is separate.

The frozen old depth walk and sort live only in a shared `cfg(test)`
oracle. Existing role and connected-schedule pins compare full plans,
and tests compare SQL and saved-plan checksums too. Multi-branch trees,
shared descendants, peers, mixed non-role slots, external members, empty
and single-role plans, and varied role uids pin the same output. The live
`roles_holding_each_other_are_dropped_parent_first_through_a_connected_plan`
also compares the connected artifact with the old order before applying it.

*Superseded by [DEC-3406.6](#dec-3406-6) (#3406): the frozen pre-S7 depth walk and sort is deleted, and so are the depth-layer barrier and the same-depth peer chain. Only the holder edges order role drops: a member sinks to after its own holder rather than after a whole layer, and drops that wait for nothing keep the differ's order. The role and connected-schedule pins assert their own orders, and the live flow test no longer compares its artifact with the old order.*


<a id="dec-2192-1"></a>

**DEC-2192.1. A SQL Server schema-bound function caller requires the final
incarnation of each managed module its own definition may reference.**
(#2192.) The differ already ranks a callee's in-place edit before a caller
that binds to it. The effects did not state the reference, so the verifier
accepted the reverse order and the commutation audit found SQL Server's
3729: creating the bound caller prevents the callee's later alter.

`Mssql::engine_effects` reads `CreateModule` and `AlterModule` payloads and
adds `Is(Module, Final)` for referenced modules in the desired model,
excluding the caller itself. The callee's existing `Rewrites` supplies the
edge; the ordinary verifier and `settle` consume it. No rank, pass,
statement or sealed format changes. A module with no creation or edit in
the plan remains a baseline instance and adds no ordering edge.

The function header keeps its authored options, whereas the model cannot
hold a schema-bound view's options (DECISIONS 29). The header check reuses
`Mssql::code_only` and the module reader's `qualified_name` and `skip_ws`:
parenthesized parameters and returns, quoted names, and `EXECUTE AS` cannot
masquerade as a binding option or the body boundary. A function callee
counts only where it is called, `schema.name(`, through
`Dialect::qualified_calls`: a bare two-part name may be an alias's column,
`app.g` under alias `app`, and two edited functions spelling each other's
names that way would otherwise read as a cycle the engine does not have.
Matching preserves exact schema and leaf spellings. If the desired model
holds distinct qualified module names that lowercase to the same pair,
that is evidence of a case-sensitive catalog: only an exact spelling binds
one of those neighbours. For a unique qualified name, a case-insensitive
fallback still binds `APP.F(` to the sole managed `app.f`. The candidate
set includes the caller, so its own exact spelling cannot bind a neighbour.
This is an offline refinement, not a collation claim; accent-insensitive
matching that needs connected facts remains #2221.

Any other callee, a view in `FROM`, uses the same exact-first, unique-fold
rule. `Dialect::may_name_qualified_exact` reuses the existing code/boundary
scan while preserving case; the unambiguous fallback still uses
`Dialect::may_name_qualified`, already used for SQL Server's computed-column
effects. No second lexer is introduced.
Neither check treats a literal or comment as code. Reading the desired
module's definition instead of the operation's payload would state the
wrong requirement for a split or replaced step.

Only binding callers add these requirements. Requiring every ordinary
caller's callee to be final would manufacture cycles between unbound
procedures that may call one another. No catalog query can answer for a
caller the plan has not created yet; this pure lexical effect complements,
and does not replace, the existing catalog dependency reads (DEC-1431.1).

Pinned by `schema_bound_callers_require_their_callees_final_definition`,
`a_callers_binding_requirement_reads_its_own_payload`,
`case_distinct_callees_do_not_invent_a_schema_bound_cycle`,
`an_unambiguous_case_insensitive_callee_still_binds`, and
`an_exact_callee_spelling_wins_over_a_case_only_neighbour` in
`crates/pbps-mssql/tests/engine_effects.rs`: creates and alters, backwards
refusal, settling, self-reference, other schemas, non-code text and unbound
callers. The case tests cover stable `app.F`, edited `app.A` and `app.f`
without an invented cycle, A-before-f verification, the single-name fallback,
and exact winners for both functions and views. The live
`schema_bound_callers_block_reversed_edits_and_plain_callers_commute`
checks the engine's 3729, successful ordinary order, unbound commutation,
read-back and an empty next plan. The audit keeps
`held_a_function_edited_before_a_bound_caller` without a gap listing, so
removing the callee's rewrite now exposes its failure on SQL Server and
it is no longer `UNSHOWABLE` in `scripts/effect-mutations.py` (DEC-2091.1).

<a id="dec-1558-1"></a>

**DEC-1558.1. A connected PostgreSQL plan hands a detached clone's catalog
name to its next holder through exact release facts and the existing slots
and effects schedule; each detach keeps its own block and guards.** (#1558.)
Two detaches may hand over a name the declarations never held: a pure
partition records no name for its parent's index clone. Measured on 16 and
18, the differ's alphabetical order can give the name to the first detach
while the second still holds it. DEC-1565.1 rolls that apply back by name;
the final declarations are valid if the second detach runs first.

The connected name inventory reads each detached table's index-inheritance
links, as its DO block does. The same read covers the indexes behind primary
and unique keys through their constraint-parent links. Only a unique match
whose declared name differs releases a slot. A retained name, an unnamed
key, a missing clone or an ambiguous match supplies no release: the existing
occupied-name refusal and per-detach guards remain the answer. Actual query
failures remain errors. Foreign keys and checks are table-local and supply
no schema relation-name release.

These catalog facts bind slots to the detaching table's recorded uid, never
to an operation position a later module pass may change. The same facts
feed `slots::carried`, the slot replay and the connected name replay. The
`Catalog` handover edges join the effects in the existing
`order_carried_moves` route from DEC-1986.1, so the delayed claimant carries
its consumers after it and other steps keep their relative order. A cycle
keeps the occupied-name refusal, naming the detaches and their held name
with the two-plan remedy, before either plan artifact is published.

No generated name is predicted, no class rank or ordering pass is added,
and no multi-detach DO block changes the statement or checkpoint boundary.
The original blocks still choose their own temporaries and guard actual
names under the parent's lock, including exchanges within one detach.
Pinned by `catalog_clone_releases_order_detaches_before_their_claimants`,
`the_slot_replay_refuses_a_detach_before_its_catalog_release`,
`only_uniquely_identified_renamed_clones_release_their_names`, and the CLI
live flows `detaches_follow_their_catalog_clone_name_handovers_on_both_servers`
and `cyclic_or_retained_clone_claims_refuse_before_plan_publication_on_both_servers`.
The flows cover renamed index, primary-key and unique clones, a handover
chain, a per-detach exchange, cycles, retained and unnamed-key holders,
row preservation, verify and an empty next plan on both server versions.

*Amended by [DEC-3142.1](#dec-3142-1): an exchanged key clone is released under
the parent constraint whose declared name it takes.*

<a id="dec-1558-2"></a>

**DEC-1558.2. A rename claiming a detached clone's name joins the existing
Catalog handover's effect closure, whether the partition stays or is
dropped.** (#1558, PR #2214 ready review.) Measured on PostgreSQL 16 and 18,
a table rename can take a clone's old relation name directly, or carry an
index there through `SET SCHEMA`. Both plans are valid when the partition
releases the name first. The same is true of a partition drop with
`detach_from`: its detach and drop free the clone before the rename.
These plans pass the differ's guards because the partitioned parent stands
unchanged; DEC-1690.1's parent-rename refusal still applies to the parent.

`relation_names_created` deliberately excludes renames. Using only that
creation list to seed the handover's effect closure kept the rename fixed,
so the existing slots edge could not settle across the detach or partition
drop. `order_carried_moves` now also seeds a `RenameTable` claimant from that
exact Catalog edge and recognizes a partition drop that frees its occupants.
It still requires the catalog release, settles the same slots and effects,
keeps other steps in their relative order, and keeps each detach's block and
guards. No new ordering pass, rank or predicted clone name is needed.
A clone kept under its old name, attached or detached, supplies no release;
the existing occupied-name refusal remains the answer.

Pinned by the unit tests
`a_table_rename_follows_the_partition_releasing_its_target_name`,
`a_schema_move_follows_the_partition_releasing_its_carried_index_name`, and
`rename_claims_cannot_take_a_retained_partition_clone_name`, and their
`_on_both_servers` CLI flows. Both release forms preserve the renamed table's
rows, the surviving detached table's rows and its declared index; verify and
the next plan agree after apply. The negatives publish neither plan artifact
and leave the rows and partition membership untouched.


<a id="dec-2228-1"></a>

**DEC-2228.1. A step that releases a baseline schema binding precedes the
old callee's rewrite through an ordering-only effect requirement.** (#2228.)
SQL Server refuses an in-place callee edit with 3729 while a schema-bound
caller still references it. The desired caller may remove SCHEMABINDING,
retarget the call, or remove it entirely: reading only the new payload
(DEC-2192.1) misses the binding that the baseline still holds.

`Mssql::engine_effects` scans the baseline function definition using the
same header and managed-callee lexical matching as the desired definition.
A caller's `AlterModule` requires `BeforeRewrite(Module(old_callee))` only
for bindings its own replacement releases; a split caller attaches the
requirement to `DropModule`, never to its later `CreateModule`. New callers,
unbound baseline callers, retained bindings and non-code names add no
release requirement. Matching keeps exact case and uses a folded fallback
only for an unambiguous managed name, separately in each snapshot. This
uses the supplied baseline model offline too, without connected catalog
facts. Collation-aware matching and alias-column ambiguity for view names
remain the separate work in #2221 and #2143.

`BeforeRewrite` is internal, generic and ordering-only: the graph draws an
edge from its step to every other rewrite of its key, and none to itself.
No rewrite makes the requirement vacuous; it asserts neither existence nor
an incarnation. `Is(Base)` keeps its deliberate ordinary-rewrite semantics
(DEC-1954.4). The verifier checks the new edge through the same graph and
settle path as other effects, including when incarnation checks are off.

The shared CLI schedule calls `order::before_rewrites` after its existing
expansions. That generic entry analyses effects and returns the original
plan unless it carries this requirement and has a corresponding rewrite
edge. When active, it settles only edges incident to a BeforeRewrite
participant: the release, the rewrites of its key, and their transitive
dependents. Incoming prerequisites still constrain those participants.
Keep entries preserve the relative order of every other step. Edges owned
by the later connected computed-column pass are excluded before finding
dependents, using the same predicate as the observer's deferrals; an
independent computed rebuild must not reverse a Keep or run before its
catalog read merely because this plan also releases a binding. The callee
rewrite sinks after the release under DEC-1956.2; no SQL Server rank,
standalone reorder pass or hoisting policy is added. A conflicting Keep or cycle uses the existing
named refusal. The class-order observer records BeforeRewrite edges as
pending only before the shared schedule; its output and the final order
must satisfy them. Plans without the requirement retain identical steps,
emitted SQL, saved-plan bytes and checksum.

Pinned by `a_before_rewrite_requirement_orders_every_other_rewrite_without_requiring_presence`
in `pbps-diff`, and `releasing_a_baseline_binding_precedes_the_old_callees_rewrite`,
`a_split_caller_releases_its_binding_at_teardown_and_rebinds_after_the_rewrite`,
`only_an_actual_old_binding_that_the_step_releases_adds_before_rewrite`,
`baseline_bindings_preserve_case_and_allow_only_unambiguous_folding`,
`binding_release_settle_keeps_unrelated_steps_outside_its_scope`,
`incompatible_binding_releases_are_refused_with_the_cycle_members_named`, and
`plans_without_before_rewrite_keep_identical_steps_sql_and_sealed_bytes`
in `pbps-mssql`. The CLI live
`baseline_schema_bindings_are_released_before_callee_rewrites` measures the
baseline's 3729 before planning, checks offline and connected release-first
order for all three release forms, applies the saved plan, verifies the
results and read-back, and requires an empty next plan.

The draft review's combined case is pinned by
`binding_releases_leave_computed_column_rebuilds_for_the_connected_stage`
(independent and incident computed edges),
`binding_release_dependents_follow_the_rewrite_transitively`, and the live
`binding_release_and_an_independent_computed_rebuild_both_apply`. The live
case confirms 3729 and the computed binding in the catalog, preserves the
computed steps at the shared stage, then applies the combined revision
with its catalog release edges and checks the recomputed persisted value.

The CLI live `binding_releases_preserve_independent_connected_computed_releases`
also covers the ordinary connected path: a separate function drop follows
its computed column's drop through the existing catalog pass, while the
binding release precedes its own callee rewrite. The saved plan applies,
verifies and leaves an empty next plan.

<a id="dec-1503-1"></a>

**DEC-1503.1. A new PostgreSQL table exposes its relation before the generated
expressions that call planned functions bind.** Holding the entire table
made its relation, row type and engine-chosen array type arrive late. Naming
consumers then needed predictions about collision spellings, including names
PostgreSQL can change as another relation arrives. The expansion instead
creates the prefix before the first such generated column, then adds every
remaining column in declaration order. This is the primary path on every
server and offline: learning a version does not change a splittable plan.
Recorded column UIDs are retained; no Change variant, sort rank, name trial
or type-identity format is introduced.

Two shapes cannot use that split: a partition key in the suffix must exist
in CREATE TABLE, and a generation cannot read a column absent from its
creation statement, including a prefix generation reading the suffix. With
an immutable connected capability at least
`SET_EXPRESSION_ARRIVED_IN` (PostgreSQL 17), the table instead creates the
full column shape, using typed NULL placeholders for generations that call
planned functions, then the existing AlterColumnExpression installs their
real expressions. Unknown/offline and
older capabilities keep DEC-1274.2's whole-table hold for those two shapes.
DEC-1503.4 additionally covers called functions that name the table or its types.
The ordinary schedule, resolver preparation and scratch share these typed
parts. The pure dialect chooses parts; the differ states edges and settles
them, and scratch lowers the same parts before selecting any chained-fill
transaction boundary. The bounded two-part Rewrite::Split cannot represent
a declaration-length suffix and is not used.

Prefix-only keys, checks and indexes stay in CREATE rather than adding
statements whose inputs already fit the prefix. Indexes split
out of CREATE retain its transactional behavior even when the
table carried an online hint; a standing table's index retains its strategy.
Column effects and explicit edges put seed rows after the complete columns
and real expressions, and keep deferred validators after the rows
and new triggers after them. Keys, indexes and referencing foreign keys
follow their inputs. Modules naming the table follow its complete column
shape, SELECT * included. DEC-1503.4 narrows the prefix exception to proven
relation-name-only references and a called function that names neither the
table nor its types. Called readers use a full-shape placeholder, or keep
the named whole-table cycle without the capability. Existing lexical scans
supply these conservative dependencies. Placeholder binding checks run at the real
expression installation, and producer transitions prove their absent opening
inventory from the preceding typed CREATE and recorded UIDs, never from
unsealed provenance. Apply's created-table inventory includes the typed added
column names while their existing field promises still reject wrong types,
value sources or undeclared columns.

Measured on PostgreSQL 16 and 18: the literal regclass consumer, reverse pair,
array `_a` and colliding `_a_1` compile and apply with declared column order;
plain splits keep the same SQL with known or unknown versions. A suffix
partition key (including a real child), a generation reading a later column
and stored values follow the selected path. Capture's existing refusal of
regclass/regtype constants remains unchanged (capture/profile.rs); those
name cases measure ordinary apply and scratch compile. Full producer sealing,
saved-plan round-trip and target-only closing measure plain splits, the two
exception shapes and seed rows. Qualification of partition-bound nodes is
also unchanged; producer closing measures the partitioned parent, while
ordinary apply measures its child.

Pinned by `generated_table_parts_keep_names_early_and_columns_in_declaration_order_on_every_version`,
`called_table_readers_require_full_shape_or_keep_the_named_hold`,
`generated_table_parts_apply_with_the_declared_column_order_values_and_names`
(`crates/pbps-cli/src/dependents/generated_tests.rs`),
`an_offline_plan_creates_what_a_new_table_calls_before_it` and
`a_bootstrap_creates_what_a_new_table_calls_before_it`
(`crates/pbps-cli/tests/flow_pg.rs`),
`placeholder_bindings_are_measured_at_the_real_expression_and_fill_uses_the_complete_shape`
(`crates/pbps-pg/src/resolver/reconstruct/tests.rs`),
`generated_creation_parts_provide_columns_before_rows_and_preserve_stored_value_effects`
(`crates/pbps-pg/tests/generated_parts.rs`),
`a_generated_placeholder_created_in_the_plan_has_no_opening_inventory`
(`crates/pbps-cli/src/resolver/server/transitions_tests.rs`), and the live
`scratch_generated_table_parts_compile_literal_and_collision_names_before_functions`
and `resolver_generated_table_parts_seal_and_close_plain_exception_and_row_shapes`
(`crates/pbps-cli/src/resolver/server/scratch/live_tests.rs`).


<a id="dec-1503-2"></a>

**DEC-1503.2. Creation parts keep each generation's inputs available when
it binds, including a generation before the planned-function cut.** A
prefix generation reading an ordinary suffix column becomes invalid if the
suffix is removed: `id, a GENERATED AS (b * 2), g GENERATED AS (app.f(id)), b`
cannot create its prefix without `b`. The shared parts helper therefore
checks every generation for inputs that splitting would create later.
A forward read entirely within the prefix remains splittable;
scanning all later columns without considering the cut would unnecessarily
hold it. This uses the existing lexical read scan and the two existing
unsplittable paths, without a new ordering pass or edge kind.

Connected PostgreSQL 17+ creates the full shape and replaces only the
planned-function generation with SET EXPRESSION. The independent prefix
generation retains its real text. Unknown/offline and PostgreSQL 16 retain
the whole-table hold. The ordinary plan and scratch use the same choice.
CHECKs, primary and unique keys, and index column, expression, INCLUDE and
filter dependencies on suffix columns already move to the suffix. Foreign
keys are already separate in the differ, and the raw creation-parts helper
also moves every inline foreign key, including one on prefix-only columns.
These shapes need no additional hold.

Pinned by `a_prefix_generation_reading_a_removed_column_requires_the_full_creation_shape`,
`prefix_generation_inputs_kept_in_create_do_not_prevent_the_suffix_split`,
`prefix_keys_checks_and_indexes_stay_inline_while_suffix_constraints_wait`
and `a_primary_key_using_a_suffix_input_waits_for_its_column`
(`crates/pbps-pg/tests/generated_parts.rs`),
`only_unsplittable_generated_tables_use_known_set_expression_capability`,
and the expanded live tests
`generated_table_parts_apply_with_the_declared_column_order_values_and_names`
and `resolver_generated_table_parts_seal_and_close_plain_exception_and_row_shapes`.
The live cases on PostgreSQL 16 and 18 check the declared column order,
computed values, offline hold, connected version choice, and producer
sealing and closing; prefix-only inputs remain controls for the ordinary split.

<a id="dec-1503-3"></a>

**DEC-1503.3. Generated-table creation parts retain their CREATE's risks;
finishing a new table does not acquire standing-table alteration risks.**
(#1503, PR #2222 ready review.) A connected PostgreSQL 17+ placeholder installs
its real expression before seed rows. No standing value is recomputed, so
classifying that installation as a standalone AlterColumnExpression invented
a `narrowing` approval for an otherwise safe creation. The same mistake
added `not-null` or `constraint` approvals to suffix columns, keys, checks,
unique indexes and inline foreign keys split from the CREATE. These parts
now retain their source creation's risk set through ordinary planning and
resolver preparation, including a second lowering of its checks and indexes.
The complete typed plan identifies a newly generated table by its column
installation parts, so older lowering routes and separately emitted
validators of that table receive the same context. Other new-table plans
retain their existing classification.

Saved-plan validation re-derives this context from the typed plan: an
installation or validator must follow an ordinary CREATE of the same table
UID, resolved through PlanNames. Provenance is diagnostic, absent after
serialization, and proves no identity or absence of standing data. A missing CREATE, a different holder,
a partition filled from a DEFAULT, and destructive changes cannot use that
context to suppress their intrinsic risks. A standing table's SET EXPRESSION
still carries `narrowing`, even with a forged creation-part annotation.
The normal column and part guards still check source kinds, fields, names
and complete primary-key, unique, check and index inventories. Risk approval
does not grant ownership of an undeclared field or object.

Measured on PostgreSQL 16 and 18: the suffix partition-key and later-column
shapes retain their old hold on 16 and use placeholders on 18; both apply
without alteration approvals. The plain split also adds NOT NULL columns,
keys, CHECKs and unique indexes without those approvals. Seed rows follow
the complete columns and real expression. A populated standing table refuses
an unapproved expression rewrite and recomputes its stored value only after
`--allow narrowing`. The resolver's sealed creation parts keep the same risks
through saved-plan validation and target-only closing.

Pinned by `generated_expression_installations_keep_their_creation_risks`,
`generated_columns_and_validators_keep_their_creation_risks`,
`preparing_generated_creation_parts_preserves_their_creation_risks`,
`saved_creation_part_risks_require_a_preceding_create_of_the_same_table`,
`new_generated_expression_parts_keep_per_part_risks_on_both_servers`,
`split_generated_columns_and_validators_keep_per_part_risks_on_both_servers`,
`a_standing_generated_expression_still_requires_narrowing_approval`, and
`resolver_generated_table_parts_seal_and_close_plain_exception_and_row_shapes`.

<a id="dec-1503-4"></a>

**DEC-1503.4. Every creation-part consumer uses the complete shape unless its
reference is proven to resolve only the relation name; empty-table risks
require each receiving part before every row write.** A prefix is
sufficient for a regclass name resolution, but not for a composite cast,
array or row type use, column read, TABLE, or target-list-free INSERT.
The dialect explicitly classifies these references. PostgreSQL reuses its
identifier, literal and code scans: a single literal cast to regclass, with
parentheses and the supported built-in casts, is proven name-only. An unknown
form requires the complete shape. Array references include collision suffixes
seen in the text and conservative truncated-name candidates; no allocated
array name is predicted. The reverse held pair retains its prefix-to-name
edges and succeeds. Replacing its CHECK with a composite cast closes a named
cycle, while a one-way composite consumer waits for the complete columns.

A planned function called by a generation that names the table or its types
requires full-shape CREATE with placeholders on connected PostgreSQL 17+.
Unknown/offline and older capabilities keep the whole-table hold and its
named cycle refusal. A function that names neither still permits the primary
split. This replaces the NATURAL, star-versus-multiplication and row-alias
whole-row detectors, rather than adding SQL constructs to them. Ordinary
planning, resolver preparation and scratch use the same expansion; both
retained-hold readers use the same table/type reference scan. Every consumer,
including a new table's CHECK/default/generation, row defaults and types, and
modules, receives the corresponding name-only or complete-shape edge through
the existing settle. No ordering pass or rank is added. Capture's existing
regclass/regtype constant refusal is unchanged.

Creation-risk derivation resolves each row write and expression installation
through PlanNames at that step, by table UID. If any installation follows an
InsertRow, UpdateRow or DeleteRow into that identity, the family cannot claim
empty-table context and retains intrinsic alteration risks, including
narrowing. Another safe installation cannot certify the later one. Each
creation-eligible part must itself precede the owner's first classified row
write: a safe installation cannot certify a later NOT NULL column, CHECK,
key or index after rows or an attachment. The final resolver order re-derives
the same risks before sealing its ordering proof and operation copies;
ordinary planning derives them after settlement too. Scratch lowering only
compiles SQL and grants no risk approval. Saved-plan validation calls the
same derivation, so reordered or hand-built artifacts
cannot suppress the approval with unsealed provenance or a preceding CREATE.

Pinned by `only_proven_relation_name_literals_use_the_prefix`,
`called_table_readers_require_full_shape_or_keep_the_named_hold`,
`composite_consumers_and_views_wait_for_the_complete_table`,
`creation_risks_require_all_installations_before_every_row_write`,
`every_creation_risk_recipient_requires_its_own_empty_table_position`,
`resolver_creation_risks_follow_the_settled_parts_and_seal_that_order`,
`saved_creation_part_risks_require_a_preceding_create_of_the_same_table`, and
the live `called_table_readers_use_complete_shapes_and_old_servers_keep_the_hold`,
`saved_rows_before_expression_installation_cannot_clear_narrowing`,
`generated_table_parts_apply_with_the_declared_column_order_values_and_names`
and `resolver_generated_table_parts_seal_and_close_plain_exception_and_row_shapes`.
The live `creation_parts_after_rows_keep_their_risks_on_both_servers` also
measures late NOT NULL and CHECK parts on PostgreSQL 16 and 18.


<a id="dec-1503-5"></a>

**DEC-1503.5. Creation-part selection follows the same transitive module
relation as settlement.** A generation calling a planned function can reach
a table reader through any number of new or altered modules. Selection walks
the provider edges built by the same helper as ordering: the dialect's
`generation_may_call` scan or a declared module dependency, with the same
self and same-name exclusions. A visited set terminates cycles without
hiding them from settlement. Every reachable complete-shape reader selects
the existing placeholder on connected PostgreSQL 17+; unknown/offline and
older servers keep the whole-table hold. A reachable function cycle still
receives the existing named refusal. Unreachable readers and name-independent
chains retain the primary split.

Ordinary planning, resolver preparation and scratch reconstruction pass the
same declared module dependencies into the shared expansion. A placeholder's
provisional attrdef does not claim the final expression's observed binding:
only an installation with matching column identity, from/to expressions and
logical source certifies that distinction. A CREATE already containing the
final expression, or an unrelated later rewrite, keeps its own binding edges.
This changes
neither capture's regclass/regtype constant refusal nor transaction boundaries,
and adds no ordering pass or rank. The direct-only selection was wrong because
its graph differed from the constraints it later asked settle to satisfy.

Pinned by `transitive_table_readers_use_placeholders_and_keep_old_holds`,
`declared_callee_dependencies_share_the_ordering_closure`,
`scratch_transitive_readers_share_lexical_and_declared_dependency_closures`,
`placeholder_creates_do_not_claim_the_installed_expressions_bindings`,
and the live `transitive_table_readers_apply_placeholders_or_keep_the_named_hold`
and `resolver_generated_table_parts_seal_and_close_plain_exception_and_row_shapes`.

<a id="dec-1503-6"></a>

**DEC-1503.6. One exhaustive Change classification supplies structural
complete-table consumers and row writes for generated creation parts.**
An attachment needs both the child's and the parent's complete columns.
Ordering only newly created partitions left an ordinary standing table's
ATTACH against the prefix. The existing structural edge now starts at
`complete` for either form. The retained whole-table path uses the same
classification, including offline and PostgreSQL 16. No pass or rank is added.

Attaching a standing table also introduces its possibly populated rows into
the parent. An attachment before any expression installation therefore loses
the family's empty-table risk context, including `narrowing`, in ordinary
planning and saved-plan validation. The derivation uses PlanNames at each
step and records partition membership by UID: writes through a child reach
all its current ancestors, including after renames. Detaching or deleting
rows never restores an empty-table proof. A DEFAULT move records its source,
new destination and parent; it cannot borrow an ordinary empty CREATE.

The table below is exhaustive over Change kinds. "Write" means an operation
that invalidates the empty-table proof; it includes removals conservatively.
Column DDL can convert, fill or recompute existing values but cannot populate
an empty table, so it does not invalidate that proof by itself. Such changes
retain their intrinsic risks unless the existing creation-part eligibility
rule explicitly admits them. A creation part follows its own column and
validator chain rather than depending on itself as an external consumer.
Installed expressions and module definitions additionally use the existing
lexical references, with only proven relation-name references using the
prefix (DEC-1503.4).

| Change kind | Needs the complete table | Write invalidating emptiness |
| --- | --- | --- |
| `CreateTable`, ordinary | No; it supplies the table | No |
| `CreateTable`, partition | Parent | No for an empty new partition; with `beside_default`, destination, DEFAULT source and parent are writes |
| `AttachPartition` | Child and parent | Child and parent, even without declared DML |
| `DetachPartition` | Child and parent | Child and parent; removal does not prove emptiness |
| `DropTable` | No; only relation identity is needed | Dropped table and `detach_from` parent |
| `RenameTable` | No; only relation identity is needed | No; identity and membership survive the rename |
| `AddColumn`, `DropColumn`, `RenameColumn` | Owner, except the creation's own installation chain | No; filling or removing columns does not introduce rows |
| `AlterColumnType`, `AlterColumnNullability`, `AlterColumnDefault`, `AlterColumnExpression`, `AlterColumnNumbering` | Column owner, except the creation's own installation chain | No; conversion and recomputation preserve an empty row set; defaults and numbering govern later writes |
| `AddComputedColumn`, `DropComputedColumn` | Owner; SQL Server-only forms remain classified | No; computing or removing values does not introduce rows |
| `SetColumnDeprecated` | Column owner | No |
| `SetPartitionDefault`, `SetPartitionNotNull` | Partition | No; inherited/default definitions and validation do not introduce rows |
| `SetPrimaryKey`, `AddUnique`, `DropUnique`, `DropForeignKey`, `AddCheck`, `DropCheck`, `AddIndex`, `DropIndex` | Owner, except the creation's own validator chain | No; validations and physical index work do not introduce rows |
| `AddForeignKey` | Owner and referenced table, plus its supplied key | No; installing a cascading action does not execute it |
| `InsertRow`, `UpdateRow`, `DeleteRow` | Written table; existing row/validator/trigger ordering remains | Written table and its current partition ancestors |
| `CreateModule`, `AlterModule` | Trigger's `on` table and tables/types named by the definition | No at installation; a trigger or routine body is installed, not invoked. Its execution belongs to the invoking row operation |
| `DropModule` | No | No; dropping a trigger or routine does not execute it |
| `SetReplicaIdentity`, `SetStorageParameters`, `SetTablePersistence`, `SetIndexStorageParameters` | No; existing object identities suffice | No; physical storage rewrites preserve an empty row set |
| `DropPolicy` | No; only the existing owner/name is needed, and no new predicate binds (DEC-1173.1) | No; removing a policy introduces no rows |
| `CreatePolicy`, `SetRowSecurity` | Owner; policies bind complete columns before flags activate them | No; installing or activating policies does not introduce rows |
| `SetDataMode`, `SetEnsureKeys` | No; recorded declaration metadata | No; their DML is represented separately |
| `CreateRole`, `DropRole`, `RenameRole`, `Grant`, `Revoke`, `PublicExecution` | No; name/permission operations | No |

There is no separate inherit, copy, move-rows, truncate or trigger-execution
Change variant. Partition inheritance is represented by CreateTable's
`partition_of`, AttachPartition and DetachPartition; DEFAULT row copying and
moving is represented by CreateTable's `beside_default`. The exhaustive match
has no wildcard arm, so adding any future kind requires this decision again.
Every kind has a unit pin, including trigger installation, DEFAULT moves,
detach and the metadata-only negatives.

Pinned by
`every_change_kind_has_its_complete_shape_and_row_write_classification_pinned`,
`attachments_follow_complete_columns_and_unsplit_attachments_keep_their_order`,
`saved_creation_part_risks_require_a_preceding_create_of_the_same_table`,
and the live
`attached_generated_partitions_use_complete_shapes_and_preserve_recomputation_risks`.
The live test executes connected and offline choices on PostgreSQL 16 and 18,
keeps the whole-table fallback where SET EXPRESSION is unavailable, and on 18
measures the populated attachment's recomputation with the required narrowing
risk after rejecting a saved artifact that clears it.

<a id="dec-1959-2"></a>

**DEC-1959.2. Callable checks, expression indexes and defaults of new tables
are split by an expansion; Split has two required parts and a variable tail.**
Part of #1959, S7 PR1. The generated-table expansion still runs first and
keeps DEC-1503.6's exhaustive structural-use classification and per-part
creation-risk derivation. The remaining `split_new_tables` work is
`order::new_tables::NewTables`: one obligation for each earlier CREATE whose
check, expression-bearing index or eligible default may call a planned
function. It replaces that whole change with its bare CREATE, then checks,
indexes and defaults in their existing order. A row-consumed default or one
without a recorded column UID stays in CREATE. No part is added solely to
break a cycle, so no breaker is introduced.

The existing two-part Split cannot describe several deferred expressions.
Its required pair remains an array; an optional tail cannot make a split
empty or unary. Existing callers pass an empty tail. Every part receives the
same logical source and SplitPart role, and the existing whole-only guard,
transformation contract, targeted-progress check and fixed rewrite budget
are unchanged. The tail is consumed in the same rewrite, not by repeatedly
splitting a part the contract forbids splitting.

This expansion moves no existing step. Its parts replace CREATE in place,
and its final schedule has no edges: the existing Sink tie-break preserves
that order. The existing lexical and generated-part constraints subsequently
place the expressions; no rank, tie-break or reordering pass is added.
Ordinary split parts keep their previous intrinsic risk classification.
Generated creation parts keep their existing marker and typed risk rules;
diagnostic provenance is never evidence of an empty table. The resolver's
engine seam and its lowering remain unchanged.

Only cfg(test) contains the frozen pre-conversion split and driver. Every
cfg(test) split call compares the result count, serialized plan bytes,
emitted SQL and fixed-metadata saved-plan checksum. Every weave call that
reaches the driver and every existing driver pin also compares the old
driver's result or refusal, including its rewrite count and provenance. Newly reported split origins are tested
separately and remain absent from saved plans (DEC-1958.3).

Pinned by `split_parts_match_the_frozen_plan_sql_and_checksum_for_32_uid_seeds`,
`every_tail_part_keeps_the_source_and_other_whole_steps_keep_their_order`,
`a_tail_split_does_not_escape_the_existing_budget`, the existing progress,
whole-only and final-obligation driver negatives, and the live
`expanded_table_checks_indexes_and_defaults_execute_on_both_servers`.

*Superseded by [DEC-3406.6](#dec-3406-6) (#3406): the frozen pre-conversion split and expansion driver are deleted. The split and driver tests assert their own counts, parts and refusals; nothing compares bytes, SQL or checksums with an old pass.*


<a id="dec-1959-3"></a>

**DEC-1959.3. The retained function holds and scratch phase order are
constraints settled by Schedule, with the existing Sink tie-break.**
Part of #1959, S7 PR2. The CLI keeps the same wait selection, held closure
and conservative `needs` relation. Each callable column or retained whole
table waits for the later function creates its expressions name. A held
step follows every earlier step it needs; an otherwise free step follows
any held predecessor it needs. Free steps are explicitly chained in their
input order. Every edge stays inside the old first-waiter/last-function
window, so its prefix and suffix retain their positions. There is no new
rank, priority or Keep-based substitute for the free chain.

Schedule's cycle waiting set replaces the local Kahn loop's unfinished
steps in the existing diagnostic. The named functions, blockers and two-plan
remedy remain unchanged, as does the early refusal of a held partition create
that moves rows out of DEFAULT. Creation parts still use DEC-1503.6's shared
structural classification and per-part risk rules; this conversion changes
neither generated expansion nor the resolver engine seam.

Scratch preserves the sequential compatibility of its retained whole-table
holds. For each late table, a lexical scan partitions the preceding module
projection into free peers and table-reader closure. Compatibility edges
keep free peers before the complete table group, readers after it, and the
remaining peers after those readers. The next table reads the projection
returned by Schedule, rather than a locally spliced list. Edges also chain
foreign keys naming late tables after the modules, and preserve the existing
Types, Tables, Keys, Modules and Expressions phase barriers (the first is
DEC-2407.1's). Only the scheduler's
permutation is applied to lowering metadata; every source operation remains
the actual typed expansion's change.

Phase compatibility must settle separately before the existing generated
constraints: those constraints may legitimately move a key across a phase
boundary. Combining the phase barriers with them would invent a cycle that
the previous stable phase sort did not impose. The emitted statements,
metadata and binding/name trials are unchanged. No new ordering pass or
SQL/name allocator is added.

Both former movers live only under cfg(test). Every test-build CLI hold
compares result/refusal, serialized plan bytes, SQL and a fixed-metadata
saved-plan checksum with its frozen predecessor. Scratch compares every
Step field and its SQL before the unchanged generated settlement, including
phase, operation, names and binding metadata. The free-chain graph contract
is checked separately so its required edges cannot silently disappear.

Pinned by `function_windows_match_old_bytes_for_32_uid_seeds_and_named_cycles`,
`multiple_holds_and_phase_peers_match_the_old_metadata_for_32_uid_seeds`,
the existing column/row/partition/literal/declared-dependency negatives, and
`held_tables_and_readers_compile_with_their_keys_on_both_servers` and
`callable_columns_precede_their_readers_and_real_cycles_are_refused_on_both_servers`
on the pinned PostgreSQL 16 and 18 fixtures.

*Amended by [DEC-2389.1](#dec-2389-1): PostgreSQL's scratch route has no
phases and no retained hold. Its parts are ordered by constraints alone.*

*Superseded by [DEC-3406.6](#dec-3406-6) (#3406): the frozen function hold and its free-chain graph-contract check are deleted, and so is the free chain: free steps keep their base order through Sink, and a declared edge between two of them is followed instead of refused as a cycle. A cycle among free steps alone is named as the schedule names it. The hold tests assert their own positions and refusals.*


<a id="dec-1959-4"></a>

**DEC-1959.4. A partition's own default after a parent SET is an expansion
obligation, and its restoration order is constraints consumed by settle.**
Part of #1959, S7 PR3. The parent's `SET DEFAULT` recursively overwrites its
partitions' defaults (DEC-1581.1). `order::parent_defaults::ParentDefaults`
adds a missing `SetPartitionDefault` through `Rewrite::Add`, as a restoration
of the existing parent operation. It uses the partition's real UID, the
same declared own value and parent fallback, and the dialect's risks.
It preserves the named refusal when no supplied identities name the partition.
The existing driver retains its transformation, targeted-progress and budget
checks. No new logical change, Change kind, SQL spelling or engine seam is added.

An existing restoration is reused, including its complete payload and origin.
The final parent SET on a column precedes the selected restoration through
an Effect constraint with the Restoration reason; earlier sets retain their
base order, so this one restoration serves them all. A partition created
later already sets its own default and needs nothing extra. Inherited
values and other columns do not acquire restorations. Equal `from` and `to`
values still need this obligation: replaying the SET during a rebuild
recursively overwrites a partition's distinct own default.

The old loop inserted each missing or earlier restoration immediately after
the parent in declaration order, reversing those peers. Parent edges alone
with Sink retain the earlier peers' input order instead: `[Ra, Rb, P]`
would become `[P, Ra, Rb]`, rather than `[P, Rb, Ra]`. Explicit Lexical
compatibility constraints chain those restored peers in the old relative
order, like DEC-1959.1's same-depth chain. **These compatibility constraints
exist only for byte-identical output.** They add no rank, tie-break or pass.
Later original restorations retain their place. The initial typed input
identifies additions made in this expansion; diagnostic provenance does not
decide their order, including on a re-run. The expansion returns only
additions and edges; no production code locally removes, inserts or sorts
operations to obtain this order. Schedule's existing Sink policy applies
the constraints through the expansion driver's settle.

The CLI keeps its existing call site and returns only the operation-count
increase, not the number of rewrites. Only cfg(test) retains the frozen
pre-conversion function from dd84f894. Each successful test-build call
compares complete operations, serialized bytes, SQL and a fixed-metadata
SavedPlan checksum; every outcome compares added counts or refusal text.
New diagnostic restoration origins are checked separately and stay unsealed.
The oracle runs on current PR1/PR2 inputs, rather than old #1503 output snapshots.

Pinned by `parent_default_restorations_match_old_bytes_for_32_uid_seeds`,
`restoration_compatibility_is_an_explicit_constraint_consumed_by_settle`,
`parent_default_negatives_add_nothing_and_missing_identity_is_refused_by_name`,
the existing split and woven partition-default pins, and the live
`a_function_rebuilt_under_partition_defaults_keeps_each_partitions_own` and
`a_partitions_default_taken_back_resolves_under_its_parents_schema` on the
pinned PostgreSQL 16 and 18 fixtures.

*Superseded by [DEC-3406.6](#dec-3406-6) (#3406): the frozen dd84f894 restoration pass and the Lexical compatibility chain over restored peers are deleted. Each restoration follows the parent's final SET, and restorations of two partitions keep their base order: `[Ra, Rb, P]` becomes `[P, Ra, Rb]`. The restoration tests assert their own counts, orders and refusals.*


<a id="dec-2101-1"></a>

**DEC-2101.1. Generated key-name replay follows a constraint trigger's
companions through their parent trigger and their partition's lifetime.**
Measured on PostgreSQL 16.15 and 18.6: a parent's constraint row and each
partition clone's row share the trigger's name, but the clone has
`conparentid = 0`; its `tgparentid` identifies the parent trigger instead.
Dropping the parent trigger removes every clone constraint. Creating or
attaching a partition creates another companion under the parent's trigger
name; detaching removes it. A clone holding `n_pkey` in its partition's
schema makes an unnamed key choose `n_pkey1`; after the parent drop it
chooses `n_pkey`. The parent may be in a different schema. A trigger rename leaves existing
companions under their old names; a partition created afterwards receives
the new trigger name.

The catalog holder retains both its actual constraint name and its parent
trigger identity. Replay frees a clone with that parent, while table
renames move its owner and the parent's address independently. Baseline
modules and the shared partition relation seed the clone producers. Connected
plans also seed them from catalog constraint row triggers on partitioned
tables, including unmanaged triggers under `ignore` or `warn`; declared
definitions win for the same parent and trigger. The existing holder read
includes producers by their current trigger name's wanted prefix in any
schema, even when a rename left their companion under an unrelated name.
Offline plans retain only the declared baseline. Module creation or
alteration, partition creation and attach add companions only
where they stand at that position. Drop and detach remove them. Ordinary
triggers create no companion. These are schema-wide key candidates, not
the table-local slots of DEC-2100.1; no ordering pass or change kind is added.

Tests: `constraint_trigger_clone_holders_follow_their_parent_and_partition_lifetimes`
covers drops, rebuilds, creates, attaches, detaches, parent renames and
ordinary/unrelated-trigger controls. The connected live
`constraint_trigger_clones_predict_the_key_name_after_a_drop_or_attach`
refuses a regclass reference to the actual later index, then applies after
the reference is removed and verifies its name on both servers.
`catalog_constraint_trigger_producers_follow_partition_and_parent_changes`
pins catalog seeding, declared precedence and parent/partition lifetimes.
`unmanaged_constraint_trigger_clones_predict_the_later_key_name_on_both_servers`
covers unmanaged, renamed producers across schemas for both attach and create,
with an ordinary-trigger control, on both servers (#2276).

<a id="dec-2102-1"></a>

**DEC-2102.1. An attach's trigger probe reserves the names of parent row
triggers the plan creates after the attach.** Measured on PostgreSQL 16.15
and 18.6: a table with its own row trigger `x` can attach to a parent with
no `x`; a later parent row-trigger creation fails because the partition
already holds `x`. A parent statement trigger `x` succeeds and creates no
clone. Dropping an old parent row trigger before the attach does not make
the name available to its replacement's clone.

The probe unions the surviving catalog parent row-trigger names with
`CreateModule` and `AlterModule` names after this attach, using
`clones_to_partitions` to distinguish row triggers. The table's own triggers
dropped before the attach remain excluded. Range, list, hash and DEFAULT
attaches use the same probe. Planned names appear in its description so a
refusal identifies the future collision before the first statement.

Tests: `an_attach_counts_future_parent_row_triggers_but_not_statement_triggers`
pins creation, alteration, statement and unrelated-parent cases. The live
`an_attach_refuses_unmanaged_names_of_planned_parent_row_triggers` covers
new and rebuilt parents on both servers, verifies an earlier marker table
was never created, and applies the statement-trigger controls.

<a id="dec-2107-1"></a>

**DEC-2107.1. A trigger rebuild reads attachments on its own companion
constraint as well as on its clones.** Measured on PostgreSQL 16.15 and
18.6: `COMMENT ON CONSTRAINT` addresses the trigger's `tgconstraint` row;
dropping the trigger removes that row and its comment, on an ordinary
table and on a partitioned parent. The parent's drop also removes a clone's
constraint comment. Neither trigger nor routine recreation restores it.

After resolving the trigger once, the rebuild check reads `tgconstraint`
by that oid and passes a nonzero companion to the existing address-based
attachment reader. Its comments and security labels are carried state
that refuses the rebuild by name, including a rebuild induced by the
routine it executes. Zero means an ordinary trigger has no companion;
a missing or unreadable catalog row is an error, not empty carried state.

Tests: `a_routine_rebuild_refuses_its_constraint_triggers_own_comment`
refuses both table forms on both servers and applies after removing the
comment. `a_trigger_rebuild_reads_its_own_constraint_attachments` checks
the direct rebuild reader with a comment and a security label, and with
bare constraint and ordinary triggers as negative controls.

<a id="dec-1959-5"></a>

**DEC-1959.5. Execution authority belongs to a completed canonical ordering
route, with immutable planning results and a separate saved-artifact admission.**
Part of #1959, S7 PR5a–5c. The maintainer chose compiler enforcement on
2026-10-19, with no grep fallback and with the release verifier still off.
`PlanningPlan` is an immutable, non-executable intermediate result. A
settlement, expansion or differ result is not permission to emit or apply SQL.
`propose` starts fresh logical PlanningPlan input without execution authority;
an external copy must still complete the canonical route. Raw ChangeSet
settlement belongs inside `pbps-diff::order`. Public planning
stages consume the owned intermediate and facts, constraints or typed rewrites;
only a completed canonical route may mint `OrderedPlan`. Its payload, source
mapping and proof must stay together. No mutable accessor, public downgrade,
raw conversion, deserialization or unchecked fixture factory grants authority.
Fixtures use a test-only singleton or complete production entry points.
The singleton certificate factory exists only under `cfg(test)` or the non-default
`test-fixtures` feature enabled by engine and CLI dev-dependencies, never in ordinary
CLI or release builds.

Read-only access and a private certificate constructor are insufficient on
their own. The reproduced external-consumer counterexample first ordered
`a -> b` and `b -> c` with the required second-before-first edge, cloned the
read-only payload, reversed it outside order, then passed that copy through a
public empty schedule. The former API minted a fresh OrderedPlan without the
original edge, and real PostgreSQL lowering accepted the wrong rename order.
This was a compiler/API demonstration; its SQL was not executed. The
`OrderedPlan` compile-fail counterexample pins external reorder plus empty
settle failing to reach `PlanView`. Intermediate planning must not implement
that trait. Carrying every earlier constraint forward is not the remedy:
current stages deliberately settle separately, and constraint unions can
change bytes or invent cycles. Preserve every stage, its refusal timing and
its existing ranks and Sink tie-break. Compatibility chains exist only for
byte-identical output, as in DEC-1959.1, DEC-1959.3 and DEC-1959.4.

A loaded SavedPlan is the untrusted wire DTO, not evidence that ordering ran.
Checked admission constructs `AdmittedPlan`, never OrderedPlan. OrderedPlan,
metadata-bound SealedPlan and AdmittedPlan implement diff's sealed PlanView;
caller-defined views do not. Admission
trusts the reviewed, checksum-pinned wire order as-is under SPEC's saved-plan
contract, without reordering or enabling the release verifier. Version,
checksum, origin, identity, analysis, risk and mode checks retain their existing
order and refusal priority. Newly saved artifacts bind metadata to the exact
completed OrderedPlan. Wire fields, defaults, version, serialization order,
checksum bytes and resolver fingerprints do not change.
Admission computes the artifact checksum and checks the approved checksum,
origin and dialect itself after the version refusal and before payload validation.
Execution mode is bound to the certified input, checked when sealing metadata,
and read by lowering rather than supplied by its caller.
OrderedPlan, AdmittedPlan and SealedPlan carry the concrete planning or checking
dialect's invariant type brand through PlanView and PlanDialect, so real engines
cannot lower another engine's certificate and sealing cannot relabel its dialect.
Canonical continuations likewise implement the sealed route-state/dialect pair
only for their original engine. Re-scheduling, including the semantic fixture
adapter, cannot assign a new brand. Zero-SQL scope additions retain that brand
in a non-executable Continuing state until the shared stages finish again;
an empty scope list cannot erase it to an engine-free differ result. Scratch
preparation also requires the input's original engine. These are type checks,
not new ordering stages, constraints or runtime refusals.
Lowering an OrderedPlan uses its retained logical origins and operation IDs;
a newly SealedPlan delegates to that same ordered collection. Admission is the
saved-artifact exception: DEC-1958.3 omits origins from serialized changes, so
AdmittedPlan treats each reviewed wire step as a logical input with wire-local
IDs. It never guesses lost planning provenance from subjects, UIDs or optional
in-memory annotations. These IDs need not equal the original planning IDs;
SQL, saved-plan bytes, checksums and versions remain unchanged.
RLS policy setup and catalog-owner releases use the same immutable planning
boundary: order owns their final settlement, generated-table and name-slot
constraints, and creation-risk write-back, while callers supply catalog facts.
The create-only RLS validator is shared by saved admission and test
observations; the frozen master RLS settlement pins operations, SQL, checksums and
refusals without enabling a raw production write-back.
The canonical deployment route consumes policy-dependent facts at that same
final RLS stage before granting execution authority. Pure policy facts and
owner-release selection live in order beside module facts; PostgreSQL retains
the catalog reads and re-exports their shared value types. The original
policy-owner teardown, paired routine drop/create and combined release graph
keep their existing order and refusal priority, without a new stage or crate edge.
Apply's policy/module dependency guards require PlanView after saved admission;
fresh policy facts only validate the approved order and cannot reschedule it.
Planning uses the same read-only release validator on its immutable intermediate.
Adverse catalog-guard fixtures remain non-executable PlanningPlan snapshots:
a cfg(test) observation seam runs the shared fact checks and returns no execution
authority. Admitting or completing those partial snapshots would require adding
routine execution decisions and change the SQL sequence the fixture measures.
Their emission observations still use the real singleton producer.

PlanDialect's associated plan input avoids a dependency cycle: concrete engines
bind it to the sealed diff view, while pure semantic consumers remain generic.
The sole new production crate edge is a normal `pbps-mssql -> pbps-diff` dependency,
matching PostgreSQL. Database transport and administrative SQL retain their
existing responsibilities. Lowering retains immutable operation groups; emit,
render, writer and execution entry points require the certified input rather
than replaceable raw changes or statements.

The scratch route retains source-mapped, SQL-free blueprint parts until its
canonical constraint settlement finishes. Private emitter probes preserve
emission-refusal timing and grant no executable collection. Only the completed
blueprint is lowered. DEC-2465.1 extends PostgreSQL scratch execution: order
issues a PG-branded trial program, enforcing every hard prerequisite while
allowing whole immutable groups to overtake guesses inside the authorized
range. Consumers cannot submit a permutation or recertify copied statements.
Committed observations record actual success order separately from blueprint
coordinates. SQL Server and deployment retain their certified sequence.
Compiler-negative doctests run explicitly because `--all-targets` omits them.

The implementation is delivered as three stacked PRs. PR5a owns immutable
producer results, source/proof write-backs and existing normalization, with
raw consumer APIs explicitly transitional. PR5b moves scratch's blueprint
before lowering and migrates engine inputs and emission fixtures. PR5c gates
artifact, apply, explain, bootstrap and rehearsal consumers and removes the
transitional raw entries. Only the completed final head establishes compiler
enforcement. Snapshot adapters in cfg(test) feed the real logical input and
stage APIs and return only raw observations for byte oracles; they cannot
construct execution authority. The fixture feature remains off in shipping builds.


PR5b gives scratch its own complete canonical route without exposing a generic
schedule-to-certificate finalizer. The engine supplies an opaque associated
blueprint input. Order retains original part slots and operation IDs, applies
function/phase compatibility, then generated constraints, with no union. Its
ScratchPlan is branded by that engine, is immutable, and does not implement
the general PlanView. A caller-defined engine therefore cannot use its result
as PostgreSQL's scratch input or as a general OrderedPlan. PostgreSQL's
blueprint metadata has no SQL field; the old Step SQL snapshot exists only
under cfg(test). Engine-generated names and created identities remain live
metadata observations, without permuting operations or replacing SQL.

Lowering returns an immutable LoweredPlan branded by the actual emitter, not
only by a shared PlanView input type. Otherwise a caller-defined emitter using
that same input type could manufacture another engine's executable collection.
Construction requires a concrete emitter; a trait object cannot erase that
brand. Runtime engine routing must retain concrete engine variants.
Operation groups retain source IDs and origins, including zero-statement
operations. Only the associated input can reach lower/lower_all and script
rendering. Scratch executes these immutable groups directly. Planning-time
intermediate-name probes return only metadata at their previous refusal point.
PR5b retained raw emit/render entries as explicitly named compatibility
entries for PR5c; obsolete raw scratch and raw lowering entries were removed.
Frozen reference code stays cfg(test) only. PG and MSSQL emission fixtures compare
all Statement fields, both modes, SQL rendering, deterministic artifact bytes
and checksums through real singleton routes; the non-default singleton
fixture feature remains restricted to dev-dependencies.

The completed canonical intermediate also retains the invariant planner type.
Its final constructor binds that same concrete dialect; selecting a different
engine there must not relabel an already completed route. Semantic observations
carry an erased brand that neither real emitter accepts. PR5c removes its transitional CLI adapter with its consumers.

PR5c completes the boundary. `DiffPlan` retains the successful differ's
sort/rename provenance, while a raw `propose` stays non-executable after
empty settlement or the complete shared stage sequence. Only the complete
resolver/declaration/catalog routes produce the canonical continuation type
that order can finish as OrderedPlan. Public annotations, spelling/slot
write-backs and existing connected settlements apply inside order and keep
that provenance; arbitrary logical additions restart an unqualified draft.
Only the two existing zero-SQL scope transitions may retain producer input
provenance at their old tail position. This adds no ordering pass or release
verifier. Every existing component pin and the full shared route compare the
relocated policy with its frozen cfg(test) CLI reference, including refusals,
counts, complete operations, SQL and fixed-metadata artifact fingerprints.

Resolver completion stores the original expansion identities. Subsequent
settlements and slot applications permute those identities with their payload;
final publication keeps its run-bound recheck, equal-change ordinal remap,
evidence projection and fingerprint checks. Later restorations reserve the
existing part numbers, and scope tails take unused source numbers after
already allocated rebindings; neither can alias an original operation ID.
Only that final order's sources, proof and payload reach lowering. No
constraints are unioned.

New artifact sealing requires OrderedPlan and rejects metadata containing any
changed operation, strategy, risk or finding. Loaded artifacts enter the
separate checked AdmittedPlan at the original validation location. Admission
owns apply's version/checksum/origin/dialect refusals in that order, followed
by payload validation; the consumer does not repeat them. Request-mode,
resume and risk gates retain their following positions. Its reviewed order
is trusted as-is. The model DTO's hash is named `wire_fingerprint`, solely for unchecked
wire/attempt identity; the sealed ArtifactView owns executable checksums and
writing. The digest algorithm, domain, fields/default omissions, pretty JSON,
trailing LF, saved version and all checksum bytes stay unchanged. Error
Display/source chains and refusal priorities are pinned by the old validator.

CLI keeps actual PostgreSQL and SQL Server variants through lowering, rather
than erasing their emitter brand behind a borrowed trait object. Its opaque
LoweredPlan retains the engine and immutable groups through script rendering,
bootstrap/rehearsal and transactional, staged and resume execution. No raw
statement vector, draft, deserialized DTO or caller-defined emitter constructs
that collection. Transitional emit/render entries are removed; only private
metadata probes and frozen test references accept raw observation data.
Fixtures use genuine production producers, checked wire admission, or the real
singleton route for individual emitter observations. There is no shipping
fixture feature or unchecked execution factory. CI's explicit model, diff,
dialect, PG, MSSQL and CLI doctests include the compiler-negative fixtures.

Explain remains a descriptive wire review, including for previews that
execution admission must refuse. It retains its original version, dialect
selection and payload-validation order. Engines answer statement-count
metadata through their private emitters with the artifact's mode; no SQL or
lowered collection escapes that observation. The reported wire fingerprint
is review identity, not an execution capability. This keeps preview counts,
refusals and report bytes unchanged without weakening admission.

Bootstrap's fixed type/trusted-role script guard is prepared alongside a
certified lowered plan and retains its engine brand. The prepared script has
no raw SQL constructor and cannot become an executable plan. Guard generation
stays before the execution connection and lock, while rendering still waits
for the target zone; the guard, session pins and DDL keep their existing bytes. Per-statement
bootstrap prerequisite checks select a position from the certified collection,
never an arbitrary statement slice (DEC-2181.1, DEC-2181.2).

*Superseded by [DEC-3406.6](#dec-3406-6) (#3406): the frozen CLI schedule and pass references, the frozen RLS settlement, the frozen script renderer and the old saved-plan validator are deleted; test builds call the production functions and no fixture compares with an old copy. No compatibility chain remains: DEC-1959.1's layers, DEC-1959.3's free chain and DEC-1959.4's restoration chain are gone.*


<a id="dec-2126-1"></a>

**DEC-2126.1. A staged attach keeps the ordinary ATTACH when its table already
holds the temporary CHECK's exact name.** The declaration prefix check cannot
see a live primary key, unique constraint or foreign key that the attach
adopts as its parent's clone: the desired partition does not declare it.

Measured on PostgreSQL 16.15 and 18.6, `ADD CONSTRAINT x CHECK (...) NOT VALID`
fails with SQLSTATE `42710` when the same table holds a primary key, unique,
foreign key, CHECK or exclusion constraint named `x`. An ordinary index named
`x` on that table does not block it. Neither does another table's primary key,
unique, foreign key or CHECK named `x`, nor a table, index or sequence named
`x` in the same schema. The CHECK claims only the table's constraint namespace;
an index-backed constraint's additional relation name does not widen it.

The staged planning read therefore collects every constraint name on each
attaching table, without a `contype` filter or a schema relation-name read.
The names travel by table uid beside the dialect's existing planning facts,
using the current catalog name even when declarations rename the table.
Dialect selection still follows the project configuration; this read adds no
server-version capability. The read retains the selected concrete engine type
through certified planning; emission needs only the saved key.
The differ omits the optional `AttachPartition::key` scan proof only when
`scan_check_name(uid)` is held. An empty key already emits the ordinary ATTACH;
the saved plan therefore pins that choice for explain, apply and resume,
without a new format version, change kind, sort class or ordering pass.
Re-derivations consume the same observed names. A different name, an occupied
name on another table, and a relation-only occupant retain the four steps.
Offline `plan --staged` still refuses without `--db` or `--env`: there is no
offline staged artifact whose optimization needs a catalog guess.

The scratch-name sweep found detach's `pbps_t<k>_<n>` names, which already
probe both constraint and relation namespaces and choose a free name inside
the detach batch (DEC-1565.1). Concurrent index builds use the declared index
name and preserve pre-existing indexes during recovery; they introduce no
other scratch index name. No additional fixed PostgreSQL scratch constraint
or index name needs this fallback. A same-named CHECK cannot survive baseline's
cleanup as a user's declared constraint, and exclusion constraints are outside
the readable model; their namespace behavior is covered by the measurements.

Tests: `an_occupied_attach_check_name_keeps_the_single_statement` checks the
exact name and identity, different names and prefixes, and certified singleton
emission by a fresh dialect after the choice is sealed. The live
`a_staged_attach_uses_a_plain_attach_only_for_its_own_occupied_constraint_name`
runs on both servers: adoptable primary, unique and foreign keys keep the
plain ATTACH and their constraint, a different name retains four steps, and
same-schema relation names, another table's constraint and a same-table index
retain four steps. Every case applies, preserves its row, verifies and leaves
an empty next plan. Removing the occupied-name decision must fail both tests.

<a id="dec-1173-2"></a>

**DEC-1173.2. Standing policy differences are drop/create pairs, with teardown
before modules and setup before flags in the existing shared schedule.**
Part of #1173, PR B. Compare policy maps only for retained table UIDs. A new
name produces `CreatePolicy { origin: Standing }`; a removed name produces
`DropPolicy`; any unequal definition at the same name produces both, carrying
the complete old and new definitions. There is no `AlterPolicy` or predicate
analysis. Unchanged adopted policies are no-ops. A dropped owner needs no
policy drop, and a new or replacement UID keeps the Created path. Policy
drops use the base table name before its rename; installs and flags use the
final name. DEC-1173.1's existing risk calculation pairs replacements by table
UID and policy name, including in partial differ reports, so both halves
carry `revoke` and `row-security`, even for mode flips or latent policies.

A flag difference produces one `SetRowSecurity { origin: Standing }` with
both independent before/after bits. No flag change is inferred from policy
presence, and a forced-but-disabled table remains representable.

No sort class is added. `DropPolicy` is class 0 with dependency rank
`-drop_rank.len() - 1`, strictly before every module-drop rank even for deep
module chains. `CreatePolicy` remains (14, 2), flags (14, 3). The shared
`order::row_security::edges`, consumed by the CLI schedule and resolver graph,
places policy drops before module drops, column drops and retypes, including
in drop-only plans. Structural/table changes and module creates/alters and
`PublicExecution` precede policy installs and flags; policy drops are also
setup suppliers. Thus a replacement's drop precedes its create, and all
policy drops/creates precede flags. Row writes, including deletes, finish
before flags change so their guards see the earlier flags. These conservative
phase edges infer no bindings from expression text and add no reorder pass.
Policy installs with different names on one table and flag changes on
separate tables commute.

The differ's `RowSecurityPlanningPending` refusal is removed. The PostgreSQL
emission refusal for standing policy/flag operations remains after the
approval gate until PR C, as do the existing connected dependent guards and
RLS/data/partition restrictions. This slice changes no saved-plan field or
admission contract: plan 47, state 29 and schema set 53 remain unchanged.

Pinned by the standing transition/flag matrices, rename and reused-name UID
controls, dropped/replaced-owner and partial-risk cases, the deep module-drop
chain, reversed-input settlement through both shared entry points, the
independence controls, and Created/Standing fixtures in the ordering audit.

<a id="dec-1959-6"></a>

**DEC-1959.6. A new engine supplies facts, effects and lowering metadata to
the existing compiler; closure measures report its remaining limits.** The
ordering contract in ORDERING and ARCHITECTURE requires operation-local
`Dialect::engine_effects`, namespace slots and catalog-backed equality, observed
ownership/binding/dependency facts, emitter-owned transaction/batch and
intermediate-name metadata, indivisible statement groups, and typed
engine-specific expansions. Engines do not add reorder passes or infer
execution metadata by parsing emitted SQL. Only order changes operations;
the certified engine brand and the saved-artifact admission exception remain
as in DEC-1959.5. The shared
[`pbps_dialect::slots::slots`](../../crates/pbps-dialect/src/slots.rs#L366)
mapper consumes the engine's `Dialect::shares_namespace_with_tables`,
`Dialect::indexes_share_namespace_with_tables`,
`Dialect::constraints_share_namespace_with_tables` and `Dialect::overloads`
hooks.

Ordinary transactional plans refuse non-transactional statements
([`reject_non_transactional`](../../crates/pbps-cli/src/deploy.rs#L9907)).
A staged plan is exactly one logical change
([planning limit](../../crates/pbps-cli/src/deploy.rs#L7600)); its lowered
statements run in order, each committed, with the existing checkpoint and
resume semantics ([staged executor](../../crates/pbps-cli/src/deploy.rs#L8908),
ADR-0003). A new engine whose single change lowers to several non-transactional
statements uses this staged route and must make each statement resumable or
idempotent under that protocol. Several logical changes needing
non-transactional execution remain refused pending a separate multi-transaction
design. A batch boundary is not a commit boundary.

The pipeline description does not combine settlements or remove scoped
compatibility predicates/search. Their existing ordering, refusal points and
byte-preserving constraints remain. The release verifier is not enabled.
The S7 closure report distinguishes declared-effect tests from live evidence,
including effects the current scenarios cannot show. It repeats the original
S1b-iii mutations and compares the corrected benchmark's stage boundaries;
the partial differ, old resolver and current settle are named separately.
Update-site counts are bounded audited scenarios, not a claim that every
future kind needs only effects. Host-dependent measurements and issue states
belong to the closure evidence rather than durable architectural rules.

<a id="dec-2174-1"></a>

**DEC-2174.1. A released required input's drop delays its insert and the
insert's effect consumers in the existing release settlement.** #2086 states
that an insert omitting a baseline NOT NULL input with nothing to fill it
requires that input's NOT NULL to be absent. The former DEC-1956.3 Keep
refused a valid plan when the drop waited for a later generated-expression
release. The missing piece was the insert's consumers, not a new ordering
policy: a child row referencing it, a later row of the same table, and keys
that read its rows must stay after it.

The CLI retains catalog/lexical release observations and trigger timing.
Order builds operations and the effect graph from the real before/after
schemas and identities. The affected inserts seed a transitive consumer
closure; incoming prerequisites constrain that closure too. Its edges,
through `Schedule::of_graph`, join this settlement's own release constraints.
The required-insert Keep becomes a drop-to-insert edge. Unrelated graph
edges and other Keeps remain at their existing stages. This neither unions
prior proofs nor adds a pass, rank, tie-break or release verifier. Typed
settlement keeps original sources, origins and the engine brand together.
Nullable/defaulted inputs and the existing trigger-aware exceptions retain
their order; retype/name-taker refusals are unchanged. The debug observer records
potential crossing consumers as connected until the existing catalog release
settlement, including trigger cases whose portable requirement is unknown;
Final replay still checks every edge. This prevents the earlier
observer from refusing the intermediate key order the release stage repairs.

The PostgreSQL 18 flow proves the exact SET EXPRESSION release, applied rows,
consumer order and an empty replan. PostgreSQL 16 cannot SET EXPRESSION:
its supported sibling drops the generated reader and old input, applies the
rows and replans empty. The existing pre-17 expression-change refusal stays;
the sibling is not evidence that the newer SQL works on 16. Unit pins cover
child rows, later same-table rows, keys and retained provenance.

*Amended for disappearing defaults by [DEC-2291.1](#dec-2291-1).*


<a id="dec-2296-1"></a>

**DEC-2296.1. Recursive effects name membership at the operation, not the
union of the endpoint children.** The contract adds symbolic property/version
transitions, membership incarnations and ownership transfers without enabling
a guarded consumer. Operation-local engine effects supply recursion policy;
order compiles admissible version cuts into the existing settlement's edges.
A non-convex domain or disjunction remains a named unresolved obligation,
with the remedy to change the columns and the partitions in separate plans.
Sink, existing stages and proof boundaries stay unchanged. Only explicit
symbolic unmet obligations enter settlement; ordinary `Graph::unmet` facts
stay observational `unprovided` findings under DEC-1954.6 and DEC-1956.3.
This distinction applies to mixed graphs too; a symbolic clause does not
promote unrelated ordinary requirements into new refusals.
Projection and strict Final replay resolve actual membership in the given
sequence; neither trusts a predicted child set or retries another ordering.
Pending state is descriptive and cannot authorize emission. Saved fields,
SQL/checksum bytes and the release-verifier policy do not change.

Clause order within an indivisible operation is part of the declaration.
A required boundary inside that operation must agree with its clause sequence;
an unsatisfied self-boundary is an obligation, not a discarded edge.
Restorations qualify changed ownership only through their matching parent,
child and property transfer. An uncovered target remains unavailable in both
compilation and replay. A cycle gets the separate-plans remedy only from
symbolic edges inside the reported component, not another graph component.
Qualification checks the combined declared membership links for new nesting
or cycles and checks transfer targets after removing the complete source set;
source swaps are atomic, while occupied untouched targets are obligations.
Recursive targets need known aliases, values and physical lifetimes, including
members with no move. Each changing membership must declare coverage of the
recursive properties it carries. Overlapping recursive chains, transfers or
restorations that overwrite a versioned input without a shared version chain
remain named obligations; matching endpoint text cannot supply that chain.
Test-only generated contracts enumerate every permitted topological order
against independent replay, including supported and unqualified declarations.
Restorations are grouped by physical `(child, property)` cell, including
clauses with different parent keys. The existing declared write/write order
(operation identity, then clause) chains that cell's restorations; matching
keys never imply that distinct cells share a dependency. The last restoration
names its final value and event version. A reaching recursive suffix must
precede that terminal event, even when it preserves the value. Parent-only
writes and writes after detach cannot reach the cell and impose no such edge.
Intermediate restorations may precede later value writes, while retaining
the existing physical-incarnation boundary across creation/retirement.
Non-convex restoration cuts remain named obligations. Move cuts must agree on
the complete physical endpoint, including event version and origin; several
value-compatible endpoints do not authorize choosing a preferred event and
remain a named obligation with the separate-plans remedy.
Test-only determinism checks compare complete final states for every permitted
order and independently check recursive, transfer and terminal restoration
goals. They retain event versions, origins, bindings, ownership and membership.
The corpus varies logical keys independently of physical aliases for recursive
writes, transfers and restorations. Necessity checks require replay failure
witnesses or a checked named certificate: another dependency path, same-cell
write/write order, an intermediate restoration's physical incarnation, or the
terminal restoration's value/event goal. The last certificate independently
checks that reversing the edge loses that declared goal; concrete projection
alone does not check a stationary restoration's terminal event.

Before this contract was written, native SQL measurements on PostgreSQL
16.15 and 18.6 exercised 44 fixtures: 300 two-order pairs, 600 executions,
each in a rolled-back transaction, with no setup/recording errors. Of these,
306 executions accepted, 150 refused with SQLSTATE, and 144 accepted but
produced different catalog/row/default outcomes from the reverse order.
These are native observations, not successful pbps apply evidence.

Add/drop/rename/type changes require the attach candidate's matching shape;
wrong columns/type refuse 42804, wrong collation 42P21. A detach freezes the
columns, defaults and parts present at its position. Parent SET/DROP DEFAULT
overwrites attached own values: with parent 1 -> 7 and candidate own 9,
SET then ATTACH leaves 9, ATTACH then SET leaves 7. Explicit own restorations
may therefore be required in either order; redundant metadata-only ALTERs
are accepted. Validator failures 22003, 23502, 23505, 23514 and 23503 depend
on which rows are still in the tree; endpoint schemas do not establish row
validity. A detached default can retain a sequence dependency (2BP01).
Partition-key 42P16 and version-dependent identity/readback restrictions
(42P16, 55000, 42601) remain capability refusals. Local NOT NULL retention
also differs by engine version. Equal definition text does not erase bindings,
local ownership, clone lineage or release/restoration event identities.

The [complete pair matrix](../measurements/partition-moves-2296.md) records
all profiles and pins the retained raw artifact hashes. Synthetic contract
tests encode their semantic facts
and do not claim to reproduce engine SQLSTATEs. Contract tests enumerate
small orders only in tests and compare graph permission with concrete replay.
The contract PR removes no schema-diff guard. The column and later part PRs
must add live readback for every measured silent-difference case in scope,
not a sample. They must explain that the first parent ALTER holds the tree's
ACCESS EXCLUSIVE lock until commit and the attach scan runs inside that
window; splitting manually remains the user's choice. Remaining refusals,
including conflicting cuts and capabilities, must name the separate-plans
remedy. A generic cycle message alone does not discharge that requirement.

<a id="dec-2296-2"></a>

**DEC-2296.2. Column meetings read a parent's property at the transfer
boundary; engine merges are portable data.** PostgreSQL column meetings and
parent-address moves now use the active producers and canonical schedule
(DEC-2296.12). `Merge` contains
engine-supplied rows over complete normalized parent and candidate values,
including bindings and ownership. Its result is a value/ownership fact, not
SQL, a callback or executable authority. Missing, overlapping or unread rules
are named obligations rather than an identity transfer or a guessed order.
A transfer reads its parent's property version at ATTACH. The existing cut
compiler evaluates the merge at every declared version cut against the child
goal: a unique admitted side creates its boundary edge, both sides create no
preference edge, and neither creates the named separate-plans obligation.
Independent replay applies the same merge at the actual ATTACH position.
A standalone source's explicit parent-only, retained-lifetime property chain
ends where ATTACH consumes its managed owner. Its terminal event precedes
ATTACH and supplies the candidate read; the transfer's surviving endpoint
then replaces the consumed source's pre-boundary goal. This joins declared
versions, never equal text or a guessed parent cut.

Pending boundary comparisons travel with immutable PlanningPlan values
through settlement, expansion, state conversion and planning append. Concrete
replay discharges them against the current changes and retained event/origin
identities. Reordering, rewriting or respelling makes that receipt stale;
canonical completion refuses it in every build. Findings/risks alone do not
change the contract. No receipt or pending comparison is serialized.

PostgreSQL supplies the mapping in `engine_effects`. Native measurements on
PG18 show that a stronger local NOT NULL survives attachment to a nullable
parent, while attachment to a NOT NULL parent merges it into inherited
ownership. SET NOT NULL after attachment retains the existing local flag;
SET before attachment clears it at attachment. An explicit own SET after
both makes the flag local again. PG16 uses its measured effective/stronger
column policy separately; no PG18 constraint-locality fact is inferred from
PG16's absence of NOT NULL rows in `pg_constraint`. The model knows no engine
version or PostgreSQL recursion policy. General merges can also represent
other measured parent-dependent property/binding transfers; each production
mapping must name its evidence. Uncovered PART and engine capabilities retain
their high-level refusals; the column/address activation is DEC-2296.12.

The maintainer approved the column/part evidence boundary on 2026-10-24:
the checked manifest accounts for all 72 measured D pair profiles (144
executions). Enabled column profiles receive product plan/apply/readback,
verify and empty replan on applicable PG16/PG18 endpoints. Capability-refused
profiles and all 32 part profiles receive native two-order readback plus named
product-refusal/no-mutation checks now; their product acceptance remains owed
by the PART PR. Tests may not silently omit or relabel a measured profile.
Explicit own-value restorations may be redundant metadata-only ALTERs.

A combined plan reports that the first parent ALTER holds the parent tree's
ACCESS EXCLUSIVE lock until commit and that the attach validation scan runs
inside this longer window. Splitting the column and partition changes into
separate plans remains the user's choice. Remaining capability, ambiguous-cut
and conflicting-boundary refusals retain that remedy. This adds no ordering
pass, rank, tie-break, settlement, proof union, saved field or wire version;
ordinary unprovided requirements remain observational (DEC-1954.6).

<a id="dec-2291-1"></a>

**DEC-2291.1. A delayed generated-input drop carries omitted-default inserts
through the existing effect closure.** The required-input-only selection missed
Absent(Default), so debug Final replay refused an engine-valid order.
Frees(Default) edges seed those inserts and their consumers; the catalog's
trigger-sensitive selection stays unchanged. A baseline-default reader still
precedes removal, and nullable inputs without defaults retain their order.
Effects and the verifier are unchanged. PG16 retains its SET EXPRESSION refusal;
its supported SQL control drops and re-adds the generated column.

<a id="dec-2298-9"></a>

**DEC-2298.9. Explicit input reads bind shared slots and incarnation value lifetimes.**
An intermediate input requires its object UID to hold its spelled address at
that operation. The shared Names description carries these reads beside
claims and releases: a read follows its holder's claim and precedes its
release. Slot replay checks the actual holder before each operation; a
release encountered first cannot invent a baseline holder. Source, temporary
and backup inputs use this one rule. Ordinary inputs retain reads_before's
origin comparison, with no origin splitting, extra pass, rank or tie-break.

Removing an incarnation ends its values. An Is(Base) or bound-current reader
precedes its value remover; only a reader of a later incarnation waits for
that remover. The rule covers both tree and column inputs. Independent replay
tracks live values and rejects a read after their lifetime ends. Agreement
checks enumerate every small ordering around the address and value boundaries.
Ordinary operation, SQL, checksum and order oracles remain unchanged. This
contract grants no rebuild lowering, certification, admission or execution.

<a id="dec-2298-10"></a>

**DEC-2298.10. Proven engine storage has no independently reusable part slots.**
Nodes whose complete typed ownership chain includes Storage and ends at a
source container table remain in the dependency closure with every direct
edge. They are excluded from the shared independently reusable part-slot
projection consumed by edges and replay. PostgreSQL allocates TOAST relation
and index names by OID in its reserved pg_toast namespace; they do not compete
with declared names, and replacement creation supplies its own storage.
Storage confers no early allocator release and needs no explicit restoration.
Classification uses only the validated typed chain. Incomplete, unreadable
or unproved chains and non-storage owners that are not TableParts retain
their named refusals. This grants no rebuild execution authority.

<a id="dec-2298-11"></a>

**DEC-2298.11. A rebuild copy enforces its approved cap atomically.** The private
PostgreSQL copy uses explicit typed projections and checks ROW_COUNT in the
same DO statement. Exceeding max_rows raises P0001 and rolls back, rather than
silently copying a prefix with LIMIT. This guard does not replace the later
pre-write count, locks and recertification; admission remains closed.

<a id="dec-2230-1"></a>

**DEC-2230.1. A detach's same-owner name exemption requires an exact
retained-clone fact.** Ownership alone includes sequences and non-clone
indexes the batch never renames. The existing unique clone match supplies
both moving-name releases and retained-name membership, from the same
catalog read; membership releases no slot. A retained own clone must stay
admitted: the PostgreSQL 16/18 rename-handover control keeps `a_key` and
`a_unique` while moving `a_index`. The existing per-detach apply block and
guards stay unchanged (DEC-1558.1). Pinned by
`a_detach_refuses_owned_non_clones_at_its_requested_clone_name` and
`a_detach_admits_its_exact_retained_clones_and_internal_exchanges`.

<a id="dec-2296-3"></a>

**DEC-2296.3. A child's physical column is a lineage query, and stored column
facts travel in the schedule's facts.** Which column of a partition carries a
parent's column is a question about two snapshots. `operation::Lineage` answers
it by UID for every family that gains or loses a member: the child's role at
each end, the parent's name for each column at each end, the physical column
(a member's inherited slot, or a standalone's own recorded column found under
the name the parent gives it at either end), and the reverse claim, which two
parent columns on one physical column void. It is the only constructor of
inherited column slots; facts, movements and projections read it and never
match names again. It describes both ends, prefers none, and orders nothing.
What the connected seam read of the baseline's stored columns (the DEFAULT text
and what it binds, a NOT NULL of its own) is a `MembershipCatalog` carried by
`schedule::Facts::with_membership_catalog`, read by `references` in the
dependency reader in the same call and transaction as the module dependents,
and only for a plan that moves a partition while changing its parent's
columns. It is not a field of the dialect or the engine. A default whose
references the facts cannot represent is unrepresented, never an empty
binding set. No guard, plan byte, saved field or wire version changes.

<a id="dec-2221-1"></a>

**DEC-2221.1. Connected schema-bound function calls use catalog name equality;
offline calls keep lexical matching.** (#2221.) Extend the existing final
object-name comparison with the actual operation payload's two-part calls,
baseline calls it releases, and managed function names from both snapshots.
This runs on module-only plans too, independently of computed-column reads.
It reuses the existing `COLLATE CATALOG_DEFAULT` comparison (DEC-1459.1)
and passes its `CatalogFacts` to engine effects and the existing dependency-release
scheduler before the final name walk and observer. The query now runs where
fewer than two candidates previously skipped it; no new metadata read or
privilege is needed. These remain text-derived requirements, not catalog
dependency edges.

A compared pair's equality or inequality overrides folding. Only an absent
comparison (offline, or a name outside `compared`) falls back to the existing
exact-first, unambiguous case fold. Query failures propagate, never an empty
answer; an empty `alike` with both names compared is a successful negative.
The shared callee matcher refines both `Final` and baseline `BeforeRewrite`
requirements; view matching remains lexical (#2143). No rank, wire format or
release verifier is added. The module-only SQL Server regression measures
accent, width and case sensitivity, the reversed verifier order and 3729.
<a id="dec-2389-1"></a>

**DEC-2389.1. PostgreSQL's scratch route orders its parts by constraints
alone; each rule that is not a dependency is named and measured.** The
resolver's scratch route split a new table itself and put each piece in one of
four phases (tables, keys, modules, expressions), chained the phases, and held
a table whose generation calls a function after that function. It is now the
route SQL Server takes (DEC-1503.1, DEC-1959.6): `Dialect::scratch_table_parts`
splits every new table into the parts the engine creates one at a time, and
one `Schedule` settles the constraints `generated::constraints_in` states over
them, each between the two operations it names, with the order the plan gives
as its tie-break. `Phase`, the function hold, `HeldTable` and `Engine::phase`
are gone, and a cycle is `Schedule`'s named refusal. SQL Server and the
ordinary route are byte for byte what they were.

What the table keeps with it is what holds no expression: its columns, key,
unique constraints and plain indexes (a relation each, so a name of the table's
step), and an identity on one of those. What holds an expression is a part of
its own: a foreign key, a default, a check, an index with a predicate or an
expression key, and a partition's own default. A table the engine cannot split
(a generation reading a later column or keyed by a suffix column, before
PostgreSQL 17) is one part, held by the function it calls and holding what
reads it, as before.

Rules the schedule states beyond what a text names, measured on PostgreSQL
16.15 and 18.6 (the answers are the same on both):

- **An index precedes the reader that names it** (#1042). `'app.ix'::regclass`
  in a view, a SQL function body or a default is `42P01` while the index is
  absent, and not an error in a PL/pgSQL body, which is not read until it runs.
  The names are those of an index that holds no expression, a unique
  constraint and a primary key, taken from the table's own step or a part.
  Kept as a rule because the reader names the index, not its table. In an
  engine whose indexes do not share the namespace of tables there is none.
- **A partition's own default follows its parent's, and its ancestors'.** The
  parent's `SET DEFAULT` after the partition's own replaces it (the partition
  shows the parent's default), and before it does not. Kept because the two
  defaults share no text.
- **An index that holds an expression or a predicate follows every module and
  every generated expression.** The engine needs only the routines it calls
  (`42883` without them; an unrelated module after it is no error). Kept
  because what the resolver judges, a module or a generated expression, counts
  the names made resolvable after it (`later_names`), and an index made after
  it is a name it could not have bound; the schedule alone would put the
  index before a module the plan places later.
- **A created type precedes every change whose text names it** (#2407,
  DEC-2407.1). The engine refuses a column, a routine or a domain over a type
  that does not exist (`42704`), and a type is needed by nothing a bootstrap
  makes, so a domain over an enum follows the enum and no type waits for a
  table. It was a `Types` phase before the phases went (#2407 merged first).

Rules of the phases that no constraint reproduces, each measured and dropped:

- *Every table before every module.* A module waits for the table it names
  (and a table row type it casts to), as it does for a function; one that
  names none keeps the plan's order. Compiled on both servers, none of
  the 1,200 compiles (600 generated schemas on each) succeeded before and fails
  now.
- *Foreign keys after the modules for a held table; keys before modules
  otherwise.* A key names only tables, so it follows the complete shape of the
  two it joins (`42P01`, `42830` and `42703` otherwise) and nothing else.
- *Every default and check after every module.* Each waits for the routine its
  text names; an unrelated module after it is no error.
- *Triggers last.* A trigger needs its function and its table; defaults,
  checks and indexes are no error before or after it.
- *A replica identity after the index it names* is kept, as it was: inline in
  the table's statements, or by the constraint between the index and the part.
- *The chain of peers within a phase* is the plan's order.

`later_names` is a check on what the engine bound, not a constraint, and does
not change; neither does the identity read back after a routine or a relation
compiles. What changes is the order it is asked about: a module can lose a
name of a module the plan places before it, a table's generated expression
the plain index of an earlier table (made with that table now), and any
module gains the names of the indexes that hold an expression. A module that
names a plain index of a held table by literal now compiles; it failed with
`42P01` (five of 1,200 compiles).

PostgreSQL does not give `generation_column_names`, so `wait_for` and
`Dialect::generation_column_key` are not reached and two quoted columns that
differ in case are never merged; a dialect that gives them owns that key.

Pinned by `a_reader_naming_an_index_follows_the_table_that_keeps_it`,
`an_index_that_holds_a_predicate_follows_every_module_and_generation`,
`a_partitions_own_default_follows_its_parents_when_the_parents_waits`,
`multiple_holds_and_their_readers_follow_their_functions_for_32_uid_seeds`,
and the live `scratch_rules_compile_on_both_servers` and
`held_tables_and_readers_compile_with_their_keys_on_both_servers`.


<a id="dec-2389-2"></a>

**DEC-2389.2. The scratch route orders a module by what the engine resolves
when it creates it.** Part of #2389, draft rounds 1 and 2. Splitting every new table
(DEC-2389.1) makes `generated::constraints_in` non-empty for every plan, so the
module dependencies it adds (a function moved past a held table must not pass a
module it calls) now reached plans that never had a generated column. They read
the whole definition, a PL/pgSQL body included, and two PL/pgSQL routines that
call each other by name closed a cycle between them that the engine does not
have: the declaration reconstructed before, and a table with a plain default
beside the two refused it.

Measured on PostgreSQL 16.15 and 18.6, which agree, with
`check_function_bodies = on` (pinned by the transaction framing). Created while
a routine, table or index the body names is absent: a PL/pgSQL body that calls,
performs, selects from or names by literal or `REINDEX`, and whose declared
variable has a default calling it. Refused with `42883`, `42P01` or `42704`
while it is absent: a `LANGUAGE sql` body (string, `BEGIN ATOMIC`, `RETURN`),
including a literal inside it (`'app.ix'::regclass`); a view; a trigger; and,
in any language, the header (a parameter default, `RETURNS`, `SUPPORT`). A
PL/pgSQL body does resolve what its `DECLARE` sections name (round 2): the type
of a variable (`r app.v%ROWTYPE`, `app.v`, `app.t.c%TYPE`, an array of it, a
`COLLATE`), in any block, and the parameter types of a cursor (`42704`,
`42P01`; `42601` on 16 for an absent `%TYPE`). Created while absent: a
variable's default, a cursor's query, an `ALIAS`, every statement. No other
language is created in the pinned images (`plperl` and the like are `42704`).

In scratch the text of a module that orders it is `Dialect::module_creation_text`
(the whole definition by default). PostgreSQL answers the definition with a
PL/pgSQL body reduced to the types its declarations name, and with a
`LANGUAGE sql` string body returned as code, so that the literals in it are the
text's literals and its OID-alias literals count. It is read by the module
dependencies, by the modules that read a table, the choice of a table to hold,
and the rule that an index precedes the reader naming it. Declared dependencies are unchanged. The ordinary route reads the
whole definition, as it did.

A cycle of routines resolved at creation (two `LANGUAGE sql` bodies calling
each other: neither is creatable in any order, measured) remains
`Schedule`'s named refusal, and its message no longer speaks of a generated
column only.

A sweep for the same shape found one edge the first commit missed: the index
rule did not see an OID-alias literal inside a `LANGUAGE sql` string body, whose
literal was one string to the scan, so the function could precede the table and
fail with `42P01` where the phases made it follow. It is read as code now.

Compared with the previous head on 600 generated schemas on each server (1,200
compiles): no regression, and the same five that compile now. Statement
multisets and the names made resolvable after each step are unchanged; the
order of 582 cases differs where a module no longer waits on a body that only
runs later. Declarations that compile now and were refused in both routes: a
held table whose function reads it from a PL/pgSQL body, and two PL/pgSQL
routines calling each other beside a generated column.

Pinned by `routines_that_call_each_other_late_are_no_cycle`,
`routines_that_call_each_other_at_creation_stay_a_named_cycle`,
`a_late_routine_still_follows_what_its_header_names`,
`a_late_body_reading_a_table_does_not_follow_it`,
`a_late_body_naming_an_index_does_not_follow_the_table_keeping_it`,
`a_sql_body_naming_an_index_and_a_table_by_literal_follows_both`, the
`creation_text` tests, and the live `scratch_rules_compile_on_both_servers`.


<a id="dec-2389-3"></a>

**DEC-2389.3. Scratch retains names inside literals as reference guesses.**
Part of #2389, ready-phase rounds 1 and 9. Two independent text domains
`app.a AS text DEFAULT 'b'` and `app.b AS text DEFAULT 'a'` must remain
orderable: those defaults are data, and the engine creates them in either
order. Their name matches may supply `Source::Guess` edges; the cycle fallback
of DEC-2389.4 gives way instead of refusing the valid declaration.

Measured on PostgreSQL 16.15 and 18.6, with the named object absent: ordinary
text defaults, checks and views are created, while a literal cast to an
OID-alias type is resolved at creation (`42704`, `42P01`, `42883` or `3F000`).
This includes `'app.b'::regtype`, `regtype 'app.b'`, `regtype('app.b')`,
`CAST('app.b' AS regtype)`, qualified types and routine-parameter defaults.
Those real reference-order positives stay covered. A generated expression
`a + 'app.f(integer)'::regprocedure::oid::integer` is immutable and binds the
function at creation: both engines refuse it with `42883` before f exists and
create it after f. The earlier test's route through `regprocedure::text` is
not a valid generation (`42P17`, expression not immutable), so it cannot stand
in for that negative.

A literal can also bind without an OID-alias spelling in its own text:
`pg_relation_size('app.t')` takes a relation identity through its signature.
Erasing the string lost the table-to-view edge in the round-9 example, and on
16 the view compiled before a table held for `app.f(z)` with z declared later.
There is no sound text-only allowlist of which literals are data. Removed
`literals_name_objects`, its dialect hook and `OID_ALIASES`; the reference
readers for tables, modules, types and indexes retain literals. Every such
match on PostgreSQL scratch is a guess, including a function name found only
inside an expression's literal. Creation-text reduction for late PL/pgSQL
bodies stays as DEC-2389.2 specifies; ordinary planning is unchanged.

The call-position reader blanks literals: a position inside data is no call.
DEC-2465.1 now makes even a code-position PG scratch call a Guess, since names
and overloads can still be wrong. Reference reading retains literals. The
length-f fixture remains valid and real OID-alias positives retain their hints;
engine trials establish feasibility while actual bindings remain checked.

Pinned by `a_string_equal_to_an_objects_name_is_data_and_no_cycle`,
`data_strings_do_not_make_oid_alias_readers_unorderable`,
`a_data_string_cannot_make_an_index_reader_unorderable`,
`a_data_string_cannot_make_a_generation_unorderable`,
`a_real_oid_alias_function_reference_keeps_its_binding_order`,
`a_literal_relation_reader_follows_a_table_held_for_its_function`,
`a_literal_function_name_and_a_code_call_are_scratch_guesses`,
`no_declared_column_or_domain_is_of_an_oid_alias_type`, and the live
`scratch_rules_compile_on_both_servers`.


<a id="dec-2389-4"></a>

**DEC-2389.4. A scratch reference guess gives way where it closes a cycle.**
Part of #2389, ready-phase rounds 2 to 9. The rules of DEC-2389.1 to DEC-2389.3 each read a name in a text as a
dependency, and each time the guess closed a cycle with an edge the engine does
need, the declaration was refused that the route they replaced created: `VALUE`
in a domain's check read as the domain `app.value`, and a routine's parameter
`id` read as the index `id` of a table the routine's own call holds back (on 16).
Excluding one spelling at a time (DEC-2389.3) cannot end the class, which is
that a name equal to another is no reference.

A schedule has two kinds of edge. `Schedule::edge` states one the caller knows
the engine needs. `Schedule::prefer` states a guess (`Source::Guess`): obeyed
like any edge, and when steps wait on one another, `settle` drops the guesses
whose two ends are in one strongly connected component and settles again, so the
order stated, which here is the plan's, decides between the members. That is two
steps (round 4). First only the guesses that run against the order given go
(`after` earlier than `before`): the order given is one the ordinary route proved
valid, so every cycle has an edge against it, and a guess that runs with it, which
is the real one when a name collides, stays. Only if steps still wait on one
another does the second step drop the remaining guesses inside the components
that are still cyclic. Each cycle lies in one component, so what is left of the
cycles holds only stated edges, and a cycle of those is the named refusal. A guess in no cycle, or between
components, is kept. Components, edges and ties are all in ascending order, so
one input gives one order. The ordinary route never states a guess: its schedules
and refusals are unchanged. `Dialect::scratch_text_edges_are_guesses` (false by
default, true for PostgreSQL) is what makes scratch state its text-derived edges
so; SQL Server states them as before.

Which text an edge reads depends on the position a name occurs in (round 4).
A column's type spelling is a type position, and a name there names a type, which
is an enum, a domain, or the row type of a table or view (measured on 16 and 18:
`x app.a` with `app.a` a table or view that is absent is `42704`, and present it
is created). A built-in spelling such as `text` binds the engine's own type
(`pg_catalog` comes first) whatever a view or table `app.text` is, so it names
nothing a declaration made; `ColumnType::type_ref` is what tells them apart (a
qualified spelling is `Some`). So scratch's guesses read the type spellings that
are user-defined and the expressions, never a built-in spelling
(`Types::Named`); the rule for early indexes reads expressions alone (an index
is no type); a function is never named by a type spelling, so a function is
matched in expressions only; the type rule reads the user-defined spellings, as
it must. Where guesses are not read this way (the ordinary route, SQL Server)
every spelling is read, as before.

Which edge is which, by what it rests on:

| Edge | Rests on | Kind |
| --- | --- | --- |
| the declared column chain, computed columns after them | the declaration | stated |
| a table's own parts after its first part; non-column parts after the complete shape | the split | stated |
| a consumer the model names (`uses.complete`, a seeded table's consumers) after the complete shape | the change | stated |
| a foreign key after both tables and the referenced key; a replica identity after its index | the declaration | stated |
| a partition's own default after its parent's | the declaration | stated |
| a module after the modules its `depends_on:` names | the user | stated |
| a function before the part whose default, generated or computed expression, check, index expression or predicate, or policy calls it (`generation_calls`) | a function matched in expression code outside literals; demoted by DEC-2465.1 | guess (PG scratch) |
| a function named only inside an expression's literal before its part | a possible reference, never a code call position | guess |
| a view, a trigger or a procedure before a part whose text, expression or user-defined type spelling, names it | a name in a text | guess |
| a module after the table whose complete shape or first part its text names | a name in a text | guess |
| a part that names a table after its shape | a name in a text | guess |
| a module after the module its text calls | a name in a text | guess |
| a type before every change whose text names it, a domain over it included (DEC-2407.1) | a name in a text | guess |
| a relation-namespace index before the change whose text names it (DEC-2389.1) | a name in a text | guess |
| an index that holds an expression or a predicate after every module and generated expression | conservatism, not an engine need | guess |

The original hard call edge required both halves: the provider is a function
(a view, a trigger or a procedure is never called by an expression) and the text
is code in one of the part's expressions (`expressions`, never a column's type
spelling, the type of a row, or a name inside a literal). On PostgreSQL scratch
only, this call reader uses `Lexicon::code_only`; the unblanked expression is
still read for reference guesses. Round 3 found the boundary: for a table `app.t(x text)`
and a view `app.text` that reads it, the type `text` matched the view by leaf
name, a stated view-before-table edge outweighed the guess that the table comes
first, and the view was created before its table. A reference outside the hard
call positions supplies a guess where its kind can be read: a function inside
an expression's literal still suggests an order, but a function named only by a
type spelling supplies none. The sweep of the stated edges found no other whose
evidence is a name match: the column chain,
own parts, complete-shape consumers (`table_use`), foreign keys, replica identity
(`name == target`), partition defaults (the declared parent and column) and
`depends_on:` all read typed fields, and `module_dependencies` states only the
declared ones. SQL Server and the ordinary route state both kinds as stated edges,
so their edges are the same as before.

The genuine-call edge is still an over-approximation: identifier, schema and
overload matches can be wrong. It stayed **hard until #2465**; DEC-2465.1
now demotes it together with engine-corrected trials.
Measured demotion of that edge made the parameter/index fixture fail on 16:
the table really calls `app.f(z)`, but f's parameter `id` also guessed a
reference to the table's index `id`. With both directions guessed, the
backward-first fallback discarded f-before-table and kept the accidental
index-before-f edge, creating the table before f (`42883`). Keeping the code
call hard discards the parameter guess and preserves this previously valid
fixture. Literal blanking applies the positional rule without repeating that
demotion. DEC-2465.1 supplies the general solution through bounded creation trials,
without a broader call parser.

The plan's order carries what the guesses give up: the ordinary route already
orders a domain after the type it is over and a table after the types of its
columns (`type_inputs`, an effect edge), and scratch settles over the plan it is
given. A declaration that no order creates, such as two
`LANGUAGE sql` routines that call each other, is then reached by the engine
instead of the schedule: the compile fails with the object it lacks
(`42P01`, `42883`, `42704`, `42703`), and the message says that `depends_on:`
states the order (`with_remedy`). Before this entry such a cycle was named by the
schedule; it is now named by the engine, at the statement.

DEC-2389.3 retains literals in reference guesses. `later_names` and
`later_names_generated` now follow committed actual success positions (DEC-2465.1), so the data-only
length expression can precede f on 16. `compiled_early` still checks actual
engine bindings, not guessed text matches: a binding to built-in `length` does
not become an early binding to f merely because its argument says `'f'`.
`a_data_literal_is_not_an_early_binding_to_the_function_it_names` pins both
that negative and the retained check of a real binding to a later homonym.

Pinned by `a_guess_in_a_cycle_gives_way_to_the_order_given_and_one_outside_orders`,
`a_cycle_of_stated_edges_is_refused_though_guesses_share_it`,
`the_fallback_over_guesses_is_deterministic`,
`a_name_matched_by_accident_does_not_close_a_cycle`,
`the_fallback_gives_the_same_order_twice`,
`a_cycle_of_declared_dependencies_stays_the_named_refusal`,
`a_type_spelling_is_no_call_of_a_view_or_routine_named_like_it`,
`a_routine_an_expression_calls_still_precedes_it_though_named_like_a_type`,
`a_scratch_function_call_is_a_guess_even_in_expression_code`,
`a_built_in_type_spelling_names_nothing_and_a_qualified_one_names_what_it_spells`,
`a_function_is_not_named_by_a_type_spelling`,
`an_index_is_not_named_by_a_type_spelling`,
`a_view_named_like_a_builtin_type_follows_the_table_it_reads`,
`a_view_named_like_a_called_function_still_follows_the_table_it_reads`,
`a_cycle_gives_up_the_guesses_against_the_order_given_before_the_others`,
`every_guess_in_a_cycle_goes_only_when_the_backward_ones_are_not_enough`,
`routines_that_call_each_other_at_creation_fall_back_to_the_plans_order`, and the
live `scratch_rules_compile_on_both_servers` and
`scratch_refusals_name_what_is_missing`.


<a id="dec-2465-1"></a>

**DEC-2465.1. PostgreSQL scratch corrects guesses by bounded creation trials,
and publishes observations only after commit.** Part of #2465, PR 1. Text,
including a code-position call, cannot prove a creation dependency: a column,
parameter, staged function or another overload can explain the same spelling.
The PG own-part call edge is therefore a Guess. Fixture 15 still requires a
real provider before the held table; the engine's refusal supplies the missing
scheduling information. Ordinary planning, SQL Server, typed type-input rules,
saved admission, checksums and resolver evidence versions stay unchanged.

The canonical scratch route issues an engine-branded trial program over stable
lowered group IDs. It projects every non-Guess constraint, including paths
through operations without a compiled part, and refuses hard cycles before SQL.
Existing explicit ModuleDeps use full identity, including same-leaf overloads.
Before every attempt all hard predecessors must have succeeded in this range
or a committed prefix. Lowest blueprint rank breaks ties. A failed candidate
waits for another group's success; no-progress scans terminate. Checked
n(n+1)/2 bounds group attempts. Opaque cursor tokens select groups; neither an
external permutation nor a custom engine grants PG execution authority.

Only already-admitted transactional creation groups are retried, under one
savepoint per complete group. Statement SQLSTATEs 42P01, 42883, 42704, 42703
and 3F000 are candidates; 42830 is eligible only for a typed FK creation part.
They do not prove a provider or a cycle. PG16's observed scratch major permits
one 42601 deferral, with one recovery attempt only after ordinary quiescence
and intervening in-range success. A recovery failure is terminal and preserves
the original diagnosis first plus the new refusal. PG18 syntax is immediate.
Messages are never parsed to classify errors. Readback and transaction-control
failures, cancellation, connection and resource failures are terminal. Each
stalled declaration retains its last SQLSTATE or its hard-block reason.
Detailed provenance and diagnostics are the separate PR 2.

Successful readbacks and stable IDs form a private per-range delta. Only an
acknowledged COMMIT publishes metadata and actual order, into preallocated
storage; rejected or unknown commits invalidate the run. Failed ranges publish
nothing. Assessment requires completed observations, never a blueprint fallback.
Later-name checks scan actual successes and committed fill boundaries, including
an earlier range's view that bound staged ext.t before app.t existed.
`after_creating` and `len` keep blueprint coordinates. Existing chained-fill
cuts are fixed: a suffix provider cannot rescue a prefix refusal. A suffix
failure retains its committed prefix privately and grants no final assessment.

Retries can repeat user callbacks. Savepoints roll back transactional group
DDL, including earlier statements, but cannot undo sequence advancement or
external effects. Scratch remains disposable under the existing separation and
cleanup contract. DML, grants, setup, externals, fill, nontransactional work and
target execution receive no retry. This extends DEC-1959.5's scratch clause
and the lowering wording without changing deployment execution. #2376 was not
merged at this PR's base: its later join must project Auxiliary steps from
`steps()` as hard interleaved boundaries, with no implicit retry or crossing.

<a id="dec-1681-2"></a>

**DEC-1681.2. Ignore the parent's identity in an attach's column comparison,
and refuse every identity of the attached table's own by name (#1681).** This
amends DEC-1545.1's identity equality rule. Measured on PostgreSQL 16.15 and
18.6, a plain table attaches under an identity parent on both versions. On 18
the partition then holds the parent's identity marker without owning its
sequence; on 16 it holds no marker. DEC-1681.1 reads both as the declared tree.
An attached table's own identity is refused even when its parameters match
the parent's: 18 refuses the attach, while 16 keeps an independent sequence
that the partition declaration cannot hold. Drop that identity in an earlier
plan before attaching the table. The other column shape requirements remain.

<a id="dec-1896-1"></a>

**DEC-1896.1. A retype runs in a held default's release gap only when the plan
contains separate release and restoration operations for it.** PostgreSQL's
`USING` converts stored rows, not a held default. The PostgreSQL 16/18
measurement `a_retyped_defaults_binding_and_assignment_are_measured_before_rebuild_rules`
compares `pg_attrdef` identities, routine dependencies and inserted values for
plain tables and partitioned parents with a different own partition default:

| Retype | Held default, with or without USING | Released/rebuilt/restored |
| --- | --- | --- |
| integer to bigint | Accepted; new pg_attrdef OID, same old routine binding | Accepted with or without USING; restored default binds the new routine |
| text to integer | 42804; USING does not convert the default | USING converts rows; an explicit integer cast restores the rebuilt default |
| boolean to integer | 42804 | USING converts rows; restoring the boolean default still fails with 42804 |

A parent retype reaches its partitions' own defaults too. Therefore the rule
is about a default's lifecycle, not a whitelist of widening casts: user casts
and domains make such a list incomplete. `Requirement::ReleaseGap(Default)`
states this conditional fact per operation. Graph construction activates it
only for separate removal and creation operations of the same key; the
independent verifier indexes the same effect lifetimes and checks absence
at the retype. A single in-place replacement has no released state. Without
a pair, there is no obligation and no edge, so a retype with a standing
default keeps the ordinary plan change for change. An unconditional `Absent`
would invent an unmet obligation on that valid plan. Existing unconditional
absence for a changed default remains intact.

No rank, source provenance, edge record, guess policy, wire field or checksum
changes. The exhaustive operation match remains the classification; adding a
Change without an arm fails compilation. The matrix keeps the historical
#1880 cases and their negative; plain/tree retype tests name the paths in
settle and the sealed proof, and replay independently. The live combined
rename/attach acceptance is active in #2296 PR 7 (DEC-2296.12), with the
original routine-binding, default, row, verify and empty-replan assertions.
PR 1 retained those guarded cases (maintainer decision, 2026-10-28).

<a id="dec-2296-4"></a>

**DEC-2296.4. A column statement declares its property transitions once;
PostgreSQL supplies only normalization and recursion policy.**
`Change::parent_column_uid` identifies the seven parent-column kinds, and
`Change::column_transitions` borrows their actual statement outputs and physical
lifetimes, including a table rename's address event. It never substitutes the
desired endpoint for an intermediate TYPE, DEFAULT release or numbering change.
Retuning an owned sequence has no DEFAULT event; adding or removing one does.
The sequence lifetime is independent of the column lifetime. DROP reads the
baseline numbering fact to distinguish an absent sequence from an unread one.
The model declares no engine recursion or ownership policy.

PostgreSQL maps those transitions to clauses: names/types/collations preserve
ownership, defaults overwrite attached values, numbering and addresses affect
the parent only, and NOT NULL uses the separate measured PG16/PG18 policies.
TYPE keeps the stored generation form and its existing bindings; it neither
releases a DEFAULT binding nor borrows the next restoration's binding. An unread
binding, input version or server-version policy remains an obligation. The
operation-local `engine_effects::symbolic` producer is staged for the subsequent
movement/restoration and scheduling slices; no existing guard or shipping
ordering route is changed here. Meetings use the same model accessor. Future
lock-window and preflight consumers read these same transitions rather than
introducing another list of change kinds.

Identity remains a named capability/readback refusal, not an ordering edge.
Native tests on the pinned PostgreSQL 16/18 fixtures preserve the distinctions:
recursively adding an identity column refuses 42P16 on 16 and succeeds on 18;
attaching a candidate with its own identity succeeds on 16 and refuses 55000
on 18; on 16 a subsequent parent identity-to-sequence conversion refuses 42601
when SET DEFAULT reaches that candidate's retained identity. These states
explain the conservative producer refusal; they are not a claim that every
parent identity operation fails. A numbering change with neither an owned
sequence input nor output is refused separately. Refusals retain the
separate-plans remedy. No format, rank, tie-break or settlement stage changes.

<a id="dec-2296-5"></a>

**DEC-2296.5. Column movement producers are qualified below the differ before
canonical activation, and the full reference assertions remain activation
gates.** The coordinator clarified the PR split on 2026-10-29: PR 3 retains
every schema-diff guard. It implements lineage-keyed movement, the shared
attribute restoration, measured engine merges and the analysis/binding hooks.
Its reference cut/merge assertions and class scenes run over explicit operations
through the existing Schedule and independent replay, without a test-only
guard bypass. A family whose parent is born in the plan keeps the existing
birth/attachment contract; recursive versions require a baseline parent.
The lineage is shared by operation mappers; a detached default
is a transfer-qualified restoration, while an attaching standalone source
keeps the parent-only version chain ATTACH consumes. Prototype inputs are
bound only along a unique chain already established by the ordinary graph;
incomparable writers remain forks. Merge completion reads all declared
intermediate values, never a selected trial order.

The canonical `class.rs` test's successful real `diff`, completed schedule and
nonempty certified result remain PR 7 activation assertions. Its lock-note
count waits for PR 6's annotation and is checked through activation in PR 7.
Its permitted-order replay and complete final-state assertions are exercised
below the differ now and must also remain on the canonical route at activation.
`physical_column_lists_are_obligations_at_attach_and_detach` retains its
successful-diff setup and physical-order/remedy assertions for PR 6's positional
checks and PR 7's guard lift. The reference's absent-numbering and missing-UID
assertions already run at the operation/facts level. No assertion is relaxed
to accept a retained guard instead. The dependent-bearing meeting-plan golden's
full changes/spellings comparison waits for PR 4's pending projection, PR 5's
spelling/identity plumbing and PR 7 activation; its existing inventory assertion
continues to run. These are delivery gates, not new product exceptions.

<a id="dec-2296-6"></a>

**DEC-2296.6. Ordinary effect analysis does not activate a membership contract
from dependent expansion.** A module rebuild can expand into parent and
candidate DEFAULT releases and restorations beside ATTACH. The existing route
proves their order and expression scope and reads no membership catalog for
those generated writes. Identifier-comparison analysis and ordinary carrier
or observer graphs must retain that contract, rather than interpreting the
expanded payload as new membership intent. Typed planning analysis activates
the symbolic producer for registered membership obligations; explicit
operation-level membership analysis also requests the full contract. Neither
missing nor successfully empty membership reads establish expression bindings:
activated contracts keep the resulting facts Unread and refuse them normally.
The pending-boundary discharge and ensure checks, every schema-diff guard,
all fact readers and all symbolic obligations remain in force. No comparison
of expression text is used to infer catalog binding equality.

<a id="dec-2296-7"></a>

**DEC-2296.7. A partition restoration borrows goal ownership only after its emitted value agrees.** (#2296, #2504.) `SetPartitionDefault` writes `to`, otherwise `fallback`, otherwise DROP DEFAULT, including during teardown. Its normalized output must agree with the goal's definition and bindings before the symbolic producer may reuse that goal fact. Removing the declared own override can then use inherited ownership; a disagreeing payload retains its actual local value. An expression whose bindings cannot be modelled remains Unread, and a missing or Unread goal never supplies a Known fact. Teardown models its own payload without borrowing a future goal.

The NOT NULL restoration applies the same output/goal comparison after the existing own-override and parent-requirement checks. ATTACH merges already compare complete definitions/bindings and preserve the actual candidate; standalone DEFAULT writes already qualify goal bindings by the emitted declaration expression. Neither may substitute an unrelated goal for an operation's payload. The regression tests in `crates/pbps-pg/src/engine_effects/production_tests/restoration_tests.rs` pin disagreement, normalized agreement, payload precedence, missing/Unread goals and binding disagreement, without changing the emitter, fact reader or membership activation boundary.

<a id="dec-2296-8"></a>

**DEC-2296.8. Pending source projections expose intent-qualified templates,
never execution positions.** Before a registered membership boundary settles,
weave cannot replay that family's physical columns in its tentative order.
Its read-only projection excludes the lineage family from strict physical
replay and suppresses only those recorded identities' spelling observations
in `PlanNames::of_templates`. Real name and lifetime transitions stay strict.
The registered parents determine the scope; dependent expansion cannot register
another family. Other sources still follow their exact physical boundary and
cannot borrow a replacement holder's identity. A release predicate selects the
baseline template, a restoration selects the goal, and only an in-place edit
can query both. The predicate carries this intent so callers cannot mismatch it.
A missing UID, unread shape or incomplete membership remains unavailable;
a successfully read empty shape or membership remains known empty. Physical
column order follows stored ordinals and appended creation events, not UID or
name sorting. Excluded families cannot supply a complete membership answer.

The dependent-bearing reference oracle is now exercised at weave's pending
stage over the existing class scenes and explicit operation builder, including
a renamed unrelated holder. Its exact DEFAULT template inventory is frozen
from reference `c97cd4ad`; the proposals must still fail pending-boundary
certification. This assertion does not replace the reference's full canonical
changes/order/spellings comparison. That comparison still needs PR 5's shared
address-chain qualification and monotonic identity allocation, then PR 7's
canonical activation. Row 11 remains PR 5 work; no mutable per-operation
spelling metadata is introduced here. The canonical class successful-diff,
completed-schedule and nonempty-result assertions still belong to PR 7;
its lock-note assertion and the physical-list/order/remedy oracle still
require PR 6 and PR 7 as specified in DEC-2296.5. Every production guard and
pending-boundary discharge check remains in force. No positional replay,
rank, tie-break, settlement stage or format changes.

<a id="dec-2296-9"></a>

**DEC-2296.9. A planning input consumes a shared address version without
changing its logical origin.** A woven teardown can name a retained table
after a rename, although its role still removes a base object. One spelling
override per operation cannot express an intermediate address, a returned
name, or a reused name safely. `AddressChain` binds input reads to the existing
`Property::Address` and column-name chains, with `Version::After(OperationId)`
identifying events. It captures only the name projection already selected by
weave; it neither orders operations nor replays membership. Immutable read
snapshots are shared between consumers. Excluded pending families retain
their endpoint templates and ordinary inputs retain their existing role rule.

`OriginView` borrows the unchanged logical origin and derives input spelling
from that chain. Matching endpoint/logical versions retain Base, Final or At;
an intermediate version set uses a typed Input reference. Scoped input owners
resolve that reference, while explicit baseline/final snapshot queries still
use the original owners. They cannot be redirected together: after u2 becomes
v and u becomes mid, a DROP FK on mid belongs to u's UID while its baseline FK
target named u2 still belongs to v's UID. Missing context, unknown names and
known vacancy remain distinct. Portable effects and slots bind that read-only
view at their existing entry points; the effects implementation is unchanged.
Rename dependencies consume event versions rather than equal endpoint text.
No mutable per-operation spelling field or override setter is introduced.

A single reservation ledger on `PlanningPlan` allocates subsequent source and
part numbers. Holding PUBLIC companions removes their visible steps, not their
reserved events. Companion restoration returns the exact events; split parts,
resolver remaps and appended scope tails use the same ledger, which survives
existing state transitions and settlement. No visible-list maximum or
`additional_after` reservation workaround is needed.

The dependent-bearing reference scenes now compare their complete pending-stage
spelling vectors as well as their exact DEFAULT templates. This is PR 5's share
of DEC-2296.5 and DEC-2296.8. Their full canonical changes/order/spellings oracle,
successful diff/schedule and nonempty certified result remain PR 7 gates; the
physical-boundary replay and lock annotation still require PR 6. Every guard
remains. No format, pass, rank, tie-break, positional replay or engine boundary
changes; no scratch/fill or annotation-projection changes.


<a id="dec-2296-10"></a>

**DEC-2296.10. A moving boundary is discharged against its final positional
continuation and immutable inputs.** PR 6 keeps the original logical name
history while existing passes permute, split or append operations. The final
schedule and resolver-finish entries replay the actual continuation. An earlier
effect settlement retains operation identities but cannot issue a receipt from
an empty symbolic baseline. Explicit proposals entering the ordinary scheduler
register the same obligations as differ proposals.

`PhysicalSources::members_at` must supply complete membership at each attach
and detach. `columns_at` supplies the complete ordered physical column lists:
ATTACH compares parent and candidate at that position; DETACH compares the
retained list with the emitted standalone shape. Unknown membership or shape
never means an empty list. Symbolic replay then discharges the shared movement
contracts. A receipt binds the payload, event IDs, logical origins and immutable
address-chain evidence; changing a physical input requires replay even when
its logical origin remains the same. Findings and risk metadata do not change
that evidence. The receipt introduces no ordering edge, rank or settlement.

The lock-window note is emitted once when an ATTACH meets a parent column
statement. Its parent and changed properties come from `parent_column_uid` and
`column_transitions`. A sequence-only retune does not claim a parent table ALTER
lock; a column statement with unchanged values can still hold one.

The dialect's partition-meeting capability admits positional proof production,
independently of its name. A single UID-derived parent address/template map
serves the differ's boundary carriers. Pending shape detection is pure and
ignores annotations; it neither runs `diff_columns` early nor emits changes.
Pending type, collation, generation and nullability agreement belongs to the
existing `ShapeCheck`/unsupported-fact contract. Own-identity, cross-schema
generation and all other representation guards remain in force.

Preflight receives the checked baseline and selects stored scalar inputs with
`members_at` at the operation's boundary. The ordinary predicate builders read
those inputs through `UNION ALL` with `ONLY` per contribution, so no descendant
is counted twice or borrowed from a later boundary. Source selection builds no
SQL predicate and no RLS wrapper. `without_filtered_rows` remains the single
wrapper for ordinary and selected scalar probes, guarding every selected stored
relation before planning its inner query. An unread contribution, created
input, preceding row write or membership USING expression without an evaluable
projection is unchecked rather than an empty successful scan. Ordinary plans
retain their previous probe bytes.

This activates the PR 6 positional replay/receipt, physical-list/order/remedy,
and schedule-level lock-note deferrals in DEC-2296.5 and DEC-2296.8. The shared
reference scenes retain their orders and named endpoint limits below the
guarded differ. PR 7 still owns each canonical assertion requiring its guard
lift: successful real `class.rs` diff; completed canonical schedule; a nonempty
certified plan; its complete permitted-order/final-state replay; the canonical
dependent-bearing changes/order/spellings golden; and the successful real-diff
setup of `physical_column_lists_are_obligations_at_attach_and_detach`. Their
reference assertions are unchanged. No guard lift, format, scratch/fill or
annotation-projection change is included here.


<a id="dec-2296-11"></a>

**DEC-2296.11. A positional stored source is not evidence of its future values.**
A candidate may fill its NULLs with USING before attaching and before its parent
becomes NOT NULL. PhysicalSources proves physical continuity, not the result of
that conversion. Selected scalar probes and baseline-aware range scans therefore
share a prefix-value guard. It uses the existing PlanFacts value/row events and
positional membership at each writer and reader, so only contributing identities
are affected, including recursive writes before a detach or after an attach.
Column additions/backfills, generated-expression changes, retypes, enum rebuilds,
row writes and moves out of a DEFAULT cannot silently reuse stored values.
Rebuild/copy phases intentionally have no ordinary PlanFacts row events; later
positional probes remain unchecked after such a phase until its separate
recertification, rather than treating the missing events as unchanged values.
Changes after the probe, unrelated identities and default metadata alone do not
invalidate its read. Missing membership evidence remains unknown.

The smaller sound fix reports affected row probes as unchecked. The ordinary
rows_after projection already declines recorded USING expressions because they
cannot be respelled without rewriting SQL. This change introduces no second
conversion evaluator. The engine still enforces constraints during apply; a
NULL-preserving conversion still fails NOT NULL there. A source with unchanged
stored NULLs still produces a positive refusal before apply. Range metadata
probes remain independent and continue to run. The existing no-baseline API
retains its prior behavior; production baseline-aware callers use the shared
guard. No high-level guard, ordering rule, annotation contract or format changes.


<a id="dec-2296-12"></a>

**DEC-2296.12. Activate column and parent-address meetings through the existing canonical schedule.**
PostgreSQL's partition-meeting capability replaces the two blanket refusals
for a standing parent's column edits or rename meeting attach, detach or
partition drop. The lineage producers, shared cut compiler, address chains,
physical-list checks, positional probes and lock annotation now run on the
real differ route. The canonical class oracle retains its accepted cases,
three named non-convex endpoint limits, all permitted orders, complete final
states and nonempty certified results. The physical-list test also starts
with a real diff and retains its order/remedy assertions.

Release settlement receives the membership catalog already carried by schedule
Facts. A read matching the exact restored expression can supply its binding;
a different expression or an unread binding cannot. The partition restoration
still validates its payload against the goal before reusing ownership. This
keeps DEC-2296.7's mismatched-payload negatives and absent/unread distinction.
Catalog reads stay beside module dependents in the existing transaction.
Offline refusal identifies the pending membership boundary.

The complete dependent-bearing changes/order/spelling golden remains the
c97cd4ad oracle, including its named refusals. Its formatter removes only the
empty module-options and absent USING fields added on master since that
reference; nonempty fields remain differences. The existing exhaustive
operation audit also pins each Change kind's default/module lifetimes under
module replacement, using the same fixtures and effects match. This extends
the oracle without creating a second classifier. The historical #1880
schedule/proof paths and #1896 PG16/PG18 apply/readback cases remain intact.

This discharges the PR 7 activation assertions in DEC-2296.5, DEC-2296.8,
DEC-2296.10 and DEC-2296.11. The measured-profile inventory, native two-order
observations, product accept/refuse outcomes and issue-case checks retain their
original keys and assertions. PART meetings, partition-key retypes/drops,
identity capabilities, nested/reparented/bound changes and external adoption
remain guarded where no active replacement proves them. Missing capabilities
and incompatible cuts still name the separate-plans remedy. No new pass,
rank, tie-break, settlement, persisted field or wire version is introduced.


<a id="dec-2448-1"></a>

**DEC-2448.1. One policy table per index method, and a qualified operator class (#2448 PR A).**
What an index access method may do, and what changing one of its storage
parameters costs, was four copies of the same rule: `validate` (which keys and
classes), `introspect` (the same, for a pull), `emit` (`ASC`/`DESC` and
`USING`) and `estimate` (the lock). A method is now one record in
`pbps_model::storage` (`IndexMethod::policy()`): the capabilities the engine
reports (`unique`, `include`, `ordered`, expression keys), the one key type it
is held over and its non-default classes, the lock an in-place change takes,
and each parameter with a verdict, `Alter`, `Rebuild` or `Refuse`. Every reader
asks the record. btree and GIN are exactly what they were: every parameter is
`Alter`, and the recorded outputs are byte for byte the old ones. A later
method (GiST in #2448 PR B, BRIN in #2449) is one more row and no new arm.

The differ reads the verdict (`schema_diff::parameter_edit`): `Alter` is the
`ALTER INDEX` it always was, `Rebuild` replaces the part with its final
parameters in the `CREATE`, `Refuse` is `DiffError::IndexParameterRefused`.
The worst verdict among the changed parameters decides. No method holds a
parameter that is not `Alter` yet; the two arms are exercised by a synthetic
policy, and measuring a real one is the first thing a method that needs it does.

Measured on 16.15 and 18.6 (live, both servers, each case in a database of its
own): the policy's `unique`, `include` and `ordered` equal
`pg_indexam_has_property` and an actual `CREATE INDEX` (`0A000` where it is
`false`); every held parameter changes with `ALTER INDEX … SET`/`RESET` and
keeps the relation file; the lock is on the index relation and is
`ShareUpdateExclusiveLock` for btree and `AccessExclusiveLock` for GIN.

A key's operator class is `OpClassRef`: bare for the engine's own, qualified by
schema for any other. A bare class is held and written verbatim, so every saved
plan, state and declaration keeps its bytes; `pg_catalog.x` normalises to the
bare `x` (the emitter already qualified a bare class with `pg_catalog`, so they
were one class); another schema is parsed with the model's qualified-name
reader (a quoted dot survives) and held. PostgreSQL's validation and pull
refuse a class outside `pg_catalog` by name, pointing at #2447 PR F, which
supplies the provider proof; F then reuses this type. SQL Server has no
classes and refuses any, qualified or not, as before.

Refused by name until the later parts: a key `collation:` (read by the loader
and refused with the part that will hold it named; the DTO field is not in the
published schema until it is declarable), `method: gist`/`brin` and `exclude:`
(unknown to the loader and, in a pull, left out with a note listing the methods
the table holds), a class outside `pg_catalog`, a non-default btree class
(btree stays default-class-only, DEC-1169.1), and collation or class on a key
the method does not hold. **No format changes**: no plan, state, ids or
published-schema version moves, because nothing new is stored: the field
`collation` does not exist on the model, and a class serialises to the string
it always was. The key collation's model field, its read from
`pg_index.indcollation` and its three format numbers arrive with the part that
admits it.


<a id="dec-2448-2"></a>

**DEC-2448.2. GiST indexes and a column key's collation (#2448 PR B).**
`method: gist` is one more row in the policy table (DEC-2448.1) and goes through
`AddIndex`, `DropIndex` and `SetIndexStorageParameters`: no new change kind, no
ordering class, no identity (an index has no uid; a rename is a drop and an add),
and no retirement record, because dropping any index needs only
`--allow destructive`. Measured on 16.15 and 18.6, identical: GiST is not unique,
has no order, takes `INCLUDE` of columns only, and its two parameters,
`buffering` (`on`, `off`, `auto`, in any case and nothing around it) and
`fillfactor`, change in place and keep the relation file. **The locks differ by
parameter**: `fillfactor` takes `ShareUpdateExclusive` and `buffering`
`AccessExclusive`, so a parameter may carry its own lock beside its method's
(`MethodPolicy::lock_of`). `CREATE INDEX` takes `ShareLock` on the table.
`buffering` only matters at build, so a `SET` records it without effect, as a
B-tree's `fillfactor` does for built pages (DEC-1442.1); it is `Alter`, not a
rebuild. An explicit `buffering = auto` is stored and is not the same as no
parameter.

Which keys are held. Of the column types the model declares only `tsvector` and
`tsquery` have a GiST default class, and `inet`/`cidr` need `inet_ops` (the one
non-default class the engine's own provides); every other type has none
(`42704`), so it is indexed through an expression such as `int4range(a, b)`.
Validation refuses the others by name with that advice; it does not type an
expression, which the engine and the rehearsal answer for, as for a B-tree
expression (DEC-1169.2). The catalog prints a class only when it is not the
default, so spelling a default class is refused (one index, one spelling). The
existing `key_classes` read already resolves every GiST default; the pull needed
only the method admitted.

Key collation. `collation:` is held for a column key as the bare name of a
`pg_catalog` collation (`IndexColumn.collation: Option<String>`), and written
`COLLATE "pg_catalog"."name"` before the class. It is held for a column the
engine can collate (`text`, `varchar`, `char`; a user type is left to the
engine) and refused on a key with none (`42804`), on an expression key, on GIN,
as `default` (stored as no collation, so one spelling), and as a collation of
another schema (an object this tool does not manage, which a scratch could lack;
a non-deterministic collation changes what `UNIQUE` means). The pull reads
`indcollation` per key, since the per-key text the catalog renders omits
`COLLATE`; an expression key cannot be told from the same expression over a
column whose own collation is the same, so an expression under a non-default
collation is left out and named, as it was. No core GiST class is collatable, so
a GiST key collation becomes usable with `btree_gist` (#2447 PR F).

Formats: plan 66 (an older build would read `gist` as an unknown value and drop
the collation), state 38, published schema set 91 (the declaration schema gains
the `gist` method and a key's `collation`; the envelope schema's content does
not change). Every addition is skipped when empty, so a btree or GIN index
without a collation keeps its bytes. The model holds the collation as a string
and not as a reference type because only `pg_catalog` is admitted; admitting
another schema is a format change of its own.


<a id="dec-2448-3"></a>

**DEC-2448.3. EXCLUDE constraints on ordinary tables: read, declare, add (#2448 PR C1).**
A table gains `exclude:`, a map by name of `ExclusionConstraint`: a required
`method` (`btree` or `gist`; never defaulted, because the engine's default is a
B-tree and a declaration that leaves it out must not read as GiST), `keys`, each
an index key (column or expression, optional `opclass`, `collation`, `order`)
with the `operator` it is excluded with, `include`, a `where` predicate, storage
parameters, and a timing that is one of the engine's three states
(`ExclusionTiming`: immediate, deferrable and immediate, deferrable and
deferred; `deferrable: false` with `initially: deferred` cannot be built). It
is a constraint and owns its backing index, which is never declared beside it
and is read by `conindid`, never by name. Measured on 16.15 and 18.6, identical:
the engine has no `NOT VALID` and no `NOT ENFORCED` for it (16 does not even
parse the latter), so neither is a field; the index is named like the constraint
(`DROP INDEX` of it is `2BP01`); `pg_get_constraintdef` omits `INITIALLY
IMMEDIATE` and a default class, so a reader uses the structured rows (per-key
text, `indclass`, `indcollation`, and `conexclop` joined to `pg_operator`), where
an `INCLUDE` column has no operator.

The operator is `OperatorRef`: the symbol of a `pg_catalog` operator, written
bare or `pg_catalog.&&` (one operator), validated against the engine's operator
characters, and emitted as `OPERATOR("pg_catalog".&&)`, never interpolated. An
operator of a managed package is written with its own schema, `OPERATOR(ext.%)`,
and is **pinned** (DEC-2447.14): the plan seals every overload of the schema and
symbol, requires each to be a member of one extension the project manages (a
lookalike in the package's schema has no `e` dependency and is refused by name),
and digests what they do (function owner, source and library, commutator,
negator, join properties, operator families) so an update or a new family
membership moves the pin; a placeholder for a package the plan itself brings is
proved by the sealed manifest. The pin sits in `Plan.provider_pins` beside the
class pins, and the key classes of a new exclusion are pinned as an index's are.
Whether an operator is
commutative, a member of its key's operator family or boolean is the engine's to
say, as which key types a method takes is, so validation does not whitelist
operators; the rehearsal runs the build and the engine refuses with its own
message.

**One change kind for both directions**, `Change::SetExclusion { from, to }`, as
`SetPrimaryKey` is: adding is `from: None` (risk `constraint`, ordering class 13,
after the rows are written), dropping is `to: None` (`destructive`, class 2), and
a replacement will be the two as separate changes, each in its own class. The
constraint is its own change even for a table the plan creates, never inline in
`CREATE TABLE`: the creation payload carries none, so no emitter can create the
table and lose it, and the constraint sees the rows the plan seeds. Adding to a
table created in the plan with no row written to it carries no `constraint`
risk (nothing to check); seeded, it does. Adding takes `AccessExclusive` on the
table, with `ShareRowExclusive` and `Share`, and checks every existing row: reads
wait too, and the estimate says so. Pre-flight reports it unchecked: a pairwise
probe over rows would be expensive and stale, and the build is what the
rehearsal runs.

**Refused by name until the next parts**, because the engine does something
no plan says. Dropping or replacing a standing exclusion, and renaming one (a
drop and an add), need the retirement record of PR C2. A column of a standing
exclusion that a plan drops or retypes is refused: measured, `DROP COLUMN` of a
plain key column drops the constraint silently, one inside an expression is
refused by a dependency, and `ALTER COLUMN TYPE` silently rebuilds it under an
exclusive lock; a column a key's expression or the predicate mentions as a word
counts as held. A partitioned table or a partition (PR E; 16 refuses a parent's
and 18 requires the partition key), an expression or predicate that may call a
routine of the project (its order against the routine is the index machinery's,
which an exclusion is not on yet), a method other than `btree` and `gist` (the
engine accepts `hash` and `spgist` too, which the pull leaves out and names), a
key class the method does not hold, an operator of a schema where the project
declares no package, and SQL Server as a whole are all refused by name at
`validate` or left out of the pull.

The pull reads a constraint whole or leaves it out with a note: an operator
count that differs from the key count (a join that lost one would read a weaker
constraint), a backing index it cannot find, an unvalidated or non-enforced row,
an `INITIALLY DEFERRED` without deferrable, a method outside the model. The
authored text of an expression key and of the predicate is recorded beside the
read-back and put over the engine's respelling (`DeclaredExpressions`
`exclusion_keys`, `exclusion_filters`), as an index's are, so a plan does not
re-plan on the deparser's casts.

Formats: plan 73 (an older build does not know the change and would drop
`exclude` from a table payload), no state change (the snapshot already holds
`exclude`, DEC-2448.3). The published schema set does not move: regenerated, the
three documents are byte-identical to the checked-in ones, because no published
document names a `Change` or a pin, so the reserved number 105 is not spent. The
ids file and its tree are untouched;
the retirement record is C2's. A table with no exclusion and an index with none
serialise exactly as before.

<a id="dec-2449-1"></a>

**DEC-2449.1. BRIN indexes, and the rule for an option change on a partitioned parent (#2449 PR R1, #2709).**
`method: brin` is one more row in the policy table (DEC-2448.1) and goes through
`AddIndex`, `DropIndex` and `SetIndexStorageParameters`: no new change kind, no
ordering class, no identity, and dropping one needs only `--allow destructive`.
Measured on 16.15 and 18.6, identical: BRIN is not unique, has no order, takes no
`INCLUDE`, and may be over an expression. A column key is held over the types of
the model's catalogue that have a default class (the minmax ones, and `inet` and
`cidr` through the inclusion default); `boolean`, `json`, `jsonb`, `tsvector`,
`xml`, arrays and a user type have none (`42704`), so they are indexed through an
expression such as `(flag::integer)`, and validation refuses the column with that
advice. The catalog prints a class only when it is not the default, so spelling
one is refused (one index, one spelling). The engine's own `minmax_multi` and
`bloom` classes, a key's `opclass_parameters:` and the options that go with them
are the next part of #2449 and are refused by name (a pull leaves such an index
out and names it); a key collation is refused.

Two options, `pages_per_range` (1 to 131072, validated offline) and
`autosummarize` (a boolean word, read back as `true`/`false`). `autosummarize` is
a runtime flag and is altered in place. **`pages_per_range` is a rebuild**: an
`ALTER INDEX SET` records the value in `reloptions` and leaves the metapage at
the granularity the index was built with until a `REINDEX`, and `RESET` keeps the
physical one (measured with `pageinspect`: built 16, `SET 4`, metapage 16;
`REINDEX`, 4; `RESET`, still 4; `REINDEX`, 128), so only a rebuild makes the
declared value the one in use. Either option takes `AccessExclusive` on the
index (a B-tree's `fillfactor` takes `ShareUpdateExclusive`); `CREATE INDEX`
takes `ShareLock` on the table. Summarisation state is runtime state of the
index, never read and never planned.

An index altered natively without a `REINDEX` reads as its catalog value and
not as the metapage's, which needs `pageinspect`, an extension this tool does not
require: a limit, not modelled.

**A partitioned parent's index takes no `ALTER INDEX SET`/`RESET` of any method**
(`42809`, measured for B-tree, GIN, GiST and BRIN, #2709), and its leaves are
created from the parent's options. So the differ turns every in-place verdict
into a rebuild on a table that is partitioned: the parent's index is dropped and
built again with the declared options, and its leaves with it. A leaf's own
native options are lost to that rebuild; a leaf index declared by its partition
is its own part and is altered or rebuilt by its own verdict.

Formats: plan 69 (an older build would read `brin` as an unknown value), state
40, published schema set 96 (the declaration schema's `method` enum gains `brin`;
`opclass_parameters` is read to be refused and is not in the schema). No field is
added: both options are in the existing `storage_parameters` map, and a btree,
GIN or GiST index keeps its bytes.


<a id="dec-1227-1"></a>

**DEC-1227.1. A SQL Server table whose rows sit on a partition scheme is
left out of a pull whole; a key or index on a scheme of its own over ordinary
rows is left out alone (#1227; amends DEC-1178.1).** The declarations hold no
data space, so an object declared in place of one on a partition scheme is
built by bootstrap on the default filegroup, unpartitioned, and nothing
compares unequal afterwards. Two cases follow from where the placement is:

- **The table's base rows** (its heap, or its clustered primary key, clustered
  UNIQUE constraint, clustered index or clustered columnstore index) are on a
  partition scheme: the whole table is omitted, with its history if it is
  system-versioned, and the limitation names the object that holds the rows (or
  says it is a heap) and any key or index of the table that is on a scheme of its
  own. The other policy kept the table without the object that holds its rows. It
  was refused because the kept table is then a heap or a table with another
  clustered key, which is the unpartitioned table the omission exists to prevent.
  This replaces #1209's partial adoption of the layouts #1178 added (a
  nonclustered primary key on a partitioned heap, a clustered UNIQUE constraint,
  a clustered index).
- **A member's own data space** (a nonclustered index, a unique index, a UNIQUE
  constraint or a nonclustered primary key) is a partition scheme over base
  rows that are not: only that member is omitted, named, and the table is kept
  with its other members. A foreign key bound to an omitted member goes with
  it, as for any other omitted key.

A scheme is told by `sys.data_spaces.type = 'PS'` on the object's own row
(`sys.indexes.data_space_id`; a key is read through its backing index), not by
the scheme's partitions: a scheme `ALL TO ([PRIMARY])` and one with a single
partition are schemes. The heap, which `INDEX_COLUMNS` never lists, is read with
the clustered index through `index_id IN (0, 1)`, one row per table. A data
space the login cannot see is a third answer, neither a filegroup nor a scheme:
the table or member is left out with a limitation that says the placement cannot
be read, and is never declared as ordinary. A table left out for that reason is
named as such to its dependents (a foreign key, a default, a check, a module,
a trigger), not as a partitioned table, which nobody has established. A history table whose rows are on a
scheme, or on a placement that cannot be read, is named with the object that holds
its rows (its clustered index), as the current table is, and the two reasons stay
apart. The filegroup notice names a base only when the declarations keep it: a
clustered columnstore or disabled clustered base is left out as unmodelled and is
not described as placed on the default filegroup. A memory-optimized table has no
`sys.data_spaces` row (`data_space_id = 0`, measured on 17.0) and is no scheme.

**A filegroup other than the database's default is declared and noticed.**
Measured on 17.0 (SQL Server 2025 RTM-CU8): the emitter writes no `ON <filegroup>`,
so a bootstrap places every object on the target's default filegroup. A heap, a
clustered primary key and a nonclustered index that sat on a user filegroup of
the source all came back on PRIMARY, `pull` warned of nothing, and a re-plan of
the rebuilt target had 0 changes. The object is kept, since refusing it would
block adopting a database that places data on filegroups, and one report-only
notice is printed instead, as #168's notices are (DEC-2444.1): `pull` shows it as
a warning, and a connected `plan` as the nonfatal `plan.unheld-object`. It is no
managed-set limitation and no `note()`. The notice is read from the object's own
data space with `sys.filegroups.is_default = 0`, is grouped per table (its base
rows, each declared key or index, and its history table) or per indexed view
(its declared indexes), and says that a bootstrap places them on the target's
default filegroup. An object on the
source's **default** filegroup draws nothing, even when the default is not
PRIMARY (measured: after `MODIFY FILEGROUP ... DEFAULT`, objects created without
`ON` land on it, and the objects left on PRIMARY are the ones noticed). A
filegroup row the login cannot see is unreadable, not the default. A declared
`filegroup` field is a separate issue.

No format version moves: no `Change` kind, plan, state or declaration field is
added; the omissions are limitations of the pull, and the notice is a
report-only string.


<a id="dec-2813-1"></a>

**DEC-2813.1. A SQL Server table, key, unique constraint and index hold the
filegroup they sit on; the filegroup must exist beforehand (#2813; replaces
DEC-1227.1's notice for these objects).**

*Declaration.* `filegroup:` on a table (where its heap or clustered index is),
and on a primary key, a unique constraint and an index (that object's own).
Absent on the table is the database's default filegroup. Absent on a
nonclustered object is *beside the table's rows*, which is the engine's own rule
for an object that names none, so the one thing the declarations cannot leave
implicit is an object on the default filegroup under a table elsewhere: it names
the default's name. The clustered object (a clustered key, unique constraint or
index) has none of its own, because its rows are the table's; `validate` refuses
one, and refuses a nonclustered object that names its table's filegroup, since
the read-back writes the shorter and the two spellings would differ for ever. A
name is a SQL Server identifier and is compared without ASCII case, as a
collation is. An indexed view's indexes and a system-versioned table's history
table stay unheld and keep DEC-1227.1's notice, since the engine builds the
history and the view's indexes are a module's. PostgreSQL refuses the key: its
counterpart is a tablespace, which the model does not hold.

*Existence.* **pbps never creates or drops a filegroup.** One takes files and
server paths, a host decision outside the schema, as PostgreSQL tablespaces are.
Against a database (`plan --db`, and `bootstrap`) the plan refuses, by name and
before any statement runs, a filegroup the database does not hold, one that is
read-only, and the database's default filegroup where the declaration would read
back as none (the table, or an object under a table that is on the default
too). Offline, the name is accepted and the plan prints one advisory per
filegroup (`plan.filegroup-unchecked`) saying it is checked against a database.

*Pull.* A table writes `filegroup` only where its rows are off the default
(`sys.filegroups.is_default = 0`), and only when the declarations keep the base
(a left-out clustered columnstore or disabled clustered index places nothing). A
nonclustered key or index writes its own filegroup's name when it differs from
the filegroup its table's rows are on, and nothing when they agree. The notice
of DEC-1227.1 is no longer drawn for a table's rows, keys and indexes.

*Plan.* `create` writes `ON [fg]` after the column list of a table (before
`WITH`), at the end of a key or unique constraint, and after the `WITH` of an
index. The read-back compares the field like any other, and **a changed
filegroup, on the table or on a key or index that stays, is refused by name**
(`FilegroupChangeRefused`): moving data between filegroups is a rebuild of the
object under the user's rows, and there is no design for it. That includes a
declaration that names none where the database has one, which is what an
existing database adopted before this change shows until it is pulled again.

*Formats.* Declarations gain a field: published schema set 107. State records it
(a snapshot is `deny_unknown_fields`): state 46. A plan carries the table, key or
index it creates, so a plan with a filegroup would be unreadable to an older
build: plan 76. A table with none writes the same bytes as before.

*Measured (SQL Server container, 2026-11-14).* An inline `ON [fg]` on a primary
key or unique constraint places that index on the filegroup. A clustered key
declared with `ON [fg]` carries the table's rows with it, so the clustered
object has no filegroup of its own. A nonclustered key or index declared
without `ON` sits beside the table's rows, and a heap reports the filegroup its
`ON` named. `sys.indexes.data_space_id` joined to `sys.data_spaces` (type `FG`)
reads all of these back, and a name with spaces or punctuation round-trips.

*Collation (review round 1, measured on a case-sensitive and a case-insensitive
database).* `sys.filegroups.name` is compared under the database's collation:
on a `_CS_` database holding `FGX`, `WHERE name = N'fgx'` finds nothing and
`CREATE TABLE … ON [fgx]` is refused (Msg 1921, `Invalid filegroup 'fgx'`),
while `ON [FGX]` works; on a `_CI_` database both spellings find it. So the
connected check does not apply a case rule of its own: the engine resolves each
declared name in the target database (`catalog::filegroups_named`), and what it
does not match is refused as missing, by name. The model still compares
filegroup names without ASCII case, which is right for the common
case-insensitive database (a pulled `FGX` and a declared `fgx` are one
filegroup there) and only wrong where a case-sensitive database holds two
filegroups differing only in case: a `_CS_` database accepts both `fgx` and
`FGX`, and the model cannot tell an object on one from an object on the other.
That is refused at plan instead of being left to go unseen: a declared name that
more than one filegroup has, once case is ignored, is refused with the reason.
The apply guard holds a planned nonclustered key's, unique constraint's and
index's filegroup to its `CREATE`, as it holds the table's rows (DEC-1774.1).

*The model's equality decides (review round 2, measured).* The engine's lookup
follows the database collation, which folds more than the model's equality
(ASCII case only). On a `Latin1_General_100_CI_AI` database holding `café`,
`WHERE name = N'cafe'` finds it and `ON [cafe]` places the table on it, but the
read-back is `café`, a name the model holds to be another, so the declaration
would plan a change forever. The connected check therefore accepts a found row
only if its stored name equals the declared one under `Filegroup`'s equality, and
otherwise refuses by name ("declared `cafe`, but the database's filegroup is
`café`; declare it as stored"); the lookup only confirms the filegroup is there,
for accent-, width- and kana-insensitive collations alike. The same equality
counts the twins: on a `Latin1_General_100_CS_AS` database holding `Éast` and
`éast`, SQL's `LOWER` folded the two into one and refused both, although the
model, like the engine, has two filegroups. Twins are counted in Rust with the
model's own function (`catalog::filegroups_alike`), so only `fgx` and `FGX` are
twins.

*An index is beside its rows by identity (review of the rebased head,
measured).* Pull wrote no `filegroup` for a nonclustered object whose name
matched its table's rows' under ASCII case. On a `_CS_` database holding `fgx`
and `FGX`, a table on one and its index on the other were taken for the same
place, the index's placement was dropped, and a later rebuild put it on the
table's. Both names come from the one catalog, which spells a filegroup one way
under every collation (on a `_CI_` database `ON [FGX]` reads back as the stored
`fgx`), so `own_filegroup` compares them exactly: that is right under each
collation, and the model's equality is untouched. Such a pair is still outside
what the model can hold (a name two filegroups share is refused at plan above),
and `validate` refuses a declaration whose index names the table's filegroup,
by the model's equality; so the pull now leaves that table out and names the
index and the filegroup, where it used to write a table that quietly lost the
placement. A second pull says the same and writes nothing new.

<a id="dec-1984-1"></a>

**DEC-1984.1. GIN is held over `tsvector` as well as `jsonb`, under a key-type list that carries each type's classes (#1984).**
A GIN index over a `tsvector` column is the ordinary full-text index. Measured on
16.15 and 18.6, identical: `CREATE INDEX .. USING gin (tsv)` is accepted,
`pg_get_indexdef` omits the class because `tsvector_ops` is the access method's
default for the type (`pg_opclass.opcdefault`), and it is the only GIN class there
is for `tsvector`. So the key is held exactly as a `jsonb` one under `jsonb_ops` is:
declared with the class left out, **refused when named** with the message
`jsonb_ops` gets ("is GIN's default for `tsvector`; leave the class out"), and read
back as no class. `unique`, `include` and `desc` stay refused on it, as on any GIN
index; GIN over `text`, `tsquery`, `inet` or an array of either type stays refused,
now naming both types.

The gate is a list, not one type. `MethodPolicy.key_type` and `default_class` become
`key_types: &[KeyType { base, default_class, classes }]`, so a class is read against
the type of the key it names: `jsonb_path_ops` is not a class for a `tsvector`, and
`tsvector_ops` is not one for a `jsonb` (`NotHeld`, with each type's own wording).
`classes` remains for a method not held by type (GiST's `inet_ops`). Declaration
and pull read it through `index_policy` (`key_type_of`, `class_problem`, `offered`),
so a type is admitted by both or neither. A part that gives a type a default class
the engine's own list does not hold (a package's, #2765) adds an entry, or a source
of entries, in that one place and in no reader.

Out of this slice and unchanged: GIN over an expression (`to_tsvector(..)`), GiST
over `tsvector` (held already as a typed column), and package-provided default
classes. A btree over a `tsvector` is as before.

Formats: published schema set 112, for the wording alone: the two descriptions of
`method: gin` in the declaration schema now name `tsvector` and its default class.
No saved plan or state changes, and no schema property or enum does.

<a id="dec-2448-4"></a>

**DEC-2448.4. EXCLUDE constraints: drop, replace and retire (#2448 PR C2).**
An exclusion has no uid, so its retirement is not a tombstone. The record is
`IdsFile.exclusions`, keyed by the owning **table's uid** and then the constraint's
name, and holds `was` (the canonical text of the definition retired), `reason`,
`operator` and `dropped_at`. The table's uid keeps it through a table rename or
move and keeps a new table of the same spelling from inheriting it; a table's drop
takes its records with it, and a state keeps only those of tables it holds. It is a
compatible evolution of identity version 1, like `moves`: `IdsFile` and the tree's
file are `deny_unknown_fields`, so a reader that does not know the section refuses
the file and never drops a record; the tree's layout `FORMAT` is unchanged. On disk
it is a section `exclusions` of the table's own file, keyed by name (the file is the
table), with the `_end` sentinel, placed after `rebuilds`; a dropped table's file
holds none, and a partition, which has no file, cannot hold one (an exclusion on a
partition is refused, DEC-2448.3). It is the one section keyed by a name a human
chose, so a name that starts with `_` is written with one more `_` (`_end` as
`__end`): otherwise a constraint named `_end` would write an object where the
sentinel's `true` belongs, and the reader would refuse the file the writer made. Every
other name is written as it is, and a key with a single leading `_` is refused, as no
writer makes one; the other sections are keyed by uids, which cannot spell the
sentinel. Merge is by record, so two branches retiring
different constraints both keep theirs and one retired two ways conflicts under the
table's uid.

`was` is `ExclusionConstraint::canonical_text`, the model's own compact JSON. A SQL
rendering would have to quote every name and expression to stay injective, which is
what a serializer already does, and a record that authorised two definitions because
their spellings met would be the one defect the text exists to prevent. It is the
declaration's own shape, so an auditor reads what was given up in the terms it was
written in. A later field that always serialises would stop old records matching,
which refuses a drop and never authorises one.

**The gate.** A constraint a declared table no longer holds is dropped only with a
record for *this* table, *this* name and a `was` equal to the before-definition
(`IdsFile::exclusion_retired`). It is asked twice, because it has two jobs. At
identity resolution it is a blocker, `DropExclusionNeedsReason`, from the removal
inventory against the baseline: the report names `pbps drop-exclusion TABLE NAME
--reason ""`, the finding id is `identity.drop-exclusion-needs-reason`, and the
prompt offers the drop and asks why. In the differ it is a refusal naming the same
command, so a plan built without that pass (a library caller, a saved plan's
rebuild) cannot drop one unrecorded. A rename is a drop and an add and needs the
record, which the refusal says. The table's own drop never asks: its intent covers
its parts. The differ asks it of the baseline's definition **as the baseline holds
it**, not of the copy the plan's column renames have rewritten for the comparison:
the record was made from the former, so a plan that renames a key or payload column
and drops the constraint is admitted by it, and the renamed spelling is no authority. Both asks use **one baseline**, the one
the differ compares: the snapshot's declared texts laid over what the engine read
(`Declared::overlay`), not the raw read-back. The engine respells an expression or a
predicate it stores (`'[)'` reads back as `'[)'::text`, `note = 'x'` as `note =
'x'::text`, `BETWEEN` as two comparisons, measured on 16.15 and 18.6), and the
record keeps the declaration's spelling, so asking the raw read-back refused a
correctly recorded retirement of a constraint pbps had created. A Git baseline
records nothing and the overlay leaves it as it is.

**The command** `pbps drop-exclusion TABLE NAME --reason WHY` is `Intent::DropExclusion`
and resolves like the other drops, except that the record keeps the definition, which
only the baseline holds once the declarations dropped it: it resolves against the
checked-in `HEAD` baseline (as `convert` and `rebuild-table` do) and records the
baseline's definition under the table's uid, found by uid so a rename in the same
revision does not hide it. With no baseline holding the constraint the intent is
unused and says so; repeated, it keeps its date; once the drop is applied the record
absorbs it. It has no `pbps intent` spelling, because a table and a name do not fit
the batch's pairs, and counts as no decision in a batch of the others.

**Replace and options.** A changed definition at one name is a replacement, two
changes (the old one's `from: Some, to: None`, then the new one's `from: None, to:
Some`), each in the ordering class its direction needs; it needs no record, because
the name keeps its logical member and the plan states the drop and the validation.
Only a difference in storage parameters leaves the constraint standing: `ALTER INDEX
.. SET/RESET` on the backing index, named by the constraint (`IndexPart::Exclusion`),
under the method's per-parameter verdicts and locks (DEC-2448.1, DEC-2448.2; measured
on 16.15 and 18.6: constraint and index oids and `convalidated` unchanged). A drop is
`ALTER TABLE .. DROP CONSTRAINT`, never `DROP INDEX` (2BP01). Risk is `destructive`
on a drop, `constraint` on an add, both on a replacement.

**Column drops.** A key column the plan drops is allowed where the same plan drops
that constraint (a recorded drop, or a replacement that states it): the engine's
silent loss of the guarantee (M16) is then a statement of the plan. Alone it stays
refused by name. A retype stays refused whatever else the plan says: it is the
teardown and restoration of PR D.

Formats: plan 80 (an older build does not know `IndexPart::Exclusion`), state 50 (a
snapshot embeds the identities), published schema set 114, which differs from 109 only
in its version: no published document names a plan part or an identity record. Ids
version 1 and the tree's layout version are unchanged; a file with no retirement
serialises exactly as before. SQL Server has no such constraint and refuses every
form by name.

<a id="dec-2449-2"></a>

**DEC-2449.2. BRIN's minmax-multi and Bloom classes, and the options a class takes (#2449 PR R2).**
`opclass_parameters:` is a mapping beside a key's `opclass:`, by option name, and the
model's `IndexColumn.opclass_parameters` (default empty, written only when set). It
is the key's, never the index's `storage_parameters`: the catalog keeps a class
option in the index relation's `pg_attribute.attoptions` of that key, aligned with
the key's position, and `pg_class.reloptions` holds none of it (measured on 16.15
and 18.6; the full `pg_get_indexdef` prints it as `int4_bloom_ops (k='v')`, and
the per-key `pg_get_indexdef(index, n, true)` does not). The pull reads
`attoptions` per key, as it already did to refuse it, and now holds it for the
classes below. A pull of any other class with options (a package's
`gist_trgm_ops (siglen=32)`, #2447) still leaves the index out and names it.

**The classes.** BRIN is held by key type now: `key_types` carries, for each of
the twenty column types R1 held, the default class (never written) and the engine's
other classes of its input type: the type's `*_minmax_multi_ops` and `*_bloom_ops`,
and `inet_minmax_ops` beside them for `inet` and `cidr`. `character` has only
Bloom, `text`, `character varying` and `bytea` only Bloom, and no minmax-multi
class exists for them. A column of another type stays refused with the advice to
index an expression. An expression key's type is the engine's to bind, so a class
on one is judged against every key type's (`expression_class_problem`): a held
class is let through, the type's default spelled out is refused as it is for a
column (the catalog reads it back as no class), and the engine refuses a class
that does not fit the type at apply. The class's family is told by its name's
suffix **only after** the class is one the policy holds, never for a name that
merely ends in it: a schema's `ext.int4_bloom_ops`, an unknown name and a
`range_inclusion_ops` take no options. The suffix stands for the engine's own
identity, which a live test reads: of the 72 built-in classes, exactly those with
`brin_bloom_options` as support function 5 end in `_bloom_ops`, exactly those with
`brin_minmax_multi_options` in `_minmax_multi_ops`, and each key type's classes are
exactly the engine's of its input type.

**The options**, with the bounds the engine states, each a value in one spelling by
the engine's own rules, so `040` (octal 32), `0x20` and `32` are one value and
`3.0e1` and `30` are one: `values_per_range` 8 to 256 for a minmax-multi class;
`n_distinct_per_range` -1 to 2147483647 and `false_positive_rate` 0.0001 to 0.25
for a Bloom class. Zero is a value of the first (measured). A value outside is
`22023` on the engine and a named load error here; `nan`, `inf`, a hexadecimal
real and an underflow are refused as shapes this model does not claim (the engine
takes `0x10` for a real, so such an index is left out of a pull and named, not read
as another value). An omitted option is the engine's default and an explicit
default is a pin that stays one, in the file, the plan, the state and the pull:
removing a pin is a change and a rebuild. No value is clamped, and no class is
replaced to make one fit. A YAML number is read from its text in the file
(`1e-2`, `32.0`), never through a float.

**Bounds do not prove a build.** A Bloom filter that does not fit fails the build
(`XX000`, "the bloom filter is too large") over rows, whatever the values: on an
empty table the same index builds. `n_distinct_per_range: -1` at the default
`pages_per_range`, and `false_positive_rate: 0.0001` at the default estimate,
fail over 2,000 rows and build with `pages_per_range: 1` or an estimate of 100.
The replacement is one transaction, so the failed apply keeps the old index and
its rows and records nothing. The model does not try to size a filter: the engine
is the only place the page size, the estimate and the rows meet, and the failure
is its own words.

**Changing one.** The engine has no in-place change of a key's options (`ALTER
INDEX .. ALTER COLUMN .. SET (..)` is `42601`), so a class, an option, or a pin
changing is the ordinary drop and add, which the differ already does for any key
that differs (the index is compared without its storage parameters, and the keys
include the options). A difference that also touches an in-place option, or
`pages_per_range`, is still one replacement carrying every final option, never an
`ALTER` beside it. A leaf index a partition declares for itself is adopted by its
parent's index whatever its class options, as it is whatever its storage
parameters (measured: a leaf at `values_per_range=32` is attached to a parent at
16 and keeps 32), so `adopts` does not compare them, and neither does the match an
ordinary table's attach plans against its parent's indexes (`attached`): an own index
declared over such a match is dropped before the attach and built after it, as any
adopted one is, and not left to become the parent's clone with the declared one
absent (#2923 review).

**Not here.** SQL Server refuses a key's class and so its options, before any
statement. A package's class for BRIN remains outside (no package provides one).
Imported physical geometry is not certified: an index changed natively without a
`REINDEX` reads as its catalog value (DEC-2449.1).

Formats: plan 82 (an older build rejects the key's field as unknown), state 51 (an
older snapshot truthfully holds no class options, and an older build rejects the
field), published schema set 116 (`opclass_parameters` in the declaration schema).
A key with no options writes the bytes it did, and a btree, GIN, GiST or BRIN index
without them is unchanged.

<a id="dec-2448-5"></a>

**DEC-2448.5. EXCLUDE constraints across the rebuilds that tear parts down (#2448 PR D).**
An exclusion constraint is one more part on the list every teardown and restoration
reads (`order::catalog::Part::Exclusion`), not a branch beside it: the catalog readers,
`Dependent::managed`, the weave's match, removal and restoration, the name slots and the
enum and domain rebuild's verdict each gain the one arm. The catalog names a function, an
enum or a domain's dependent through the constraint's **backing index** (measured on 16.15
and 18.6: `pg_depend` has a `pg_class` row for it, once per edge, and none for the
constraint), so the reader asks whether that index is `conindid` of a `contype = 'x'`
constraint and reports the constraint, in the engine's own words (`constraint x on table
t`), instead of an index nobody declares. Removal is `ALTER TABLE .. DROP CONSTRAINT`
(`DROP INDEX` of it is `2BP01`), restoration is the atomic native clause with the declared
definition and **no `USING INDEX` attach**: the index comes back owned by the constraint,
under the one name both share (`CREATE INDEX x` beside a constraint `x` is `42P07`, and the
name is free again after the drop, which the existing slot settlement already sees).

**Where each path ends.**
- *A function or module an expression or predicate calls* (measured: `DROP FUNCTION` is
  `2BP01 constraint x on table t depends on function`): the validate refusal of DEC-2448.3 is
  lifted, since the plan now holds it; the weave drops the constraint before the module's
  drop and adds it after the module's create; the ordering pass that moves an addition behind
  the function it calls already read a `SetExclusion`.
- *An enum or domain rebuild*: a constant of the old type in an expression or predicate is
  refused by the engine at the retype (`42883`), so, like a check and an index, the plan must
  drop and restore it or the rebuild is refused by name; an exclusion that only holds the
  column is not a dependent of the type.
- *A retype, an enum's retype step or a generated expression change of a column a standing
  exclusion holds*: measured, the engine rebuilds the constraint and its index in place
  (new oids, an exclusive lock), and a rebuild the rows refuse fails the statement whole
  (`could not create exclusion constraint`), with the old one standing. DEC-2448.4 refused
  it as a rebuild no plan states; the differ now states it, as the drop and the add of the
  declared definition beside the column change (`destructive` and `constraint` risks, the
  classes that put the drop before the column change and the add after it), unless the plan
  already drops or replaces that constraint. A column drop keeps its rule. On 16
  `SET EXPRESSION` does not exist, so the existing pre-17 refusal stands.
- *A physical table copy*: the only one is the partitioned rebuild, and an exclusion on a
  partitioned table or a partition is refused until PR E, which also owns the rebuild's
  recipe; D adds nothing there, and `Part::Exclusion` stays unmapped in the partition
  closure's reader so that nothing restores one unseen.

**Parameters ride on the restoration.** Whichever path restores an exclusion (the differ's
own pair, the weave, a plan that drops and adds it), the add carries the declared storage
parameters, so the one normalization that drops a parameter edit of a rebuilt index
(`drop_parameter_changes_of_rebuilt_indexes`) reads an adding `SetExclusion` as it reads an
`AddUnique`. Left in, the `ALTER INDEX` would name the backing index between the teardown
and the restoration, where it does not exist. With no restoration beside it, the edit stays.

**Judged like an index.** `ADD ... EXCLUDE` evaluates the constraint's key expressions and its
predicate over the stored rows as the deployment role, as an index build does, so lifting the
validate refusal made the routine they call a deployment-role execution. An exclusion add (the
declared one and the restoration) is therefore a table expression of the same kind as an index
(DEC-2563.4): `table_expressions::carries` reads an adding `SetExclusion` that holds an expression
key or a predicate, emission sets `Statement.introduces`, and the one binder judges it with the
owner-trust, fixed-search-path and pin checks of the index path, its keys and predicate labelled
as the index's are. A key of plain columns with no predicate carries nothing. No pre-flight probe
evaluates an exclusion (its own add is the one evaluation), so `probed` is false. Before this,
master's validate refused only a routine the project declares; an exclusion calling a routine the
project does not declare was admitted with no judgement, which the same arm closes.

**A failed replacement rolls back** with the apply: the old constraint, its definition and
the rows stand, the ledger holds a `failed` entry and no state (measured on both engines: a
conflicting add after the drop in one transaction leaves the dropped constraint back).

Formats: none. `SetExclusion` is plan 73's kind, no snapshot, identity or published document
names the list, and the published schema set is unchanged.

<a id="dec-2448-6"></a>

**DEC-2448.6. A partitioned parent's EXCLUDE on PostgreSQL 18, and the seam that carries the rest (#2448 PR E1).**
Measured on 16.15 and 18.6 (`~/gate2448e/m`, the probes of this entry):

| Rule | Engine |
|---|---|
| A parent's exclusion | 16 refuses every form, `0A000 exclusion constraints are not supported on partitioned tables` (`ALTER TABLE ADD`, `CREATE TABLE (EXCLUDE ..)`, a B-tree one alike). 18 takes it. |
| Key coverage | Every partition-key column must be a **plain key** column excluded with an equality: missing, in `INCLUDE`, under a cast or expression, or with `<>` is `0A000 unique constraint on partitioned table must include all partitioning columns` or `cannot match partition key to index .. using non-equal operator`. A partition key with an expression is refused whatever the exclusion says. The same for RANGE, LIST and HASH, and for each column of a composite key. A column that is not a partition key takes any exclusion operator. |
| Catalog | The parent holds a `relkind 'I'` index and a `conparentid 0` constraint; each partition, a DEFAULT one and one created later included, holds a clone (`conislocal f`, `coninhcount 1`, `conparentid` the parent's, its index attached through `pg_inherits`) under the engine's name `<leaf>_<keys>_excl`. Parameters, predicate and timing are copied to it. A clone cannot be dropped alone (`42P16`, `2BP01`), and the parent's drop takes every clone. |
| `ONLY` | `ALTER TABLE ONLY parent ADD .. EXCLUDE` is accepted and leaves the parent's index **invalid** with no clone; the reader already leaves an invalid index out by name (`indisvalid = false`). `NO INHERIT` is `0A000`. |
| Options | `ALTER INDEX parent SET` is `42809`; on a clone it is accepted. An option edit of a parent's exclusion is therefore a replacement whose add carries the final options, the rule DEC-2449.1 states for an index. |
| Adoption | A partition's own exclusion is taken as the parent's clone on `ATTACH` and on a parent's `ADD` over a standing partition, and not by `CREATE TABLE .. PARTITION OF (CONSTRAINT ..)` nor when it is added to an already cloned partition. What decides is the method, the keys in order with their operators, the `INCLUDE` columns and the predicate; **not** the timing, the storage parameters or the name. The adopted one keeps its own name and reads as a clone, and the parent's drop removes it. |
| Detach | The clone becomes the partition's own, under the engine's name. |
| Rows | A cross-partition `UPDATE` and an insert through the DEFAULT partition are checked by the clone of the landing partition (`23P01`); a parent's `ADD` over rows that collide in one partition fails whole (`23P01`). |
| Names | The parent's constraint name is a schema relation name: an own constraint of that name is `42P07`. A clone takes a free name by itself when its name is held; an own constraint added **after** under a clone's name is `42P07`. |

**What is held (E1).** `exclude:` of a table with `partition_by` is validated (`validate`) against the
coverage rule offline, as the engine's, and otherwise as an ordinary table's exclusion: the same change
(`SetExclusion`), risks (`constraint` on an add, `destructive` on a drop), ordering classes and
retirement, which is keyed by the **parent's** uid as any table's. The differ takes it on a standing
partitioned parent in the list of changes a parent takes (DEC-1688.1, DEC-1689.1), refusing by name an
add that lacks the key (`holds_key_with_equality`, one predicate with validation) or that a
partition's own exclusion could be taken for (`adopts_exclusion`, the engine's rule above, the one
predicate the differ, the attach path and validation are to share), and plans an option edit as a
replacement. `before_its_partitions_indexes` orders a parent's added exclusion ahead of an own one it
could adopt, as it does an index. PostgreSQL 16 is refused by name before any statement:
`generation_support`, the connected check that asks the server what a plan needs of it and that apply
also runs, reads `server_version_num` (`partitioned_exclusion`, as `roles::unsupported_permissions`
does for `maintain`), so a saved plan is checksummed as any other and applying it to a 16 server
fails there and not halfway.

**Refused by name in E1, lifted by E2 (DEC-2448.7), and why each stood.**
- **A partition's own exclusion** (`partition_of`): `validate` refused it, and the pull left its tree
  out. The declaration could not say it (a partition entry had no `exclude:`, which needs the
  published schema set), and `validate_partition` had no parent to check an own one against the
  parent's: the adoption above would make the declared guarantee vanish with the parent's.
- **A detach of a partition of a parent that holds an exclusion**: the clone becomes an own constraint
  under the engine's name, which `DetachedKind` could not name, and the plan wire had no kind for it.
- **A `RebuildPartitionedTable` of a tree that holds one**: the recipe builds a parent's index and its
  clones by name (`PartitionIndexDefinition`), and held none for an exclusion. Both refusals named
  #2448, the PR that carried them; neither was a deferral.
- **An attach** of an ordinary table to a parent that holds one is the engine's: it builds the clone
  over the rows and refuses a conflict whole. An ordinary table's own exclusion was not declared on a
  partition, so none was adopted from it.
- **Nested partitioning** stays outside the model (STATUS); the key rule above is the root's, and the
  engine's per-level measurement (each level needs its own partition key) is the reason a later PR must
  ask it of every level.

**Seam.** E1 is this entry. E2 is the partition's own exclusion (reader, declaration, `validate_partition`
against its parent's, the attach shape, the own part of a rebuild, a record for its drop in the parent's
ids file) and the detach and rebuild of a parent's: DEC-2448.7. It needs the published schema set and the
ids section, and no plan or state number: #2412 PR 2 takes the next plan and state numbers and after it no
PR writes either before the first release.

Formats: none. `SetExclusion` is plan 73's kind, the snapshot already holds `exclude` for any table,
the published documents name no part of this, and the ids file is the parent's own.

<a id="dec-2963-1"></a>

**DEC-2963.1. A table that replaces every column adds before it drops the last (#2963).**
The classes drop a column (class 5) before they add one (class 8), so `t(a)` to `t(b)`, a new
column identity, wrote `DROP COLUMN a` and then `ADD COLUMN b`. Measured: SQLite refuses the first
(`cannot drop column "a": no other columns exist`, and a generated column is not one that stays),
and SQL Server 17.0.4075.5 refuses it with Msg 4923 (`the only data column`; a computed column is
not a data column, before or after it is added). PostgreSQL 16.15 and 18.6 allow a table with no
column, and the add-first order gives the same table there: the same `attnum`, the same rows, the
same defaults and identity values, the same refusal of `NOT NULL` with no default over rows.

**The rule.** On an engine whose `Dialect::refuses_dropping_last_column` is true (SQL Server and
SQLite; default false, so PostgreSQL's plans are byte-identical and a test pins them), a table
that keeps no baseline column (by uid: a renamed column is a kept one) and adds an ordinary column
puts **one** drop behind **one** add. Every other drop and add keeps its class position, and a
table that keeps a baseline column keeps today's order exactly. Generated and computed columns are
in neither set. One function chooses the pair, `pbps_dialect::last_column::replacement`: the
differ moves the drop by it (`order::last_column`, a pass after the sort, inside `diff`, so a
release build orders by it too) and each engine's `engine_effects` requires the add before the
drop by it, so the audit verifies the order by the rule that made it. The requirement is on the
moved drop only: a requirement on every drop would contradict the drop that has to precede an add
that takes its name.

**The pair.** The drop is the baseline's last ordinary column that no add takes the name of, else
its last column. The add is, among the adds the drop's name is not taken by, one whose name equals
no baseline column's in any ASCII case if there is one, then the last in declared order (or the
last before the add that takes the drop's name, which then follows the drop, so the declared order
holds wherever it can). Equal names are those equal under the dialect's own `fold_ident`.

**The pair has to be one the engine performs.** At the moment the add runs, the only baseline
column still standing is the drop. SQL Server holds one IDENTITY column per table (Msg 2744, the
rule `pbps-mssql` `validate` already states; SQLite declares no identity column, and PostgreSQL is
not on this path), so a drop that is an IDENTITY column is never paired with an add that is one.
That add (the table has at most one) **follows the drop**, as the add that takes the drop's name
does: `Replacement::Order` carries both as `follows`, the differ moves each behind the drop, and
the add's `engine_effects` requires the drop's column gone. When the drop is an IDENTITY, the
pair takes another add; when it has none, another drop (the preference order above, among the
valid pairs only). The add of a non-IDENTITY drop is not restricted.

**What no order performs, and what is not refused.** A table that keeps no column and has no
valid pair: the only column replaced by one of the same name (dropping first leaves no column,
adding first repeats the name), or an IDENTITY column replaced by an IDENTITY column with no other
add to go first (adding first holds two). It is refused when the plan is made
(`LastColumnReplacementUnorderable`, with the reason `Block::SameName` or `Block::Identity`),
naming the table and the column, with the way out: keep the existing column, or make the change in
two revisions, with a column of another kind or name between. No temporary name is written, as
for a rename cycle (DEC-541.1).

Names that differ only by case are **not** refused, and no collation setting is added. A database
may be case-sensitive, where `a` and `A` are two names and the plan is valid, and a plan made
offline does not know the collation (the reasoning of DECISIONS 474). So only names equal under
`fold_ident` are the unorderable class (on SQL Server that is exact equality; SQLite folds ASCII
case, so there `a` and `A` are one name and are refused alike). A pair that differs only by case
is ordered add first: a case-sensitive database takes it, and a case-insensitive one refuses the
add with its own duplicate-name error (Msg 2705, measured), atomically, with the table as it was.
The preference for an add that equals no baseline name in any case is what keeps that refusal for
the plans with no better pair.

Formats: none. No change, plan or state kind is added; the order of changes in a plan moves and no
wire field does.

<a id="dec-2448-7"></a>

**DEC-2448.7. A partition's own exclusion, and a parent exclusion's detach and rebuild (#2448 PR E2).**
Measured on 18.6 and 16.15 (`~/gate2448e2/m`, `f1.sql` and `f2.sql` here, `e1`-`e6` of DEC-2448.6): a
partition's own exclusion is held on **both** engines (`conislocal`, `coninhcount 0`, `conparentid 0`,
backed by an unattached index); only a parent's is 18's.

| Rule | Measured (18) |
|---|---|
| Detach | The clone becomes the partition's own in place: `conislocal t`, `coninhcount 0`, `conparentid 0`, under the engine's name `<leaf>_<keys>_excl`, with the parent's timing, parameters and predicate, enforcing at once. `DETACH ... CONCURRENTLY` is `0A000` beside a DEFAULT partition, as for any detach. A re-`ATTACH` takes it back as a clone. |
| Attach | An own of the parent's shape is adopted under **its own name**, keeping its own timing (`a_own`, deferrable, `coninhcount 1`); one that differs (here by `INCLUDE`) is kept beside a new clone; a table with none gets a clone built over its rows (E1). |
| Rebuild | `ALTER TABLE ONLY parent ADD CONSTRAINT .. EXCLUDE ..` leaves the parent's index invalid with no clone; `ALTER TABLE leaf ADD CONSTRAINT <clone> EXCLUDE ..` followed by `ALTER INDEX parent ATTACH PARTITION <clone>` makes the leaf's constraint the parent's clone (`conislocal f`, `coninhcount 1`, `conparentid` set) and the parent's index valid, as a unique constraint's recipe does. A partition created afterwards gets its own clone, and the parent's drop takes every clone. There is no `USING INDEX` form, so the leaf's constraint is added whole. |

**What is held.**
- **Reader.** `partition_tree` admits a leaf's own `x` row (local, `coninhcount 0`; a clone has a
  `conparentid` and was always skipped), and the partition pass reads it through `add_exclusion`
  with the parent's columns lent, as it reads an own index, with its index's parameters. An adopted own
  reads as a clone and is not the partition's; an `ONLY`-built parent is refused by name as in E1.
- **Declaration.** `PartitionEntryDto.exclude` is `ExclusionDto`, converted by `convert_exclusions` and
  written by `render_exclusions`; the published schema set's fingerprint moves, its number does not (DEC-2412.3). `validate_partition` runs the
  exclusion validation with the parent's columns lent and refuses an own that `adopts_exclusion` its
  parent's (the engine would make it a clone that goes with the parent's, as #1632 holds for a foreign
  key), and an own check or foreign key named as its parent's, or an own exclusion named as its parent's
  check or foreign key (a constraint name is per table, and those clones keep it); an own exclusion named
  as its parent's exclusion is refused only in the parent's schema, as a relation name, by the whole-schema
  check, since the parent's clone takes a generated name in the partition's schema (measured,
  cross schema it is free, on 18.6 and 18.7; #2989). A partition
  read back whose own the engine kept apart from an equal parent's is refused by `validate` as the
  foreign-key twin is: the declaration cannot say a state the engine only reaches by order.
- **Differ.** A standing partition's own exclusion is its own change (`SetExclusion`, and
  `SetIndexStorageParameters` on `IndexPart::Exclusion`, which `ALTER INDEX` takes on a leaf);
  a created partition's exclusions are the separate changes after its `CREATE` (DEC-2448.3). A
  parent's new exclusion is refused over every own the parent's would adopt, whether the own stood before
  the plan or the plan adds it, consistent with the declaration rule above; the same-plan order the
  engine allows is #2992's. An own the plan drops or replaces is not refused: `before_its_partitions_indexes`
  gives the parent's add an edge from each removal of an own it would adopt, so the drop runs first (the
  engine refuses it as `cannot drop inherited constraint` after the add, measured on 18.7); a partition
  index's drop is class 2 like the exclusion's and stays as it was.
  The attach shape refuses a table's own that the parent's takes, naming the remedy (drop it in an earlier
  plan), keeps every other, and compares it with the declaration.
- **Detach.** `DetachedKind::Exclusion` names the clone by its parent's constraint, found through
  `conparentid` before the detach and renamed as a constraint to the declared name (a constraint rename
  renames its index), claimed against a relation and a constraint as a unique constraint's is. The
  declaration of the detached table must hold the clone by definition, and the partition's own as it
  stands. E1's refusal is lifted.
- **Rebuild.** A partition's own exclusion is an own part of the replacement (`Part::Exclusion`, restored
  after the copy), and the dependency reader maps `contype 'x'` to it. A parent's is a
  `PartitionIndexDefinition::Exclusion` recipe: the parent's alone, then each leaf's whole under the name
  the engine would choose (`clone_name`, label `excl`, from the keys and `INCLUDE` columns, or the
  recorded spelling of an unchanged expression key), then the attach. The slot, effect, pin and risk
  mechanisms treat it as a key's recipe. E1's refusal is lifted. Every statement of a recipe, a leaf's
  too, runs on the PARENT's `search_path`: the apply-time vet judges the parent's key expressions and
  predicate as bound there and only the first statement carries it, so a leaf statement on a cross-schema
  leaf's own path would bind an unqualified call to a routine nothing vetted (measured on 18.6: the decoy
  ran as the deployer, then the attach refused the mismatched index; #2989), the same for an index
  recipe. A created replacement table that a
  rebuild copies into is seeded, so its own exclusion keeps the `constraint` risk (it checks rows).
- **Retirement.** A leaf's drop is recorded under the leaf's uid, which the in-memory ids already
  allowed; on disk it sits in the parent's file, in a new section `partition_exclusions` keyed by the
  child's uid then the constraint's name, as `moves` sit there (DEC-2448.4's precedent). The layout number
  stays 1 and the mapping's too: an old reader refuses the unknown section (`deny_unknown_fields`). A
  record whose uid is not a live child of the file's table is refused as misplaced, and `pbps ids`
  merges it as a record of its own. The section is one line per (child, constraint), the key
  `<child uid>/<name>`, as `exclusions` is one per name, so a text merge and `pbps ids` both keep two
  branches' retirements of different constraints of one child, and a conflict is a same (child, name) that
  differs, named by the child. The section is unreleased, so its layout changed without a new number.
  A rebuild moves a table's records to its replacement of the same name, and a source table with no
  namesake hands them to the approval's `Rebuild.exclusions` (omitted when empty, so no layout number
  moves), which a withdrawal restores exactly.

**Open, not fixed here.** A parent's `DROP COLUMN` of a column an own exclusion of a partition keys on is
dropped by the engine silently; the hazard check of DEC-2448.5 reads the changes of one table and does not
see it. The same gap exists for a partition's own index; it is named, not decided.

Formats: the published declaration document gains the entry's `exclude:`, which moves the set's fingerprint
and not `SCHEMA_VERSION`, no archive being added before the first release (DEC-2412.3); the ids layout
gains a section and keeps its numbers. No plan or state number, as DEC-2448.6 said: `DetachedKind` and
`PartitionIndexDefinition` gain a variant each without one.

*Amended by [DEC-1671.1](#dec-1671-1): a standing own exclusion is rebuilt
around a parent's new one, and one an attach might make a clone is dropped
before it.*

*The open item is closed by [DEC-2990.1](#dec-2990-1).*

*Superseded in part by [DEC-3108.1](#dec-3108-1): a declared own exclusion
equal to its parent's is accepted, and one the plan adds is built after the
parent's.*

<a id="dec-2961-1"></a>

**DEC-2961.1. An expression key's operator class decides adoption, as a column key's does (#2961).**

`adopts` and `adopts_exclusion` compared a column key's class but matched any two expression keys,
whatever their classes. So a parent's new index or exclusion was refused by name over a partition's own
under another class, which the engine would not adopt.

Measured on 18.6, for a new parent index over a standing partition's own index, and for a parent's
exclusion over a partition's own exclusion:
- the same expression under another class is not adopted: the engine builds a clone and the own stays
  local;
- under the same class it is adopted;
- under no class on either side it is adopted.

The class is compared because, unlike the expression's text, it has one spelling on both sides. Absent is
the default: a declaration may not spell the default (`DefaultSpelledOut`), and the catalog reads it back
as none (DEC-2449.2). So the expression arm is as sound as the column arm.

Still matched whatever their text (DEC-1545.1), now acceptance cases of #1671, which rehearses them with
a resolver and refuses them by name without one:
- the expression itself and the predicate;
- a column key against an expression key;
- an expression key's collation, which the model does not hold (`IndexColumn::collation`).

*Amended by [DEC-1671.1](#dec-1671-1): these cases are planned without a
resolver, by dropping the own first; a rehearsal only saves the rebuild.*

<a id="dec-1671-1"></a>

**DEC-1671.1. A plan drops every own index, key and exclusion that a parent's
might take, and predicts no adoption (#1671).**

PostgreSQL adopts a table's own index, key or exclusion as the clone of a
parent's when it attaches the table, and a standing partition's own when the
parent gains one. It decides from facts the declared model does not hold:
operator families and collation oids, parse trees, constraint kinds and the
order the indexes were made in. #1642 predicted it, and each review round found
another rule the prediction missed. The maintainer decided on 2026-11-26 that
the plan predicts nothing and refuses nothing for it: it drops what might be
adopted, lets the engine build the clones, and adds back what is declared. The
resolver's rehearsal (the later parts of #1671) only saves the rebuild of an
own the engine is shown to adopt. It is never needed to plan.

**The loose match** is wider than the engine's comparison, so no rule of it is
predicted.

- `may_adopt`, a parent's index over an own one: the same uniqueness, the same
  number of keys, and at each position the same column name, two expressions,
  or a column and an expression that may read it. Method, direction, class,
  collation, class options, predicate, `INCLUDE` and storage parameters are
  ignored.
- `may_adopt_exclusion`: the same number of keys, and the same rule at each
  position. Operators, method, predicate and `INCLUDE` are ignored.

It asks only what the engine asks too, where the model can answer: uniqueness,
the number of keys, and which column a column key is. Two expressions match
whatever their text, which only a parse could compare.

**A column against an expression** matches where the expression may read the
column, by the dialect's column scan
(`Dialect::generation_may_read_column`), the one an exclusion's keys and an
index's input columns are asked of. It reads identifiers by the engine's quoting
and folding rules, a Unicode-escaped one as the name it spells, leaves literals
and comments out, and over-approximates: a call or a field of the same name
counts (DEC-1316.1). The engine stores some expression keys as column keys,
measured on 16.15 and 18.6 on
`t (m integer, s text, "Q" integer, v varchar(10))`, the same on both
(`~/gate1671/m1671expr.sql`):

| Expression key | Stored as | The scan against that column |
|---|---|---|
| `(m)`, `((m))`, `(t.m)`, `(x.t.m)`, `("x"."t"."m")`, `(M)` | the column `m` | matches |
| `(m::integer)`, `(CAST(m AS integer))`, `((m)::int4)`, `((m::integer)::integer)` | the column `m` | matches |
| `(s::text)`, `(v::varchar(10))` | the column | matches |
| `(s collate "C")`, `((s::text) collate "C")`, `((s collate "C")::text)` | the column `s`, with the collation | matches |
| `("Q")` | the column `Q` | matches |
| `(int4(m))`, `(pg_catalog.int4(m))`, `(text(s))`, `(TREAT(m AS integer))`, `((t).m)`, `(U&"m")`, `(m /* c */)` | the column | matches |
| `(m::bigint)`, `(m::bigint::integer)`, `(v::character varying)`, `(+m)`, `(coalesce(m))` | an expression | matches, over-approximating |

Every spelling stored as a column names it in its code, so the scan is a
superset of the engine's reading without predicting it. An expression that does
not read the column, naming it only in a literal or a comment included, is no
match, so one expression index of a parent's does not drop every own index of
one key.

**An attach.** For each index of the parent's, its candidates are the table's
own indexes that `may_adopt` it.

- **The certain case is kept**, since nothing in it is predicted: a lone
  candidate, of no other index of the parent's, equal to it (storage
  parameters, direction and class options aside, as DEC-1545.1 and DEC-2449.2
  measured), with no expression and no predicate, under a name the declaration
  gives no index of the partition's own, and with no key or unique constraint
  that is a candidate too. It is left to be adopted under its name.
- Every other candidate is dropped before the attach, and one the declaration
  keeps is added after it.
- An own index that is no parent's candidate stays the table's own, expression
  and filtered indexes included, which DEC-1545.1 dropped whatever they were.
- The table's primary key or unique constraint whose index (a plain unique
  B-tree over its columns) some index of the parent's `may_adopt`s is dropped
  before the attach. One that is not its parent's is still refused by name.
- Where a column rename meets the attach (DEC-2296.12), the parent's index is
  asked as the plan found it and as it leaves it, and one the rename touches is
  never the certain case.
- An own exclusion some exclusion of the parent's `may_adopt_exclusion`s is
  dropped before the attach, where the declaration keeps it (it is added back,
  as a replacement is, with no record) or where its retirement is recorded.
  Otherwise it is left on the table for `diff_exclusions` to refuse: a drop
  needs recorded intent, and this one is no way past that.
- A foreign key into the table is already refused by name ("nothing references
  a partition yet"), so an attach drops no key that one references.

**A parent's new index or exclusion** over partitions standing on both sides of
the plan: every own one of theirs that it might take, as the plan's renames
spell it, is dropped and added again as declared, but for a referenced unique
index (below). One the plan already drops or replaces is left as it is. One the declarations no longer hold is dropped by the
ordinary comparison, or for an exclusion refused without its record. Indexes are
rebuilt before the foreign keys over dropped unique ones are recreated.
Exclusions are rebuilt after `exclusion_hazards`, whose restatement of a
parent's exclusion around a column change is an addition too.

**Order.** The drops sort in class 2, ahead of every addition. A parent's
exclusion now sorts first in class 13 as its index does, so the order the
resolver's schedule starts from has it ahead of the partitions'.
`before_its_partitions_indexes` asks the loose match: a parent's addition goes
ahead of every partition addition it might take, and after every removal of an
own exclusion it might take.

**Still refused**, where nothing can be moved out of the way:

- an own index of a partition the plan creates, that the parent's new one
  `adopts`: it is built with the partition, before the parent's;
- an own exclusion the plan adds, on any partition, that the parent's new one
  `adopts_exclusion` (DEC-2448.7; the order the engine would allow is #2992);
- a declared own exclusion equal to its parent's, at load, as before: a
  declaration error and no adoption question;
- a standing own unique index a foreign key references, that the parent's new
  one `adopts`, naming the key (below);
- the partition-key rules, `strategy: online`, and a check under a name a
  partition holds as its own.

A partition declares no primary key, unique constraint or replica identity, so
a parent's addition meets none (P1).

**Cost.** Each own the engine would have adopted at an attach is built once more,
as the engine's clone. Each own rebuilt around a parent's addition is built
again beside the clone, among them owns the engine would have left standing:
one under another method, predicate, class or `INCLUDE` list, any expression
under a parent's expression, and a column a parent's expression reads. So
`(lower(s))` over the parent rebuilds a partition's index on `s`: the price of
not predicting that `(text(s))` is the column `s`. A column no expression of
the parent's reads is left alone. The plan shows every drop under its usual
risk.

**A referenced own unique index is never rebuilt.** A foreign key may reference
a standing partition's own unique index; no attach meets one, but a parent's
addition does. Measured on 16.15 and 18.6 (`~/gate1671/m1671fk.sql`), the
parent adding `UNIQUE INDEX (k)`:

| Statements | Where the key ends |
|---|---|
| F1: drop the key, drop the own, add the parent's, add the own, add the key | on the parent's clone, the older index |
| F2: add the parent's alone, over an equal own | the own is adopted, the key then on a clone |
| F3: add the parent's alone, over an own with `INCLUDE (m)` | not adopted; the key stays on the own |

A key on a clone is one the reader leaves out, so a rebuild (F1) writes a plan
whose apply refuses and rolls back. So an own unique index, with no predicate
and no expression, whose columns a declared foreign key into the partition
names, in any order, is left as it stands. Where the parent's `adopts` it (F2)
the add is refused by name, with the key, and otherwise (F3) it is planned.
For a referenced own only, the exact predicate is therefore still trusted, as
the remaining refusals trust it. Which of several such indexes a key is bound
to is not in the model, so each is taken as referenced. A key the plan drops
holds nothing, and its own is rebuilt.

**Open: a foreign key the declarations do not hold.** The differ cannot see an
unmanaged table's key into a partition, so it rebuilds the own it references.
Measured on 16.15 and 18.6: a connected plan then refuses at its drop-blocker
check, naming the key, and writes no plan. For an own the engine would not
adopt (F3) that refuses a plan which, rebuilding nothing, would apply. Reading
the catalog for it is not decided here.

Amends DEC-1545.1's drop rules and its refusal of an own exclusion, the
adoption refusals of DEC-1688.1 and DEC-2448.7 for standing owns, and
DEC-2961.1's cases left to a resolver, which are now planned without one.

Pinned by `an_attach_drops_each_own_index_and_key_a_parents_index_might_take`,
`an_attach_meeting_a_parents_column_rename_matches_its_index_under_both_names`,
`an_attached_tables_own_exclusion_the_parents_might_take_is_dropped_before_the_attach`,
`a_partitioned_parents_indexes_change_and_a_partitions_own_is_not_taken`,
`a_parents_new_exclusion_rebuilds_a_standing_own_and_refuses_one_the_plan_adds`,
`an_expression_key_matches_a_column_it_may_read`,
the ordering pass's tests in `dependents.rs`, and on 16 and 18 by
`support/loose_drop1671.rs`.

*Amended by [DEC-1671.2](#dec-1671-2): with a resolver selected, an index, key
or exclusion of an attached table that the scratch's engine takes is no longer
dropped.*

*Amended by [DEC-1671.3](#dec-1671-3): the plan says on each loose drop, and on
the add after it, which of the parent's may take the index.*

*Amended by [DEC-3100.1](#dec-3100-1): a parent's primary key and unique
constraint over the same columns contest the attached table's keys over them.*

*Superseded in part by [DEC-3108.1](#dec-3108-1): of the "still refused"
cases, an own index of a created partition, an own exclusion the plan adds and
a declared own exclusion equal to its parent's are planned.*

<a id="dec-1671-2"></a>

**DEC-1671.2. With a resolver selected, an attach keeps each index, key and
exclusion of the table that the engine takes, and apply holds both relations to
what was read (#1671; amends DEC-1671.1).**

**Context.** DEC-1671.1 drops every own index a parent's might take, so an
attach builds again what the engine would have adopted. The engine takes, for
each index of the parent's in the order they were made, the first of the
table's in that order which it holds equal and which nothing has taken. The
comparison is of bound expressions, and the model holds neither those nor the
order. The maintainer decided on 2026-11-26 to ask an engine for those who
select a resolver (option A), in three parts:

- **Part 2a:** the rehearsal, for the plain indexes of an attached table,
  expression and partial ones included.
- **Part 2b:** its keys and exclusions.
- **Part 3:** a parent's new index or exclusion over standing partitions.

Without a resolver, and whenever the rehearsal gives no answer, the plan is
DEC-1671.1's, change for change.

**The question** comes from the plan made without an answer, so the two share
one rule: for each attach, the indexes, keys and exclusions it drops of the
attached table that an index or constraint of the parent's might take, each
named by its index. An exclusion is among them only where its retirement is
recorded: a declared one has a declared name, and any other is the refusal
DEC-1671.1 leaves. One under a name the declarations give to a relation of that
schema, or to anything of the table's own, is dropped whatever the engine says,
as is one that nothing of the parent's might take; the rest may be left to the
attach. No attach is asked about when:

- the plan is refused;
- the attach meets a pending parent shape (DEC-2296.12);
- the plan renames a table, a column or a type, renames or rebuilds an enum or
  rebuilds a domain, moves or updates an extension, or alters or drops a
  function: a definition can print or bind otherwise by the time of the attach.
  What calls a function is also taken down around its change, an index left
  standing among it. This is `adoption::unsettles`, the predicate admission
  refuses a record by;
- the plan drops a primary key of the table's that the base holds no name for,
  which a rehearsal could not leave out. A read of the database names every
  key.

**The read.** With a resolver selected, the connected read fetches both
relations in the statement that reads the catalog (DEC-423): their columns, the
partition key, and each index's `pg_get_indexdef`, `pg_get_constraintdef` and
validity in object-number order, under the canonical path. A relation the
catalog does not hold, one with no index and a read that fails stay three
different things.

**The rehearsal.** The scratch compiles the base's declared types and
functions, no table or view. In one transaction, rolled back, it makes both
relations empty, replays the indexes and constraints of both in the order they
were made, less those of the table's dropped whatever it says, each as one
statement (DEC-2354.3), attaches the table as the `DEFAULT` partition, and reads
`pg_inherits` and each taken index's `conparentid`. One attach can answer
wrongly, so it is repeated without each of the asked ones that was taken so
that it cannot be kept:

- **mixed**: the index inherited and the constraint on it still the table's own,
  which a unique index of the parent's does to a key's or unique constraint's;
- **crossed**: taken by one of another kind. PostgreSQL 16 gives a primary key
  to a unique constraint of the parent's, and the other way round.

Without that one the engine may take another the same way, so the rounds go on
until none is taken so, and the answer is what the last round took. A mixed
primary key does not show: the parent's own key then finds none of the table's
to take, builds a second one, and the engine refuses the attach. So a refused
attach is repeated without the table's key, where it is one of those asked
about. Every further round leaves out at least one more, so the rounds end, and
the last one holds what the target will hold at the attach, and beside it only
what nothing took, which changes no choice. Only what a round itself made is
read as the table's: the engine may give a copy it builds the name of one left
out. Any other failure, an invalid index on either relation among them, is no
answer. Only a scratch cleanup that cannot be confirmed fails the plan.

**The answer** reaches the differ in `Hints`, and is used only where it agrees
with the question the differ asks itself: one answer for the table's identity,
the same parent, the parent's indexes, keys and exclusions exactly the base's,
each of its kind, every candidate among the table's and of the kind the base
holds, and each one kept a candidate taken by one of the parent's of its own
kind, no two by one. A kind is plain (no constraint), primary key, unique or
exclusion. A kept one loses its drop and nothing else changes.

**The record.** `AttachPartition` then holds `rehearsal`, only when something
is kept: the parent's indexes and the table's, each list in object-number order
with every index's name, `pg_get_indexdef` and, under a key, unique or
exclusion constraint, `pg_get_constraintdef`; and `kept`, each of the table's
indexes, keys and exclusions the plan leaves standing, by its index's name, with
the parent's index the engine gave it to.
It is not `ResolverEvidence` and is not sealed (DEC-2354.1): apply checks it
against the target itself. The report names what is kept. The plan's format
changes with the field, which the format fingerprint catches; no version number
moves (DEC-2412.3).

**Admission** refuses a record on another engine, one that keeps nothing,
repeats a name in either list or gives one index of the parent's two, one that
keeps what is not in the table's list or not taken by one in the parent's of its
own kind, and one that keeps what the plan drops or the declaration holds as the
partition's own.
It also refuses a record in a plan that renames a table, a column, a type or an
enum label, rebuilds an enum, moves or updates an extension, or alters or drops a
routine
(`adoption::unsettles`). Each can change what a recorded definition prints, or
what it binds to, before the attach, so either apply would refuse the plan only
because a resolver answered, or the record would be compared under names it no
longer holds. The planning half asks nothing for such a plan, and its attach
is planned as DEC-1671.1 says.

**Apply** compares the database with the record twice, reading both relations
from the catalog under the canonical path, and refuses by the relation and the
first difference: names, definitions, constraint definitions, order and
validity. A kept key or exclusion needs nothing more: its definition is in the
list, and the engine renames a constraint and its index only together.

1. Before the first statement, both recorded lists in full. The drift check
   cannot see an index made again, which changes only the order.
2. Just before each recorded `ATTACH`, in its transaction, under
   `SHARE UPDATE EXCLUSIVE` on the parent and `ACCESS EXCLUSIVE` on the table:
   each list less what earlier changes of the plan drop from that relation. The
   plan's own drops run between the first comparison and the attach. Nothing in
   a plan adds an index to either relation ahead of the attach, so an addition
   shows as a difference.

A resumed staged apply makes only the second, since it has run some of the
plan's changes. A staged step holding a recorded `ATTACH` runs in a transaction
of its own. An engine other than PostgreSQL refuses a plan that holds a record.
An invalid index fails both: an attach never takes one, and its definition does
not show it. An index made again that leaves names, definitions and order as
they were, as the newest of a relation's does, is no difference: the engine's
choice is the same.

**The answers to the design's questions.**

- **Q1.** The rehearsal repeats until nothing is mixed (above).
- **Q2.** Two comparisons from one record, since the plan's own drops run
  between planning and the attach.
- **Q3.** No rehearsal for a pending parent shape, or for a plan holding a
  change `adoption::unsettles` names. The planner and admission share that
  predicate, so the planner writes no record admission refuses for it.
- **Q4.** An invalid index gives no answer, and apply requires every index
  valid. A managed table holding one is already refused by the catalog read, so
  the rule acts between planning and apply, and in the rehearsal itself.
- **Q5.** Nothing is kept under a declared name, and an exclusion only under a
  recorded retirement, so a resolver changes what a plan costs and not whether
  it applies.
- **Q6.** `--staged` is as before. A staged plan holds one change, so one with
  a rehearsal is an attach that drops nothing, and an attach that moves a
  binding surface is still `Case::Required`, which `--staged` refuses.
- **Q7.** The base's declared types and functions only.

**Measured** on 16.15 and 18.6 (`~/gate1671/pr2/`):

- `measure1671.py`: a replay in object-number order on empty relations, as a
  plain owner under an empty path, took what the target took, for a contested
  pair, one made again or renamed, a range bound against `DEFAULT`, respelled
  expressions and predicates, a function of another schema, classes,
  directions, collations, `INCLUDE`, BRIN options, keys, and exclusions on 18.
- `measure1671b.py`: `REINDEX CONCURRENTLY` moves the order; an attach passes
  over an invalid index, whose definition does not say it is one; the two locks
  hold off every statement that adds, drops or rebuilds an index of either
  relation, but not a rename.
- `measure1671d.py`, of part 2a's rehearsal, which left the table's keys out:
  every ordered list of one to three of primary key, unique
  constraint, unique index and plain index over the same columns, on the parent
  against the table, 5,329 pairs on each engine. After the plan's drops the
  target took exactly what the rehearsal said, every index kept was taken, no
  constraint of the parent's took an index of the table's, and none was left
  local over an inherited index, in 2,271 pairs with an index kept beside a
  dropped key. `measure1671d_full.py` replays the keys too: it keeps fewer, and
  in 180 pairs on 18 and 281 on 16 its own attach is refused for a second
  primary key.

Measured for part 2b on the same two (`~/gate1671/pr2b/`):

- `measure1671k_facts.sql`: 16 pairs a primary key with a unique constraint in
  both directions and 18 does not; a plain index of the parent's takes no
  exclusion's index; the copy the engine builds for a unique constraint takes the
  default name, which may be that of one the plan dropped.
- `measure1671k_loop.sql`: the rounds above, over the 1,818 pairs with something
  to ask on each engine (ordered lists of one to three of the same four kinds,
  the table's constraints matched one to one by the parent's). On the target,
  after the plan's drops, every one kept was taken by the same index as in the
  last round, none was left local over an inherited index, and no attach was
  refused. In 33 pairs on 16, and none on 18, the rehearsal gave no answer, and
  the plan made without one is refused at its attach there too.

Pinned by the tests of `schema_diff/partitions/rehearsal.rs` and
`pbps-model/src/adoption.rs`, by
`an_attach_that_records_a_rehearsal_marks_its_attach_statement_alone`, and on
16 and 18 by `support/adoption1671.rs` (apply's hold on a record) and
`support/rehearsal1671.rs` (the rehearsal, and the apply of what it keeps).

*Amended by [DEC-1671.3](#dec-1671-3): every attach with something to ask gets an
answer, a record that may keep nothing or the reason there is none, which the
report says and by which the plan offers no resolver. The statement pin, the
scratch run and apply's two hooks serve a parent's addition as well.*

*Amended by [DEC-3083.1](#dec-3083-1): apply also reads back, just after a
recorded `ATTACH`, that each kept index is the copy of the parent's the record
names. The hook, `confirm_rehearsed`, sits beside `hold_rehearsed` and moves
with it into `engine/features.rs` as DEC-2798.19 places optional features.*

<a id="dec-1671-3"></a>

**DEC-1671.3. With a resolver selected, a parent's new index or exclusion leaves
standing each own it does not take, apply holds each partition to what was read,
and the plan says why an own is dropped for a parent's to take (#1671; amends
DEC-1671.1 and DEC-1671.2).**

**Context.** A parent's new index or exclusion takes a standing partition's own
as its copy where the engine holds the two equal, so DEC-1671.1 drops every own
one it might take, and adds back what is declared. An own the engine would have
left alone is then built again. The third part of #1671 asks a resolver's engine
about those, as DEC-1671.2 does at an attach. Without a resolver, and wherever
the rehearsal gives no answer, the plan is DEC-1671.1's, change for change.

The maintainer decided its design on 2026-11-28: a plan should be predictable,
say why, and not rebuild what the user did not change.

- **A1.** A declared own the addition does not take stays standing **beside** the
  copy, and an own the declarations no longer hold that it takes is **adopted**
  as the copy. Q5 of DEC-1671.2 then reads "no own becomes a copy under a
  declared name".
- **B2.** A column the plan adds to the parent does not stop a rehearsal: an
  unrelated column should not change how the indexes are handled. Any other
  change to a parent column does, since it changes what the definitions print.
- **C1.** The refusals of a created partition's own index and of an own exclusion
  the same plan adds stay, resolver or not: a rehearsal alone cannot fix their
  order, and a plan accepted only with a resolver would make the same
  declarations pass or fail by it. Lifting them for every user is #3108.
- **D1.** An own that an unmanaged table's foreign key references may be left
  standing with a resolver. Without one the plan rebuilds it, which the key
  refuses (DEC-1671.1, "Open"). Nothing is dropped and the key stays where it
  was, so here a resolver changes whether the change can be made, and only in
  the permissive direction.
- **E.** The report says why each loose drop happens, and why a rehearsal with
  something to save did not answer.

**The reasons.** Each index, key or exclusion dropped because a parent's might
take it says so on its step, and on the add after it where the declarations keep
it: `- index c_idx, built again: the parent's new index p_idx may take it`, or
`, since the parent's index p may take it` for one dropped for good. The pass
that pushes the drop marks it, with the parent's that may take it, so nothing is
derived again from the plan. One the declarations no longer hold is such a
drop too, and is the one a resolver may keep (below): the parent's might take it
before the attach, so the loose rule drops it there, whatever else asks for it.
A redefinition's drop, which the declarations ask for whatever the parents hold,
says nothing, nor does any drop of an own no parent's may take. Nor does a retiring own under a parent's addition: the declarations drop it whatever the parent holds, and a resolver that leaves it to the addition saves a build rather than keeping it. The words travel on the planned change and are not
sealed, as a step's provenance is not (DEC-1958.3): a plan read back from its
file has none, and `--format json` does not carry them.

`(a resolver can keep it)` is added only where it is true: in a plan the question
is asked of, and where none was asked about that table. Under an attach it is for
a name the declarations give to nothing. Under a parent's new index or exclusion
it is for a declared own the plan rebuilds, which a resolver keeps by leaving it
beside the copy. One the declarations no longer hold carries no reason there,
as its drop is theirs, although a resolver may leave it to the addition.

**The question** comes from the plan made without an answer, one for each
standing partition under a parent that gains an index or exclusion:

- its **declared** own: those the plan drops and adds back, as the passes that
  rebuild them mark them;
- its **retiring** own: those the plan drops because the declarations no longer
  hold them, that one of the additions might take, under a name the declarations
  give to nothing (as DEC-1671.2), and that no foreign key of the base's or the
  declarations' may be bound to, since a kept referenced own would leave the key
  on the copy;
- every other drop of the partition's, which the rehearsal leaves out.

An attach is asked as DEC-1671.2 says.

**No answer, and why.** Nothing is asked of a refused plan. Where there is
something an answer could save, these give none, and the report says which, in one
line under the attach or under the parent's first addition,
`not rehearsed on <partitions>: <reason>`:

- the plan alters a column of the parent's other than by adding one (for an
  attach, the pending parent shape of DEC-2296.12);
- the plan holds a change `adoption::unsettles` names: a definition can print or
  bind otherwise by the time of the statement. What calls a function is also
  taken down around its change, an own left standing among it;
- the plan changes a storage parameter of one of the partition's own exclusions,
  the one kind of own whose parameters can change on a standing partition: a
  plan that changes an own index's there is refused. That change runs ahead of
  the parent's addition and prints the definition otherwise, so apply would
  refuse a valid plan. On an own the plan rebuilds no change of its own says so,
  so the two declarations are compared. An attach runs ahead of it and has no
  such rule;
- an index the rehearsal would read is invalid: the addition takes an invalid own
  and marks the parent's index invalid, which a copy made on an empty table does
  not show;
- the scratch could not run it: it cannot be had, it does not hold what a
  definition calls (a function the plan creates), or the engine took an own the
  plan could not drop, one left for a foreign key. A cleanup the scratch cannot
  confirm fails the plan instead.

The reasons travel as the drops' do, so no saved plan holds one.

**The read** fetches, besides an attach's relations, each parent whose indexes or
exclusions the plan could state anew, with each partition standing under it, and
whether each index is a parent's clone. Only own indexes take part.

**The rehearsal** is one per partition, since the engine chooses from that
partition's own list. In one rolled-back transaction the scratch makes both
relations empty, attaches the partition as the `DEFAULT` one with no index on
either, makes the partition's own in the order they were made less the dropped
ones, then runs each added column and each new index or exclusion as apply emits
it, under apply's path, each command one extended-protocol statement
(DEC-2354.3). The parent's standing indexes and their clones take part in no
choice, so none is made. It reads which own each addition took.

**The loop.** A declared own that is taken would become the parent's copy, so the
plan rebuilds it around the addition, and the addition may then take another. The
rehearsal repeats without each declared own that was taken, until none is. Each
round leaves out at least one more, so the rounds end. The last one is the
answer: a declared own not taken stands beside the copy, and a retiring own taken
is adopted.

**The answer** reaches the differ in `Hints` and is used only where it agrees with
the question the differ asks itself: one answer for the partition, the same
parent and the same additions, the partition's own exactly the base's by name and
kind, each adopted one retiring and taken by an addition of its kind, no two by
one, and each one left beside declared. An adopted own loses its drop; one left
beside is skipped by the passes that rebuild it. A declared own exclusion the
engine would take for the parent's stays refused as the parent's again, with or
without a resolver (DEC-2448.7), so one left beside differs from it in shape.

**The record** is a field of the parent's `AddIndex` or exclusion add, only where
it decides something: for each partition, its own indexes as planning read them,
a parent's clones left out, and the names this addition adopts and leaves beside
it. A field of the change rather than of the planned change, so that no pass that
rebuilds a planned change can keep an own and lose the record. The plan format
changes with the field, which the format fingerprint catches; no version number
moves (DEC-2412.3).

**What the addition changes.** An own it adopts is the partition's no longer from
its statement on, with no change of the plan on the partition. So that partition
is one the addition changes. Apply's check that nothing else moved expects the
adopted own gone and every other part of the partition as it was, and the
resolver's transitions count the partition's tree as the statement's, as an
attach's counts the attached table's: the engine's rows tying the own to the
parent's index arrive under it (DEC-1274.1).

**Admission** refuses a record on another engine; on a change that adds nothing;
with no partition, a partition twice, or the changed table among them; with a
name twice in a list; that decides nothing for a partition; that claims a name
outside its list or of another kind than the addition takes; that claims one the
plan drops or adds; that claims what another record claims otherwise, one own
adopted twice or both adopted and left beside; where two records hold different
lists of one partition; and in a plan that alters a parent column other than by
adding one, changes a storage parameter of a recorded partition, or holds a
change `adoption::unsettles` names.

**Apply** compares each recorded partition's own indexes with the record twice,
read under the canonical path, and refuses by the partition and the first
difference, as DEC-1671.2 does an attach's relations:

1. Before the first statement, every list in full. The drift check cannot see an
   index made again, which changes only the order.
2. Just before each recorded addition, in its transaction: the record less what
   earlier changes of the plan drop from that partition and what earlier recorded
   additions adopt, then the names earlier changes add to it, which follow in
   order with definitions the engine prints.

Before the second, the parent is locked without `ONLY`, which locks its
partitions, in `SHARE ROW EXCLUSIVE`, or in `ACCESS EXCLUSIVE` where any
recorded addition on it is an exclusion, taken at the first so that no later
statement upgrades it. The parent's own `CREATE INDEX` takes `SHARE`, which
already holds off writes; `SHARE ROW EXCLUSIVE` also holds off `CREATE INDEX`
and `REINDEX` on a partition and blocks no further writer (measured on 16.15 and
18.6, `~/gate1671/pr3/locks.sh`). A staged step holding a recorded addition runs
in a transaction of its own. A staged plan holds one change and such an addition
is one statement, so no checkpoint stands ahead of it: a staged apply refused
there is started again, and makes both comparisons again. An engine other than
PostgreSQL refuses a plan that holds a record.

**Measured** on 16.15 and 18.6 (`~/gate1671/pr3/`):

- `facts.sql`: the oldest equal own is taken, a rename does not move it, and the
  clone of an index the parent already had is no candidate; an invalid own is
  taken and marks the parent's index invalid; a parent's `UNIQUE` or
  `PRIMARY KEY` takes no plain unique own, and a plain index takes no
  exclusion's; an unqualified call binds on the parent statement's path.
- `loop.sql`: every list of one to three own kinds against every list of one or
  two additions, with and without an index the parent already had, answered as the
  target did (6,200 cases on 16, 15,480 on 18, no mismatch), and every declared
  and retiring assignment of the same lists (11,680 and 33,300 cases) ended with
  each retiring own the plan left taken as in the last round and every declared
  own the partition's own.

Pinned by the record tests of `pbps-model/src/adoption.rs`, the compare and lock
tests of `pbps-pg/src/adoption.rs`, `schema_diff/partitions/adoption/tests.rs`,
`schema_diff/partitions/rehearsal/addition_tests.rs`, the report tests of
`report.rs`,
`an_own_a_parents_addition_takes_leaves_its_partition_and_no_other`,
`a_plan_holding_a_parents_addition_record_is_refused_on_sqlite_and_sql_server`,
and on 16 and 18 by `support/adds1671.rs` (apply's hold on a record, and the
reasons) and `support/resolved_adds1671.rs` (the rehearsal, and the apply of what
it keeps).

*Amended by [DEC-3079.1](resolver.md#dec-3079-1): the resolver's transitions no
longer count an adopting partition's tree as the statement's; what the engine
keeps for the addition is admitted at the closing check, on any partition.*

*Amended by [DEC-3083.1](#dec-3083-1): apply also reads back, just after a
recorded addition, that the addition took each adopted own and no other that
stood at it. The hook, `confirm_rehearsed`, sits beside `hold_rehearsed` and
moves with it into `engine/features.rs` as DEC-2798.19 places optional
features.*

<a id="dec-3122-1"></a>

**DEC-3122.1. A name-slot replay read for its verdict alone does not list the
comparisons it could not make (#3122; refines DEC-1964.2).**

DEC-1964.2 records a comparison no fact answers as skipped, and it fails
nothing. On an engine that compares names by a collation and with no catalog
facts, every two names in one namespace are such a comparison. The list then
grows with the square of the plan: one entry for each pair of names, of the
order of twelve million for 5,000 new tables. Four of its six callers threw
the list away.

`slots::verify` takes `Unknowns`. `Listed` keeps the list, as before, for the
two readers that use it: the debug observer, which prints each entry as a note,
and the rebuild verifier, which refuses on any. `Dropped` is for a caller that
reads the violations alone: the final stage (DEC-2993.11), the scheduler's
type-slot check, the connected type-slot check of `pbps-cli`, and the SQLite
inventory's name check. The violations are the same in both modes.

The obvious alternative was an index of the held names, so that a claim looks
up its equals instead of scanning every holder. Dropping the list was enough on
its own. On the release fixture of PR #3117, the 5,000-step sparse plan's slot
replay fell from 6.0 to 0.45 seconds and its peak memory from 7.0 GiB to 90 MiB.
The chain plan's replay fell from 5.9 to 0.14 seconds. The scan that remains is
cheap, so the index would add a structure for little gain.

Pinned by
`a_verdict_only_replay_drops_unanswered_comparisons_and_keeps_its_verdict` and,
for the listed mode, `spellings_the_catalog_reports_alike_are_one_slot`.

<a id="dec-3083-1"></a>

**DEC-3083.1. Apply reads back what the engine took just after a recorded
statement, and refuses what the record does not bear out (#3083; amends
DEC-1671.2 and DEC-1671.3).**

**Context.** Apply holds a record's index lists to the database, not its
pairing: an attach's `kept`, a parent's addition's `adopted` and `beside`. A
saved plan edited by hand can pair two indexes the engine never pairs, or leave
standing one it takes, and its report then states a taking that did not happen.
Checking a pairing in the model would be the prediction DEC-1671.2 refuses.

An attach had nothing to catch such a record. A parent's addition is partly held
by the read-back that ends an apply, which knows what each partition should be
left with: a transaction whose partition ends otherwise is rolled back. A staged
statement has committed by then, and the read-back cannot tell which of two
additions took an own.

**The check.** Just after each recorded statement, in its transaction, apply
reads `pg_inherits` for every index of each relation the record speaks of, with
the read a rehearsal answers from, under the canonical path. It refuses by the
relation and the first index, in name order, that is otherwise than the record
says, and the transaction is rolled back. A relation or an index the catalog
does not hold is refused as one not there. Nothing is predicted: only what the
engine did is read.

- **An attach:** each kept index is the copy of the parent's index the record
  names.
- **A parent's addition:** on each recorded partition, each adopted own is the
  copy of the added index, and no other own that stood at the statement is a copy
  of anything: the record less what earlier changes drop and earlier additions
  adopt, and the names earlier changes add.

**An attach is not checked for the converse.** In a plan that is right, the
engine takes indexes of the table's that the attach's record does not name:

- a lone index equal to the parent's, which the plan leaves to the attach
  without asking (DEC-1671.1's certain case);
- a key of the table's that the parent holds only as a key, which no index of
  the parent's asks the plan to drop.

Measured on 16.15 and 18.6, both are under the parent's after the `ATTACH`. A
record holds what the rehearsal was asked about, so one of these and a pair
removed by hand read alike, and refusing either would refuse valid plans. A
record with one of two pairs removed therefore applies, and its report names
less than the engine takes. It states no taking that did not happen. A parent's
addition has no such case: a plan drops every own the addition might take but
those the record claims and the referenced unique index, whose adoption is
refused (DEC-1671.1).

**Staged mode.** The check runs in the step's own transaction, so a refused step
takes no checkpoint: the ledger gains only the failed attempt's audit row, as
for any failed statement. A parent's addition, and an attach under a `DEFAULT` or
`HASH` bound, is one statement: the corrected plan is applied afresh. An attach
with a temporary CHECK is already checkpointed at its `VALIDATE`. A resume of
the refused plan is refused again and another plan is no resume of it, so the way
on is `baseline`, which removes the CHECK (DEC-1638.1), and a new plan.

An engine other than PostgreSQL refuses a record at admission. The hook's default
refuses too, as `hold_rehearsed`'s does.

**Measured** on 16.15 and 18.6 (`~/t3083/facts.sql`): inside the statement's
transaction, an attached table's equal index and its key are under the parent's
and an index nothing takes is under none; a parent's new index is the direct
parent of the own it takes, on a partition that is itself partitioned too, and
the copy it builds is under it under a new name.

Pinned by the units
`what_the_engine_did_is_what_a_record_says_or_a_difference_that_names_the_index`,
`a_confirmed_relation_the_catalog_lacks_is_not_one_with_no_index` and
`a_record_says_what_its_statement_leaves_of_each_relation`, and on 16 and 18 by
`support/adoption1671.rs`, `support/adds1671.rs` and
`a_resolved_attach_applies_though_the_engine_takes_what_its_record_does_not_name`.

<a id="dec-3100-1"></a>

**DEC-3100.1. An attach drops each of the table's keys over columns the parent
holds both a primary key and a unique constraint over (#3100; amends
DEC-1671.1).**

**Context.** DEC-1671.1 asked only the parent's plain indexes about a table's
primary key or unique constraint, as if a parent's constraint could claim only
the table's of its own kind. PostgreSQL 16 pairs them across kinds: each
constraint index of the parent's, in object-number order, takes the first equal
one of the table's, in that order. 18 pairs each with its own kind. Measured on
16.15 and 18.6 (`~/t3100/m/matrix.sh`), both over `(k, n)`, each list in the
order it was made:

| Parent | Table | 16 | 18 |
|---|---|---|---|
| unique, primary key | primary key | refused, `multiple primary keys for table "c" are not allowed` | own kind |
| primary key, unique | primary key | own kind | own kind |
| unique, primary key | unique | own kind | own kind |
| primary key, unique | unique | crossed: the partition has no primary key | own kind |
| unique, primary key | primary key, unique | crossed | own kind |
| primary key, unique | unique, primary key | crossed | own kind |
| either order | none | own kind | own kind |

A unique constraint over the same columns in another order is another key, and
pairs with neither.

The rule below was also measured over every ordered list of one to three of a
primary key, a unique constraint, a unique index and a plain index over one
column pair, the parent's against the table's, 2,639 pairs on each engine that
pbps plans (`~/t3100/m/loop.sql`, DEC-1671.2's loop). Without it, the plan made
without a resolver was refused on 16 in 116 pairs and made a copy of another
kind in 175, and the rehearsal gave no answer in 33. With it, on both engines, no
attach was refused or made such a copy, every rehearsal answered, and the target
took what it said.

Through pbps the first row fails at apply and rolls back, and plans the same
again. A crossed attach applies and verifies clean, and a later detach of it is
refused (`no clone of ev_pk on "app"."late" to rename`), since it names the copy
by its kind.

The order is the catalog's, which no declaration holds. Plans of pbps's own
reach both: a new table's primary key is made inline, ahead of its unique
constraints, and one plan adding both adds the key first, while a key added in a
later plan, or changed, leaves the unique constraint the older.

**Decision.** Where the parent holds a primary key and at least one unique
constraint over the same columns, in the same order, each primary key or unique
constraint of the attached table's over them is dropped before the attach, as one
a parent's plain index contests is (DEC-1671.1). The step names each of the
parent's over those columns. Keys of one kind alone are no contest: the engine
takes the table's of that kind, and there is nothing to predict.

- **Every engine.** There is no version condition. The creation order and the
  kind an engine pairs are what DEC-1671.1 predicts nothing from, and connected
  planning's differ is not given the server's version. A resolver (DEC-1671.2)
  keeps what its engine takes: on 18 each key, on 16 only one taken by its own
  kind.
- **Both kinds are dropped.** Dropping the primary key alone leaves the table's
  unique constraint to the parent's primary key where that was made first, which
  crosses a pair that was right before.
- **Only the parent as it stands is asked.** A plan that changes a parent's keys
  while it attaches is refused (#2296).

**Cost.** On 18, and on 16 where the order happens to be safe, a key the engine
would have taken is built again, as a copy under the engine's name. The plan
needs `destructive` approved, and `--staged`, which applies one change, refuses
it: such a table drops its key in an earlier plan. A foreign key of an unmanaged
table's on a dropped key has the connected plan refused at its drop-blocker
check, naming it, also where the attach applied before this rule. This is the
point DEC-1671.1 leaves open, and a resolver that keeps the key avoids it.

Pinned by
`an_attach_releases_the_tables_keys_where_the_parent_holds_both_kinds_over_them`,
and on 16 and 18 by `support/mixed_keys3100.rs`.

<a id="dec-3142-1"></a>

**DEC-3142.1. A detach gives each declared key a clone of that kind, exchanging
the names of crossed clones, and a connected plan refuses a crossing no exchange
undoes (#3142; amends DEC-1544.1 and DEC-1558.1).**

**Context.** DEC-3100.1 stops pbps from planning an attach that crosses a
parent's keys. A partition attached by hand, or by an earlier pbps, still
stands crossed, and verifies clean. DEC-1544.1's batch found the primary key's
clone as the partition's constraint of kind `p`, and a unique constraint's
through `conparentid`, as if each clone were of its parent's kind. Measured
through pbps on 16.15 (`~/t3142/m/all.sh`), each list in the order made, all over
one column list:

| Parent | Table | The partition holds | The detach did |
|---|---|---|---|
| primary key, unique | unique | two unique constraints | `no clone of ev_pk` |
| primary key | unique | a unique constraint | `no clone of ev_pk` |
| unique, primary key, unique | unique, unique | three unique constraints | `no clone of ev_pk` |
| unique | primary key | a primary key | refused on the read-back |
| unique, unique | primary key, unique | a primary key and a unique constraint | refused on the read-back |
| unique, primary key | primary key, unique | each the other's clone | `constraint "pbps_t1_0" ... does not exist` |
| primary key, unique | unique, primary key | each the other's clone | the same |
| unique, unique, primary key | primary key, unique, unique | the primary key and one unique exchanged | the same |

18.6 pairs each constraint with its own kind in every row.

**Decision.** A detach changes names, never a constraint's kind. A parent key's
declared name goes to a clone of that key's kind: the parent constraint's own
clone where it is of that kind, and otherwise the clone, of that kind, of a
parent constraint of the other kind over the same columns in the same order. So
where the partition holds both kinds crossed over one column list, the two
exchange names, every declared key lands on its kind, and no index is rebuilt.
A unique constraint over other columns is no stand-in.

Where no clone qualifies, the declared table needs a key the partition has no
constraint of that kind for. The connected plan refuses it, naming the parent's
constraint and the partition's, before anything is saved. The way out is outside
pbps: detach and replace the constraint in one transaction, then
`pbps baseline --reason`.

**Alternative rejected: drop the wrong constraint and add the declared one in the
same batch.** It would rebuild an index under the detach's lock, drop a
constraint a foreign key may be bound to, and do both inside a change that
declares neither: the plan, its risks and its statement are fixed before apply
reads which clone is which. The batch is given names, not definitions.

**One query.** The batch and the connected plan ask the same lookup
(`detached_key_lookup`), so what the plan admits is what apply finds. An unnamed
declared primary key is asked about too, though nothing is renamed to it. A
parent key with no clone at all is left to the batch's guard. A crossing made
between plan and apply is refused at apply and rolls back: by the batch
(`no clone of ... to rename`), or, where the primary key it takes is declared
unnamed, by the read-back.

DEC-1558.1's clone-name read reports each key's clone under the parent
constraint whose declared name it takes, so an exchanged clone's catalog name is
still handed over.

Pinned by `a_detach_finds_every_constraint_clone_through_its_parents_constraint`
and `a_detach_a_rename_cannot_uncross_is_refused_naming_each_pair`, on 16 by
`a_detach_reads_crossed_key_clones_as_its_renames_pair_them`, and on 16 and 18
by `support/crossed_detach3142.rs`.

<a id="dec-2990-1"></a>

**DEC-2990.1. A parent's `DROP COLUMN` is refused while a partition's own index or exclusion
constraint holds the column (#2990).**

DEC-2448.5's hazard check reads one table's changes, so it never met a partitioned parent's
`DropColumn` and a partition's own objects (the open item DEC-2448.7 names). Measured on 16.15 and 18.6,
for `ALTER TABLE parent DROP COLUMN v` and a leaf's own object over `v`:

| Own object of the leaf | The engine |
|---|---|
| Any index: a key (alone or beside others), unique, an expression key, `INCLUDE`, `WHERE` | dropped with the column, no word |
| An exclusion with `v` as a plain key (alone or beside others) or in `INCLUDE` | dropped with the column, no word |
| An exclusion with `v` in an expression key or in `WHERE` | refuses the drop, `2BP01` |

The declarations can keep such an object: an expression or a predicate is not parsed, and a column
dropped and added again under its name keeps a plain key valid. The plan then states one dropped
column. An ordinary apply fails at the read-back (or at the statement) and rolls back; a staged apply
(SPEC §7.6) has committed the drop and records the database without the object.

**Rule.** For each `DropColumn` on a partitioned parent, the plan is refused naming the partition,
the object and the column (`ExclusionRefused`, `IndexRefused`) unless the plan drops that object,
which a replacement does too; the drop's class is ahead of the column's. The remedy is to drop or
replace the object in the same plan, or to keep the column. What "holds" means is DEC-2448.5's one
predicate, now shared with indexes (`holds_column`): column keys, `INCLUDE`, and the dialect's column
scan over expression keys and the predicate, which over-approximates.

**Which tables.** The partitions the base holds, found by the differ after every pass that drops a
partition's object, so a drop made to rebuild around a parent's new index counts. A partition detached
and kept is asked unless its declaration still holds the column, which puts the detach ahead of the
drop (measured: that plan applies and the index stays); where the plan gives the name to another
column, it is asked, since the declared name then does not say which column is meant.

**A table attached in the same plan.** One that holds the parent's columns as they stood is attached
*ahead* of the column drop, since the two shapes agree only then (DEC-2296.10), and is a partition
when the column goes. Measured on 16.15 and 18.6: an ordinary apply of such a plan failed at the
read-back over the lost index. Only the settled order says which attaches come first, so the
membership replay asks it: for each `DropColumn`, every table attached before it that is still a
member of the parent at that statement, and only for the objects no earlier change drops. A table
attached after the drop does not hold the column and is not asked.

**A partition the plan drops** loses nothing by the column drop, but its exclusion with the column in
an expression or `WHERE` makes the engine refuse that drop (`2BP01`) while the partition stands, and
the class order put columns first. The sort drops such a partition among the constraint drops, ahead
of every column drop (`dropped_ahead_of_columns`). It asks the same "holds" predicate, so an exclusion
the engine would only have dropped silently moves its partition too, which costs nothing.

Alternative not taken: a connected check against the catalog's dependencies. The offline plan holds
everything the rule reads, and refuses in the revision a human is editing.

Formats: none. The refusal adds no change kind and no plan field.

<a id="dec-2448-8"></a>

**DEC-2448.8. An expression key under an engine default that stores another type reads as the default (#2448 PR F).**

DEC-1169.2 takes an expression key's type from the index relation's own attribute, on the premise that
it is the expression's result type. That premise is false for a class with an `opckeytype`: the
attribute holds the **storage** type, and the catalog keeps the result type nowhere else. Measured on
16.15 and 18.6, for keys that name no class:

| Expression result | Class the engine chose | Index attribute |
|---|---|---|
| `tsvector` | `tsvector_ops` | `gtsvector` |
| `tsquery` | `tsquery_ops` | `bigint` |
| `point`, `circle`, `polygon` | `point_ops`, `circle_ops`, `poly_ops` | `box` |
| a multirange | `multirange_ops` | `anyrange` |

Resolving a default for the storage type then finds none, or another class, so every such index and
exclusion was left out of a pull, and a declared one never converged.

**Rule.** An expression key also reads as the default when its class is the engine's own
(`pg_catalog`), is flagged `opcdefault`, and its `opckeytype` is the attribute's type. Every other key
keeps DEC-1169.2's resolution. The several defaults that store a `box` are told apart by the class the
index holds, not by the stored type, and `box_ops`, which stores no other type, stays under the old
rule. No built-in binary cast leads into any of these input types (`pg_cast`), so a key written back
without a class is built on the class it was read from.

A class of a schema's own stays named even when it stores the same type. A package's default class is
outside this rule whatever it stores: under GiST and GIN it is written by name (DEC-2448.10).

Alternative not taken: reading the result type out of `pg_index.indexprs`. The node tree is the
engine's internal form, and no released function answers "what type does this key return".

Formats: none. The query's answer changes, not its shape.

<a id="dec-2448-9"></a>

**DEC-2448.9. A package's drop is released by what the plan really removes (#2448 PR F).**

DEC-2447.14 released only an index whose name left a surviving table. Four plans that remove every
use were refused: an exclusion constraint retired with the package; an index built again under its
name without the package; a dropped table; a partitioned parent's index, where the engine reports
each partition's copy as holding the package.

**Rule.** The release set is read from the plan's own changes, after every pass that adds one:

- `DropIndex`, and `SetExclusion` with a `from`, release the index of that name, unless the same
  definition is built again;
- `DropTable` releases whatever stands on the table. No entry is recorded: the drop's effects require
  every dropped table to be absent;
- the connected read names a partition's copy of a partitioned index as the index at the root.

The target is read before the plan, so a blocker is matched under the table's name before the plan,
by the table's identity, and the release carries the name the change does, which orders it. A plan
that also moves the table to another schema was refused when the two were taken as one.

An index built again under a released name is never absent when the package goes, because the drop
runs after every addition. The effect then requires the new index to exist, which also places the
old one's drop first. If the new definition still needs the package, the engine's `RESTRICT` refuses
the statement and the transaction rolls back.

A dropped table can hold a column of a type the package provides, and the plan seals a pin of that
type. The checks that read pins again run after the statements too. A pin of a package the plan
drops is therefore skipped, and only when `pg_extension` no longer holds the package: while it is
installed the type is compared as before, and a failed read is an error.

A column of such a type dropped from a table that stays, and a check or default that goes while its
table stays, are still refused; two plans remove them.

Formats: none. `index_releases` holds an exclusion constraint's name in the field it already has,
and no plan number moves (DEC-2412.2).

<a id="dec-2448-10"></a>

**DEC-2448.10. A package's default class is written by name under GiST and GIN (#2448 PR F).**

Maintainer decision, 2026-12-04:
<https://github.com/pongbiphang/pbps/issues/2448#issuecomment-7393880279>. A built-in default is
omitted (DEC-1984.1), and anything a package provides is named, as a package's operators already are.

**Rule.**

- The catalog read reports a GiST or GIN key's class by name, `ext.gist_int4_ops`, when the class is
  a member of an extension, whether or not it is the type's default. Everything past the read is the
  named-class route of DEC-2447.14: the gate, the pin, the move, the drop closure, and leaving out
  the object whose package the project does not manage.
- A declaration may therefore name such a default. This replaces, for these two methods only,
  DEC-2447.14's refusal of a spelled-out default: the spelling now reads back as written. An engine
  default spelled out is refused as before, and so is a package's default under any other method.
- `validate` refuses a column key without a class whose only default is a package's, and names the
  class to write. The list of such defaults is a table in `index_policy.rs`, measured on 16.15 and
  18.6 with `btree_gist`, `btree_gin`, `intarray`, `hstore`, `ltree`, `cube` and `seg`. A package's
  own type counts as the package's only when the project declares the package in the type's schema.
  `inet` and `cidr` under GiST keep their advice to name the engine's `inet_ops`.
- A B-tree key keeps its bare spelling, whoever provides the default (`citext`).

One catalog state has one spelling, and the declaration shows that it depends on the package. A bare
spelling would mean whatever class happened to be installed on the target.

**Limits.**

- An expression key without a class whose only default is a package's is not named by `validate`,
  which cannot type an expression offline. With a resolver the plan is refused because it does not
  converge; without one the apply rolls back. Nothing is written either way, but neither message
  names the class.
- A partition's own check sees no declared schema, so its message names the class as `SCHEMA.class`.
- A package installed in `pg_catalog` reads as an engine class and is left out by name.

Formats: none. A key already carries a schema-qualified class.


<a id="dec-2448-11"></a>

**DEC-2448.11. A pin goes with the package the plan drops (#2448 PR F).**

A plan pins a routine a role short of a superuser can replace (DEC-319.1), and one only a review
admits (DEC-2181.2). Both sets are read again after the statements, where a `DROP EXTENSION` of the
same plan has taken its package's routines. Such a plan was refused: a drop alone when a member was
pinned, and a recorded conversion that calls a reviewed member before the drop.

**Rule.** A pin leaves a comparison only when all of these hold, and is compared otherwise:

- the plan drops a package that held the routine when the plan was made, by the
  routine's OID as the drop pin seals it
  ([DEC-2447.15](types-and-probes.md#dec-2447-15); at first by its signature in
  the sealed manifest, which two routines can share);
- the database no longer holds that package;
- no routine has the pinned OID.

A failed read is an error.

**Types.** The type pin of a package's domain or composite records no package, so the skip of
DEC-2448.9, which read the pin's provider, did not reach it, and a plan that dropped the last table
using `earth`, `lo` or a `tablefunc` composite with its package was refused after the statements. A
pin is now skipped when the sealed manifest of a package the plan drops lists its type, of any kind,
and the database no longer holds the package. The name is compared as the engine spells it, which
quotes keywords. No contrib package holds an enum; the manifest lists one the same way.

This covers drops. What an `ALTER EXTENSION ... UPDATE` of the plan removes or replaces is
[DEC-2447.15](types-and-probes.md#dec-2447-15)'s.

<a id="dec-3272-1"></a>

**DEC-3272.1. A column drop is refused by name under any index, check or exclusion constraint of the table that holds the column (#3272, #3273).**

DEC-2448.5's hazard check asked exclusions alone, and DEC-2990.1's refusal asked a partition's own
indexes and exclusions alone. An index expression, an index predicate and a check are not parsed, so
the declarations stay valid with one of them over a column the plan drops. Measured through pbps on
16.15 and 18.6, for `DROP COLUMN v` with the declaration still holding the object, on an ordinary
table, on a partitioned parent and, for a check, on a partition's own:

| Object over `v` | Plan | Ordinary apply | `--staged` apply |
|---|---|---|---|
| Expression index `((v + 1))`, partial index `WHERE v > 0`, check `CHECK (v > 0)` | accepted, showing only the column drop | the read-back refuses and rolls back, blaming `index ev_x is not as the plan left it` | the checkpoint records the database without the object; the ledger reads `failed` |

No case was refused before. A parent's check is cloned into every partition, and the engine drops
the clones with the parent's column too.

**Rule.** For each `DropColumn`, every exclusion constraint, index and check of that table, as the
base holds it, that holds the column is refused by name (`ExclusionRefused`, `IndexRefused`, and
`CheckRefused`, new) unless the plan drops it, which a replacement does too: a drop of that name on
that table, in any change of the list. A drop of the same name on another table releases nothing. What
"holds" means is `holds_column` (DEC-2990.1): column keys, `INCLUDE`, and the dialect's column scan
over an expression key and a predicate, which leaves string literals out and over-approximates. A
check is asked of the same scan. The remedy is to drop or replace the object in the same plan, or to
keep the column. Their drops are class 2, ahead of the column drop, so the accepted plans need no new
ordering (measured: each applies on both engines).

**One list.** `refuse_holders_of_dropped_column` is the single place that lists the kinds an object can
be: `column_hazards` (the former `exclusion_hazards`) asks it of the table's own base definition, and
`refuse_own_parts` asks it of a partition's own, under its parent's drop. A kind added to one is
added to both. This is #3273's fix at no extra cost: a partition's own check is refused by name, with
the same exemptions as its index (a partition the plan drops, a detached one still declaring the
column, and a check the plan drops or replaces).

**Which tables.** The table loop records, by declared name, the base name of every table that holds an
exclusion, an index or a check (`standing`). The rule is asked after every pass has made its changes, so
a drop made by a rebuild counts, and only for a table the plan drops or retypes a column of
(`asked_tables`, one pass over the list): a plan with neither clones no definition and asks no table.

**Renames.** A drop is asked of the table as the base holds it, since the dropped column is the base's:
a plan that drops `note` and renames `label` into its name (DEC-474) leaves the index on `label` alone,
and it is asked of the table with the plan's column renames applied it would read as `note`. A retype
is asked of the renamed table, since the retyped column is named as the declarations name it. The
declared table name still matches the changes that release an object. A partition's own objects are
read from the base already (`refuse_own_parts`).

**SQLite's name scan follows its tokenizer.** The dialect's column scan (`generation_may_read_column`, and
`may_name` for the view and module scans) is read from the tokens SQLite's tokenizer makes, the one the
catalog's text reader uses (`catalog::text::names`), and no longer from a split of the code on non-name
characters. Each class was measured on 3.46.1 and 3.54.1 against `DROP COLUMN`:

- an identifier, or a `"…"`, `` `…` `` or `[…]` name, is a read;
- a `'…'` run is a read only directly after a `.` (`t.'v'`, `"t".'v'`, `main.t.'v'`: the table is created
  and the drop is refused, for a check and for a partial index), and a string anywhere else is one;
- what separates tokens is what the engine skips: tab, line feed, form feed, carriage return, space and
  U+FEFF (derived over every code point; not vertical tab), `lexis::is_token_space`, and U+FEFF inside a
  word is part of the name, so `t.<U+FEFF>b` reads `b` and `a<U+FEFF>b` does not;
- the `x` of a blob literal `x'CAFE'` is no name, and a number (`1e5`, `1.e5`, `0x1F`) is one token, so
  neither reads a column `x`, `e5` or `x1F`;
- a comment, and a variable (`:v`, `@v`, `$v`, which SQLite refuses in a check), read nothing;
- text the tokenizer cannot read (an unclosed quote or comment) may name anything.

The generated-column caller cannot hold a qualifier (`the "." operator prohibited in generated columns`,
measured), so its answers do not change. PostgreSQL and SQL Server refuse `t.'v'` as a syntax error
(measured on 18.6 and the pinned SQL Server image), so they have no such form.

**A SQLite check written on the column.** `v integer CONSTRAINT ck CHECK (a > 0)` is dropped with `v`
whatever its expression names, and the name scan cannot see it; the plan is refused by the rehearsal or the
read-back, with a message that does not name the check. Naming it in the plan is #3372.

**Not changed.** A retype is still stated for an exclusion alone: the engine rebuilds an index or a
check over a retyped column in place and says so, and no object is lost. The rule is the dialect's
scan, with no dialect gate: where an engine refuses the column drop itself (the statement fails and
rolls back), the plan is now refused by name before it; no SQL Server or SQLite run was made for this
entry.

Formats: none. The refusal adds no change kind and no plan field.

Pinned by `a_column_drop_is_refused_by_name_under_the_tables_own_index_or_check`,
`a_drop_of_another_tables_object_releases_nothing_and_another_tables_object_is_not_asked` and
`a_parents_column_drop_is_refused_by_name_under_a_partitions_own_check`,
`a_drop_that_frees_a_name_for_a_rename_asks_the_objects_before_the_rename` and
`only_a_table_whose_column_is_dropped_or_retyped_is_asked_for_its_holders`, on SQLite by
`the_scan_agrees_with_the_engine_on_every_spelling_both_ways`,
`only_what_sqlite_skips_between_tokens_may_stand_between_a_dot_and_a_name`,
`a_column_read_as_a_qualified_single_quoted_name_is_refused_by_name_and_a_string_is_not` and
`the_prefix_of_a_blob_literal_is_no_use_of_the_column_it_spells`, and on 16 and 18 by
`support/column_holders3272.rs`.

<a id="dec-3185-1"></a>

**DEC-3185.1. A detach batch runs on the empty path, and keeps to no operator a schema user could add anyway, pinned by running it on the schema's path (#3185; amends DEC-1544.1).**

DEC-1544.1 and the comment in `emit.rs` said the batch runs on the table's
schema's path. It does not: `emit/partition.rs` emits it with `unscoped`, so
it runs on the empty path every session pins (DEC-1564.1), where only
`pg_catalog` is searched and no operator a schema user created is reachable.
Nothing user-visible changes; the batch was always safe.

The rule stands. A batch that called a bare operator would be safe only while
the pin holds, and a rendered script or a future scope could change that, so
every operator in it stays an exact built-in signature or is qualified
(`OPERATOR(pg_catalog.=)` for `conkey`, which no built-in matches exactly).
DEC-1544.1's "the block runs on the table's schema's path" is read as "the
block is written as if it did".

`a_detach_calls_no_operator_a_schema_user_could_add` could not fail: it
created its operators but ran the batch on the session's path, so none was ever
on it. Measured on 18, replacing the lookup's `OPERATOR(pg_catalog.=)` with a
bare `=` left it green. It now:

- asserts the emitted batch is unscoped (no `execution`, no `search_path`);
- runs it on the pinned path, as the apply runs it, and again with the
  table's schema on the path, with a raising exact `=(int2[], int2[])` and the
  recording `text || oid` and `oid = regclass` operators in that schema;
- keeps a control: the same bare comparison, run by hand, raises on the
  schema's path and does not on the pinned one, so the second run can fail.

Its tree holds the keys crossed (a unique constraint and a primary key over the
same columns on both sides, attached so that each clone has the other kind's
parent), and runs on 16 and 18. Measured: on a plain tree a bare `=` in the
lookup stayed green, since the `conkey` comparison is only reached for a clone
whose parent is of the other kind. With the crossed tree, replacing the lookup's `OPERATOR(pg_catalog.=)` by a bare `=`
fails the schema-path run with the trap's error; the pinned-path run passes
either way, since that path reaches nothing.

Formats: none.

<a id="dec-3108-1"></a>

**DEC-3108.1. A partition's own index or exclusion that its parent's might take
is built after the parent's, and may be declared equal to it (#3108, #2992).**

**Context.** DEC-1671.1 kept three refusals where nothing could be moved out of
the way: an own index of a partition the plan creates, which the creation built
before a parent's new index; an own exclusion the plan adds, which a parent's
new exclusion would take; and, at load, any declared own exclusion equal to its
parent's (DEC-2448.7), because the declaration "cannot say a state the engine
only reaches by order".

**Measured** (raw statements, `~/t3108/raw.sql` and `~/t3108/raw_x.sql`; the
index on 16.15 and 18.6, the exclusion on 18.6):

| Order | Result |
|---|---|
| The partition's own first, then the parent's | The own becomes the parent's clone (an exclusion `conislocal f`, `coninhcount 1`), and the parent's drop removes it. |
| The parent's first, then the own | The clone is built under the engine's name (`<leaf>_<keys>_idx`, `<leaf>_<keys>_excl`), and the own stays the partition's (`conislocal t`, `coninhcount 0`, no parent). |

So a plan reaches the state whenever it builds the parent's first, and the
declaration may say it. The maintainer chose on 2026-12-10 to lift all three in
one change (option X1).

**The rule.**
- **Index.** A created partition's own index that one of its parent's declared
  indexes `may_adopt`s is split out of the `CreateTable` into an `AddIndex` of
  its own, as its exclusions already are (DEC-2448.3).
  `before_its_partitions_indexes` already puts the parent's `AddIndex` ahead of
  it. Only those are split: every other own index stays in the creation, which a
  plan shows as one step. Where the parent's index stands already, the clone is
  built with the partition and the own after it, which changes nothing. A
  resolver's reconstruction of the declared namespace, whose bootstrap now
  carries such an `AddIndex` too, builds it as a step of its own, as it builds a
  new table's exclusion; it refused every `AddIndex` that was not a generated
  part, and so refused every resolved plan over such a declaration (found by
  `adds1671`, `rehearsal1671` and `resolved_adds1671`).
- **Exclusion.** The load rule of `validate_partition` and the differ's refusal
  are removed. A created partition's exclusions are their own `SetExclusion`
  changes already, and the same pass puts the parent's add ahead of each.
  `adopts_exclusion`, the engine's exact match, has no caller left and is
  removed; `adopts` keeps its one caller, the referenced own index below.

**The other paths that meet a declared twin**, measured on 18.6 through `pbps`
with the twin declared (`~/t3108/m2.sh`), need no change:
- a parent's new exclusion over a standing twin rebuilds it around the add
  (DEC-1671.1): drop, the parent's add, add back; the own stays local;
- an attach of a table holding the twin drops it before the `ATTACH` and adds it
  after (DEC-1671.1); the engine builds the clone, and the own stays local;
- a `RebuildPartitionedTable` restores the own on the new leaf before the
  parent's recipe, which builds the clone under the engine's name and attaches
  it by name (`ALTER INDEX .. ATTACH PARTITION`, DEC-2448.7); the own stays
  local;
- read back, the reader already admits a leaf's local exclusion beside a clone
  (DEC-2448.7), so `pull`, `validate` and `plan` round-trip.

So #2992's proposal that attach and rebuild refuse the twin by name is not
needed: both keep it. Every path ends with `verify` clean and an empty re-plan.

**Still refused:** a standing own unique index a foreign key references, that
the parent's new index `adopts` (DEC-1671.1); the partition-key rules,
`strategy: online` and a check under a name a partition holds (DEC-1688.1,
DEC-1689.1, DEC-2448.6). The foreign-key twin stays refused at load (#1632):
nothing rebuilds a key around an attach or a parent's new key, and this entry
does not change that rule.

**What building the own after the copy costs** (draft review rounds 1 to 3,
measured on 16.15 and 18.6 with raw statements). The copies come first on a
partition the plan creates, whose `CREATE` builds one of each of its parent's
indexes, keys and exclusions before any own (an own key inline in the `CREATE`
included); on a table the plan attaches, whose `ATTACH` builds them, and whose
own the plan adds or adds back (DEC-1671.1) after it; and on a standing
partition where the plan adds one to the parent: an own the plan builds there,
the own rebuilt around it (DEC-1671.1) among them, follows the parent's. Two
rules ask every own so built, and refuse it by name before any statement as
`DiffError::OwnBuiltAfterCopies`:
- **The copy-name rule** (round 3). A copy takes the first name free of those
  `ChooseRelationName(<leaf>, <column part>, <label>)` gives it: the name
  `makeObjectName` forms, then the label numbered from 1 (`ev_2_v_idx`,
  `ev_2_v_idx1`), each cut to 63 bytes. An own built after it under that name
  fails, `relation "ev_2_v_idx" already exists`. So an own is refused when its
  name is the first name or a numbered one of a copy it is built after
  (`Dialect::partition_copy_names`, each copy named once). Which copies those are is
  read from the plan's steps (docs/ORDERING.md), not from the final
  declaration (draft round 4): an own a created partition's `CREATE` holds is
  built with it in class 7, so it meets the copies of what the parent holds
  then, and none of what the plan adds to the parent apart in class 13, whose
  copy is built later and takes the next name (measured: a new partition with
  an own `leaf_v_idx` over `w`, then the parent's new index on `v`, whose copy
  becomes `leaf_v_idx1`). An own built apart is in class 13 too, after the
  parent's indexes and exclusions and in no fixed order with its keys, so it
  meets every copy of the parent's on a created or attached partition, and the
  parent's new ones on a standing one.
  **The name space is the schema** (draft round 5). A relation's name is one in
  its schema, and a copy on another partition holds it as one on the own's does:
  measured on 16.15 and 18.6, `p1` and `p2` created, the parent's new index on
  `v` builds `p1_v_idx` and `p2_v_idx`, and `p1`'s own `p2_v_idx` built after
  it fails, `relation "p2_v_idx" already exists`; the same name in another
  schema is built. So the copies an own is asked against are every copy the
  plan builds before it in its partition's schema: its own partition's, a
  sibling's, those on every partition the plan creates or attaches there, and
  other parents'. They are read once per plan into one set by schema
  (`PlannedCopies`), each with its class: built with a creation or attach in
  class 7, or apart in class 13 where the plan adds what it copies. An own built
  with its creation is asked against the class 7 copies, whose creations and
  attaches come in no fixed order among themselves; one built apart against all
  of them. Copies standing before the plan are not in the set (see below).
  The number stands for a retry on a name another relation holds, which is not
  predicted. Which retry a copy takes is `ChooseRelationName`'s question over
  the whole schema: measured on 16.15 and 18.6, a table named `p3_v_idx` makes
  the copy on a new `p3` `p3_v_idx1`. Since every retry is answered, the
  relations elsewhere in the schema change which name a copy takes but not the
  set of names asked. Each copy is named once per plan, and only at the names
  the owns in its schema ask of it: `Dialect::partition_copy_retry` reads an
  own's name as a stem and a retry, and none where its stem ends in no copy's
  label (`own_1`); a copy looks up the retries of its own stem for each width
  of a retry's number, which alone changes how its name is cut. The names are
  kept by schema and class, so an own is asked by one lookup, not by naming
  every copy again (draft round 6: a plan creating N partitions, each with an
  own, named N² copies; round 7: owns `own_1` to `own_N`, or each a retry of
  one copy's name, made N² names). Measured: the column part is the parent's index attribute names
  (`ChooseIndexColumnNames`), `INCLUDE` columns among them, a repeated one
  numbered (`v_v1`), and an expression's the name `FigureColname` gives the
  parent's expression (`lower`, `f` for `m.f(w)`, `w` for a cast of `w`, `text`
  for `(v + 1)::text`, `coalesce`, `case`, and `expr` for an operator):
  `ev_2_lower_idx`, `ev_2_expr_w_idx`, `ev_2_lower_lower1_idx`,
  `ev_2_k_w_note_key`, `ev_2_k_v_excl`, `ev_2_pkey`. The label is `idx` for an
  index, unique or not, `key` for a unique constraint, `excl` for an exclusion
  and `pkey` for a primary key, whose name has no column part. A primary key's
  copy exists only where the parent has one, and a partition holds its own only
  where the parent has none, so an own primary key is never refused by this
  rule. The model keeps an expression as text, so `FigureColname` is read from
  its tokens (`partition_index::label`): a function call, a column, a cast, a
  `COLLATE`, `CASE`, a row and an array as the engine names them, and any other
  shape as `expr`. The tokens are read from the shared scanner's reading of the
  text (`Lexicon::header`, `Lexicon::string_literal_spans`), not a second
  spelling of the engine's lexis (draft round 5): a block comment nests, so a
  local reader that ended it at its first `*/` read `lower(w) /* a /* b */ c */`
  as `expr`; `U&"\0077"` is the name `w` it decodes to; a vertical tab
  separates (on 18; 16 refuses it). Measured on 16.15 and 18.6 for each shape
  in `a_label_reads_comments_and_literals_as_the_shared_scanner_does`. Of the
  words read as operators only `AND`, `OR`, `NOT` and `IN` are reserved; the
  others are operators only after an operand (draft round 6). Measured on 16.15
  and 18.6: `at`, `between` and `operator` name a column (`at::varchar` and
  `"at"::varchar` both name the copy `.._at_idx`); `like(..)`, `overlaps(..)`,
  `app.at(..)`, `app.operator(..)` and `app.between(..)` name a function by
  their word; `is`, `isnull`, `notnull`, `like`, `ilike`, `similar`,
  `overlaps` and `collate` name no column (a syntax error). `AT` is an
  operator only before `TIME ZONE` or `LOCAL`, and `OPERATOR` only as an
  unqualified `OPERATOR(..)`. A cast's type is named as the catalog names it, with its
  modifiers left out but the one that picks the type: `float(p)` is `float4` up
  to a precision of 24 and `float8` past it, `float` alone `float8`. An `ARRAY`
  or `SETOF` type is named as its element (`int ARRAY` is `int4`). Measured on
  16.15 and 18.6 over the key word types that take a modifier (`float`,
  `numeric`, `bit`, `character`, `interval`, `time`, draft round 4); no other
  modifier changes the name. An own with no name is not asked: the engine names it, and
  retries past a name a copy holds.
- **The foreign-key rule.** A key binds to the older of two unique indexes over
  its columns. Measured: the parent's new unique index `ev_kv (k, v)`, then the
  own `ev_2_kv`: a key referencing `ev_2 (k, v)` binds to the copy
  `ev_2_k_v_idx`, whether added in the same plan or a later one; so do copies
  of a new primary key (`ev_2_pkey`) and unique constraint (`ev_2_v_k_key`, its
  columns in another order). A partial or expression unique copy is never bound,
  and the key binds to the own. So an own unique index, key or primary key built
  after the copy of a unique index (with no predicate and column keys only), key
  or primary key **this plan adds** to the parent over the same columns, that a
  key **this plan adds** references, is refused: a new
  key, or one added again because the plan drops or rebuilds what it was bound
  to (draft round 5). The keys added are read once per plan, by the partition
  they reference, so an own reads no declared table for them (draft round 7). A key the plan leaves standing keeps the index it is
  bound to, a standing unique `(v, k)` beside the parent's new `(k, v)`, which
  cannot take it (`adopts` compares positions), and an own `(k, v)` the plan
  adds: nothing binds the key again, so nothing is refused. Nor is a key the
  plan adds where the partition holds an older unique index, key or primary
  key over the same columns (with no predicate and column keys only): one
  standing that the plan neither drops nor builds again, or one its creation
  builds ahead of a copy built apart (draft round 6). Measured on 18.6: a
  standing `ev_2` with a unique index, a unique constraint or a primary key
  over `(s, k)`, then the parent's new unique `(k, s)` and the own `(k, s)`: a
  new key referencing `ev_2 (k, s)` binds to the standing one; with that
  standing index partial, or dropped and created again after the parent's, it
  binds to the copy `ev_2_k_s_idx`. The same columns are the
  same count and the same set, as a key's are compared, so a parent's unique
  index over `(k, k)`, which the engine takes, does not back a key to an own's
  `(k, v)` (draft round 4). Such an own is refused, naming the key and the
  parent's object. An own primary key with no name is asked too, and named as
  the engine names it (`Dialect::unnamed_primary_key_name`, `ev_2_pkey`). A key
  on a copy is not read back: the apply that adds it fails on its read-back,
  "enforced against a uniqueness on the referenced table that this pull left
  out" (measured through `pbps`). So the remedy is to leave out the parent's
  object, and the key binds to the own (applied by the live test), or the key;
  leaving the own out, or adding the key in a later plan, binds it to the copy
  all the same. A parent's that stands already is not asked: its copy was older
  than any own a plan could build there before this entry too, and this entry
  does not change that binding. An own a created partition's `CREATE` holds is
  older than what the plan adds to a standing parent, and is asked only where
  the plan creates the parent too.

**Not asked here: copies standing before the plan.** A copy the engine built in
an earlier plan, of a parent's index that stands, holds its name in the schema
as a planned one does. The set above holds only the copies this plan builds:
a standing copy is not a change of this plan, and the model keeps a
partition's own and leaves its clones out. Whether another check meets an own
named as a standing copy is not settled by this entry (found in draft round 5).

**A resolver's bootstrap** (`pbps_diff::bootstrap`, for the resolver's scratch
and the rehearsal) forms the declarations from nothing, so every partition and
its parent count as created, and every own as built after its copies. The
scratch does build them so: a standing tree whose own holds the name its copy
takes from nothing (the own built first, the copy then numbered) fails there,
"relation already exists", and is refused by the copy-name rule as an ordinary
plan from nothing is. A standing own under a name no copy takes plans. The
foreign-key rule is not asked there: the scratch reads no key back, and a key's
binding in it is nobody's evidence. `bootstrap` says so by passing
`Purpose::Scratch`, and every other plan `Purpose::Deployment`. Round 3 read it
from `Rebinding::Evidence`, which the resolver's own deployment plans
(`resolver::ordinary`, `resolver::prepare`) pass too, so a resolved `plan`
skipped the rule (draft round 4).

**Rejected: refusing every name of the copies' form** (round 2). Round 2
refused an own under any name of the form `<leaf>_<anything>_<label>[n]`,
since which retry a copy takes is not predicted. It refused names no copy can
take: a primary key's `<leaf>_pkey` under a parent with none, an index's whose
column part is no copy's (`ev_2_note_idx` beside the parent's `(v)`), and so
every standing tree whose own has the engine's own default name, in a
resolver's bootstrap, whatever the plan changed (draft review round 3). The
per-copy rule refuses only the names a copy it is built after can take, at the
cost of reading an expression's label from its text. Round 1 predicted one name
for each copy and missed the retry; the per-copy rule answers every retry.

The parent alone is asked. A grandparent's index reaches a leaf through the
sub-partitioned parent's copy and takes the leaf's own as a parent's does
(measured), but nested partitioning is not held: `check_partitions` refuses the
declaration and the reader leaves such a tree out, so no plan meets it.

Amends DEC-2448.7 (the declaration rule and the differ's refusal of an own the
plan adds) and DEC-1671.1 (the three refusals above).

Pinned by `a_partitioned_parents_indexes_change_and_a_partitions_own_is_not_taken`,
`a_parents_new_exclusion_comes_before_an_own_the_plan_adds_and_rebuilds_a_standing_one`
(formerly `a_parents_new_exclusion_rebuilds_a_standing_own_and_refuses_one_the_plan_adds`),
`a_partitions_own_exclusion_equal_to_its_parents_is_accepted_and_a_foreign_key_twin_is_not`,
`an_own_unique_index_built_after_its_parents_new_unique_copy_that_a_key_references_is_refused`,
`an_own_built_after_its_parents_copies_under_a_copys_name_is_refused`,
`an_unnamed_own_primary_key_a_key_references_is_asked_by_the_key_rule`,
`a_resolvers_bootstrap_refuses_only_an_own_its_copy_takes_the_name_of`,
`a_resolvers_deployment_plan_asks_the_key_rule_its_bootstrap_does_not`,
`an_own_built_with_its_partition_meets_only_the_copies_standing_then`,
`a_parents_repeated_key_column_is_not_taken_for_an_owns_other_column`,
`an_own_named_as_a_sibling_partitions_copy_in_its_schema_is_refused`,
`a_foreign_key_the_plan_leaves_standing_does_not_refuse_an_own_built_after_a_copy`,
`each_planned_copy_is_named_only_at_the_names_owns_ask_of_it`,
`the_key_rule_reads_no_table_for_each_own`,
`a_copy_is_named_at_the_names_asked_of_it_alone`,
`a_label_reads_comments_and_literals_as_the_shared_scanner_does`,
`an_operator_word_names_a_column_or_function_where_no_operand_comes_before_it`,
`a_copys_name_is_its_own_copys_and_no_other_copys`,
`an_expressions_label_is_the_engines`,
and on 16 and 18 by `support/exclude2448_partitions.rs`:
`a_created_partitions_own_index_the_parents_new_one_might_take_is_built_after_it`,
`a_key_on_a_created_partitions_own_index_the_parents_new_one_might_take_is_refused`,
`a_key_on_an_own_index_built_after_its_parents_new_primary_key_is_refused_and_its_remedy_holds`,
`a_created_partitions_own_under_its_parents_copys_name_is_refused_before_anything_runs`,
`an_own_an_attach_builds_after_its_copies_under_a_copys_name_is_refused`,
`a_partitions_own_exclusion_equal_to_its_parents_plans_applies_and_reads_back_on_18`,
`a_declared_twin_exclusion_is_kept_through_a_parents_add_an_attach_and_a_rebuild_on_18`
`a_partitions_own_exclusion_the_parents_would_take_is_declared_and_one_left_out_is_dropped`,
by `resolved_adds1671.rs`: `a_resolvers_bootstrap_plans_a_standing_own_no_copy_takes_the_name_of`,
and by `pbps-pg`'s `live.rs`: `a_partitions_copies_take_the_names_the_dialect_answers_for`.

Formats: none. The plan already carries an `AddIndex` on a created table's
partition, and the declaration document already holds a partition's `exclude:`.

<a id="dec-3406-6"></a>

**DEC-3406.6. Ordering keeps no frozen copy of an old pass and no chain that
only reproduces an old order; a test pins a plan by its own expectations, and
the verifier and the final check of `finish` guard every order (#3406).**

**Context.** #1959 converted the ordering passes to constraints settled by
`Schedule` and kept the passes it replaced as frozen `cfg(test)` copies:
every test build compared the new result with the old one, byte for byte
(DEC-1959.1 to DEC-1959.5). pbps is unreleased and no plan was ever saved
outside the test suites (#3406), so there are no old bytes to stay equal to.

**Removed.** The frozen copies and what only they used: the CLI's test-build
copies of the deployment passes and their comparing wrappers (the
`cfg(not(test))` re-export that swapped them in is now unconditional), the
frozen CLI schedule, the RLS settlement, the role depth walk and sort, the
expansion driver, the table split, the parent-default restoration, the
function hold with its free-chain check, the schedule adapter of master
0582bcb4, the saved-plan validator, and the script renderer of a7352b65 and
its three mounts. A test that compared with a frozen copy keeps every
assertion about the plan itself; one that had no other subject is deleted.

**What still guards an order.** The verifier (`order::shadow`) runs on the
canonical route in every debug and test build, the final check of `finish`
in every build, and the commutation suite on both engines. Each pass's tests
state the order they expect. The engine checks named `success_oracle`,
`failure_oracle`, `pbps_oracle_cap`, `spelling_oracle` and
`a_corrupted_cut_order_is_rejected_by_the_same_oracle` are not frozen copies
and stay.

**The byte-identity chains go too.** Three production chains existed only to
reproduce an old order. Without them only an edge orders two steps.
`Schedule`'s Sink tie-break emits, of the steps that are ready, the one
earliest in the base order: steps that wait for nothing keep their base
order, and a step that waits sinks to right after what it waits for, so it
can end after a later step that nothing orders it against (in the role test
below, `leaf` ends after `unrelated`). Sink is therefore not a substitute for
an edge, and the order each pass must keep is still one:

- Role drops: the depth-layer barrier and the same-depth peer chain of
  DEC-1959.1. A holder still precedes each member it holds (DECISIONS 127);
  a member now follows its own holder instead of every role of the layer
  above it. `member_depth` stays the differ's class-sort rank.
- Function windows: the free chain of DEC-1959.3. Free steps wait for
  nothing, so Sink keeps their order and no plan changes. A declared edge
  that points back between two free steps, which the chain turned into a
  cycle refusal, is followed; the differ already orders modules by
  `depends_on` and refuses a cycle of them, so no `plan` reaches the pass
  with one. A cycle among free steps alone is named as the schedule names
  it, not explained as a column waiting for a function.
- Parent defaults: the Lexical chain that reversed restored peers
  (DEC-1959.4). Each restoration still follows the parent's final SET
  (DEC-1581.1); two partitions' restorations keep their base order, so
  `[Ra, Rb, P]` becomes `[P, Ra, Rb]`.

Measured: no golden file changed, and no existing expectation besides the
multi-branch role test, whose layered order is now `unrelated, first_root,
leaf, second_root, branch, shared`, and the two tests that pinned the
chains themselves. The live
`a_function_rebuilt_under_partition_defaults_keeps_each_partitions_own`
renders the same script with or without the parent-default chain.
DEC-1959.2's expansion moves no step and kept no chain. The holder edges,
the new-table expression chain and the slot projection of role drops stay;
they keep orders a plan needs.

Formats: none. Saved-plan fields, versions and fingerprints are unchanged.

Pinned by `every_holder_is_dropped_before_its_members_across_multiple_branches`,
`a_member_cannot_be_dropped_before_its_holder`,
`sibling_restorations_follow_the_parent_in_their_base_order`,
`a_declared_edge_between_free_steps_of_a_window_is_followed` and the negative
`a_cycle_between_free_steps_of_a_window_is_still_refused_by_name`.

<a id="dec-3296-1"></a>

**DEC-3296.1. A bare expression key's package default class is named by the rehearsal alone; `plan --db` binds no expression on the target to discover a default operator class (#3296).**

DEC-2448.10 left one gap: `validate` cannot type an expression offline, so a GiST key such as
`((room + 0))` with `btree_gist`, declared with no class, was refused only as "does not converge"
(with a resolver) or rolled back at the apply as a target that moved (without one). Neither named the
class. Measured on 16.15 and 18.6 through the tool, before this entry.

| Declaration | Before | Now |
|---|---|---|
| `plan` through the resolver, a bare GiST index or exclusion key | `error: the plan does not converge`, listing `- index`, `+ index`, `- exclusion constraint`, `+ exclusion constraint` | the rehearsal names the class, once for each object |
| `plan --db` with no resolver selected (a connected plan that is not rehearsed), a bare GiST key | a plan, with no finding | a plan, with a warning `plan.operator-class-unasked` for each such key |
| `apply` of that plan, where the class is a package's default | `moved while this plan was running, and not because of it`, rolled back | unchanged |
| a bare GIN expression key (with `btree_gin`) | refused offline by `validate` already: GIN holds an expression key only under a class a package provides | the same refusal, with `plan.operator-class-unasked` listed after `validate`'s findings |

**Rule.**

- **The rehearsal names the class; the target is never asked.** The engine types an expression only
  by parsing it, and parsing runs project code. Over rounds 3 to 5 a describe of a bare key on the
  planning connection, guarded as every bind of DEC-2378.1 is, was found to run it through, each time
  by another road, and each fix named the next: a `NULL` in the key, or in the stand-in table that
  gave it its columns, calls the input routine of the type it takes unless that is strict; a `NULL`
  takes its type from a cast, a function's signature (`app.g(NULL)` types as `app.unsafe`, and the key
  writes no type name) or an operator's, so no reading of the key's text can vet it; an operator on
  the path, such as `=(oid, integer)` in a project schema, wins over the coercion the built-in
  needs; a literal of a container of a domain runs the domain's CHECK, which can call any function
  (DEC-1663.1); and a routine in `pg_catalog` is not built in because it is there (a superuser can
  install one), so the guard's own sets were wrong by their schema test. Each of these is a read that
  a read-only transaction and a rolled-back savepoint do not undo: the routine has already run. So
  `plan --db` prepares or describes no expression of the declarations on the target connection **to
  discover its default operator class**, and reads no catalog set for that. The cost: where nothing
  rehearses the plan, a bare expression key gets no class named.
- **What this does not say.** It is not a promise that `plan --db` never binds a declared expression on
  the target. `review_plan_sites` still binds index and exclusion expressions there for admission
  (DEC-2378.1), and that bind can run project code on the inputs the live test excludes. It is a
  separate mechanism with its own design issue (#3424), and this entry does not change it.
- **Rejected: the guarded describe.** Describing the key over a stand-in of the table's declared
  columns, behind guards that vet every input path first, was built and measured on 16.15 and 18.6
  (a stand-in of `NULL::<type> AS <column>`; a set of the types whose input routine is not built in and
  not strict, read once and revalidated against the server's snapshot at each commit; a lookup of the
  column types pinned to built-in operators; the dropped and updated extensions' members read to
  withhold keys). It is rejected as a class: a guard has to know everything the parser may call before
  it parses, and the parser calls what the text names and what its types infer. A judgement by the
  names a key writes was rejected on the way, because a `NULL`'s type is inferred from signatures.
- **What `plan --db` says instead.** Every declared GiST or GIN index expression key, and every GiST
  exclusion expression key, that names no class is reported as a key the target was not asked about
  (`Schema::bare_expression_keys`), on an engine with packages. A GIN exclusion is not: `validate`
  refuses its method whatever class a key writes, so a class would not help and its refusal is the
  only advice. The finding is a warning where the plan is made without a rehearsal and an expression key is
  the only thing unknown: a GiST key whose default is the engine's own (`int4range(a, b)`) is a valid
  plan, so nothing is refused for want of an answer. Where the declarations are refused anyway, as a GIN
  key is by `validate`, or because an unrelated declaration is invalid, the line is listed after
  `validate`'s findings and apart from them: in JSON its id is `plan.operator-class-unasked`, its severity
  stays a warning (only `validate`'s findings are errors, so a valid bare key needs no edit; in JSON a
  later refusal of the plan reports it too), and
  `dialect.rejected` stays `validate`'s; in text it is labelled as the planner's advice, not as a word of
  the target, which was not asked. The advice follows the
  key's method, because the two are refused at different points: a **GiST** key reaches the rehearsal, so
  the line says to leave the class out where the default is the engine's (writing it is refused) and to
  write `opclass:` to name a package's default (a plan through a resolver scratch names the defaults it
  recognises), or to choose a supported non-default class (`ext.gist_trgm_ops` for `lower(body)`); a **GIN**
  index expression key is refused before any rehearsal, so a scratch never names its class, and the line says to
  write the supported class with `opclass:` and offers no scratch retry. No connection is made for it, and
  none on an engine with no packages.
- **A plain column key** stays `validate`'s, offline (DEC-2448.10); the pull reads what the catalog holds.
  Nothing is prepared for it.
*The rehearsal* (`rehearsal.rs`, `Dialect::unnamed_default_class`):

- The rehearsal names the class where it compares what the plan built with the declarations. An index or
  an exclusion constraint that remains different, where the declared key gives no class and the engine
  read back a schema's own class that the default-class table in `index_policy.rs` lists as the package's
  default under that method, gets a line for each such key with the class to write
  (`opclass: ext.gist_int4_ops`). The drop and the add that make it up give no line of their own.
  This holds only where those classes are all that differs: taken off what the engine holds, it is
  the declared definition again, by the differ's own equality. Anything else that differs keeps the
  drop and the add, since advice about a class would hide it. An expression's text is read as the
  declared one by then (DEC-1169.2), so a respelling is no difference here.
- The class is the one the engine read back, so it is exact for the expression's type; the table only
  says the class is a package's default and which package. Any other difference between the two keys, a
  class the table does not list, or a drop with no add stays the generic finding.
- A plain column key stays `validate`'s, offline (DEC-2448.10).
- The rehearsal core names no engine (`structure_tests.rs`), so the question is the dialect's:
  `Dialect::unnamed_default_class`, default empty, which PostgreSQL answers from the table in
  `index_policy.rs`. It returns the reason and the class the engine read back, and the rehearsal writes
  the class as `fmt` and the pull do (`pbps_load::fmt`, over the class's canonical spelling), so a
  schema such as `Ext`, `a.b` or `a"b` is quoted and reads back as the stored class. The line is read
  by a person before it is pasted, so a character that draws nothing or moves the text around it
  (`escape::hides_or_moves`: a bidi override, a zero-width or tag character) is written as a YAML
  `\uXXXX` escape: `fmt::shown_scalar`, the same writer with that one addition. `fmt::scalar`, which
  writes the declarations, is not changed: the name compatibility fixtures pin its bytes.

**Limits.** The rehearsal names a GiST key only where the default-class table lists the class; for
one it does not list (`gist_inet_ops`, say) it reports that the plan does not converge, as it did
before. Without a resolver, a GiST key is planned, and where its class is a package's default, which the
engine reads back by name, the apply rolls it back as a target that moved (`deploy/guard/parts.rs` is
dialect-neutral); a key whose default is the engine's own (`int4range(starts, ends)`) reads back
without a class and converges. A GIN key has only `validate`'s refusal, since it is
refused before there is a plan to rehearse. A plan that is not rehearsed because the rehearsal is off
(`--no-rehearse`) or there is no scratch gets the warning like one with no resolver. The offline
`validate` and `plan` have no engine and are unchanged.

Formats: none. Both findings are text.

Pinned by `a_bare_key_on_a_packages_default_class_is_named_once`,
`the_class_a_finding_names_reads_back_as_the_class_the_engine_holds`,
`a_shown_scalar_escapes_invisible_characters_and_reads_back` (pbps-load),
`a_difference_that_is_not_an_unnamed_default_stays_structural` and
`a_class_is_advised_only_where_it_is_all_that_differs` in `rehearsal.rs`,
`a_bare_key_the_engine_built_on_a_packages_default_is_named` and
`only_a_packages_default_under_its_own_method_is_named` in `index_policy.rs`,
`a_refusal_keeps_what_the_plan_adds_apart_from_what_validate_reports` and
`a_bare_expression_key_is_reported_as_not_asked_and_only_it` in `deploy/tests.rs`, the keys reported by
`only_a_bare_gist_or_gin_expression_key_is_reported_as_not_asked` (pbps-model) and
`only_an_engine_with_packages_reports_a_bare_keys_class_as_not_asked`, and on 16 and 18 by
`a_bare_expression_key_on_a_packages_default_class_is_refused_naming_the_class`,
`a_resolver_plan_names_the_class_of_a_gist_key_and_leaves_a_gin_key_unasked` and
`a_connected_plan_binds_no_expression_key_to_discover_its_class`, whose target holds a trap of each of rounds
3 to 5 (a non-strict input type, a domain whose CHECK calls a function, `app.g(NULL)`, an operator on
the path) and in which none runs.

<a id="dec-3536-2"></a>

**DEC-3536.2. On SQLite, whether a check, an index predicate or an index key holds a column is what the engine rewrites when the column is renamed, and the text scan stays only where the engine cannot say (#3536).**

DEC-3272.1 refused a column drop by name under any check, predicate or key whose text a scan reads as naming the
column, and DEC-3544.3 already held that a text only chooses a route. The scan holds a name for a call
(`length(b)` beside a column `length`), a type (`CAST(b AS c)`) and a collation (`b COLLATE nocase`), none of which the
engine binds to a column, and refused valid plans, offline and connected. This entry narrows DEC-3272.1 for SQLite;
PostgreSQL and SQL Server are unchanged (their facts are the catalog's, not asked here).

- **The question is the binding itself.** `reads::hold` runs it on a private, empty, in-memory database of the bundled
  engine (DEC-3171.1; `docs/ARCHITECTURE.md`: a dialect may ask one how a declared text resolves, and it reaches no
  target, file or network): a table `p` whose columns are the words of the text and a spare no text spells, the text
  held as a check (`CHECK (<text>)`), as an index predicate (`CREATE INDEX .. ON p (spare) WHERE (<text>)`) and as an
  index key (`CREATE INDEX .. ON p ((<text>))`), then `ALTER TABLE p RENAME COLUMN <asked> TO <fresh>`, where `<fresh>`
  is a name no text spells, and the stored text is read back from `sqlite_schema`. The engine rewrites exactly the
  tokens it bound to the column. An index's stored text that differs from the statement written is held, one that is
  byte for byte the same is not; for the check the stored table text is compared after the column list and before the
  closing, where only the text stands, the list being the one thing the rename must change. Nothing is parsed by us:
  what is compared is the engine's own output. The connection is its own; nothing runs on a user connection.
- **A drop is not the question.** A text can compile again without the column with another meaning, so an accepted
  drop proves nothing. Measured on the bundled SQLite 3.54.1: with a column named `true` or `false` a bare `true`
  binds to the column while it stands and is the Boolean literal once it is gone, so `DROP COLUMN` is accepted and
  `CHECK (true > 0)` silently means another thing; the rename rewrites it. `rowid`, `oid` and `_rowid_` fall back
  to the implicit rowid the same way, and a double-quoted name to a string where the library allows it. Those are
  measured examples, not a list the code holds: the engine is asked, so a name with a fallback it has, or gets, is
  answered by its own binding. Two earlier designs asked a proxy and were wrong: a compile through the authorizer
  (`a > 0 OR (0 AND c > 0)` reads `a` alone, a compile folds `0 AND ..` away, and the probe's own table name could be
  spelt as a qualifier) and the drop (the fallbacks above).
- **Three answers, never two.** Rewritten: held. Left as written: not held. Anything else is "cannot say" and the scan
  decides, the stricter way: a holder that will not take the text (an unknown function, a subquery, a second
  statement, an unclosed quote, `random()` in an index), a rename the engine refuses (a column named `oid`,
  `rowid` or `_rowid_` as such), a stored text that is not the one written, a name qualified by any table (`t.b`,
  `main.t.b`, `p.b`, `t.'b'`: a scope the probe does not hold), a column the text does not spell as a word (`'c'`, a
  string). The holders that take the text must agree; if they differ the answer is "cannot say". An error never reads
  as "not held".
- **Measured**, drop against rename, over every row of `the_engine_says_whether_a_text_holds_a_column` (reports in the
  PR): they agree on every row but the fallbacks. `length(b) > 0` over `length`, `CAST(b AS c) > 0` over `c`,
  `(b COLLATE nocase) > 0` over `nocase` are not held; `b > 0`, `(b + 1)`, `length > 0`, `length(length)` over `length`,
  a name in `"…"`, `` `…` `` or `[…]` and `json_extract(b,'$.c') > 0` over `b` are held; `0 AND c > 0`, `1 OR c`,
  `c AND 0`, `CASE WHEN 0 THEN c END`, `coalesce(1, c)` and `iif(1, 2, c)` over `c` are held (a rename folds nothing);
  `true > 0`, `false OR b`, `TRUE` and `True AND b` over the column of that name are held, which a drop answered
  "not held". A question takes about 370 µs (800 questions 0.3 s, 3,200 questions 1.2 s) and is asked only of a text
  the scan says may name the column, for a plan that drops, renames or retypes one. The pinned rewrite is
  `the_engines_rewrite_of_a_bound_name_is_pinned`, so a library that rewrites otherwise fails there.
- **Where it is asked.** `Dialect::generation_may_read_column` (the differ's `refuse_holders_of_dropped_column`, a
  generated column's inputs) and `Dialect::may_name` (the ordering effects of `engine_effects`, a computed column's
  text, a module's scan) answer `scan && engine`: the scan keeps the first word and the engine is asked only of a
  text that may name the column; a view's or a trigger's text is no expression the holders take and keeps the scan.
  `generation_may_call` asked a call, a table or a type by the same method, so SQLite answers that by the scan alone.
  For every caller "the text is bound to the column" is the question or a safe over-approximation of it. No change in
  `pbps-dialect`, `pbps-pg` or `pbps-mssql`.
- **Offline.** The question needs no database, so the offline plan answers as the connected one: a drop that only
  spells the name is planned, one that reads it is refused by name.

Pinned by `the_engine_says_whether_a_text_holds_a_column`, `the_three_holders_agree_over_the_texts_they_take`,
`the_engines_rewrite_of_a_bound_name_is_pinned` and `a_column_is_held_only_where_the_engine_says_so` (`reads.rs`),
`a_name_the_engine_does_not_read_as_a_column_is_no_hold` (`dialect.rs`) and, through the tool,
`a_column_a_text_only_spells_is_dropped_and_what_reads_the_other_columns_stands`,
`a_column_named_like_a_literal_that_a_check_reads_is_refused_by_name` and
`a_check_that_reads_the_replaced_column_refuses_one_plan_and_two_alike` (`flow_sqlite.rs`).

<a id="dec-3540-1"></a>

**DEC-3540.1. A check, an index predicate or an expression key the plan keeps must read its words as the same things among the columns before the plan and among the columns after it (#3540).** The question: a text the differ plans no change for is written down once and read twice, under the columns the table has now and under the ones it will have. SQLite spells a name and a string alike, so a plan can leave the text byte for byte and move its meaning. Decided by the maintainer on 2026-12-20, after a design worked out on paper: an `ADD COLUMN` or an in-place rename that moves what a kept text reads is refused (decision 1); where the engine cannot say, the plan is refused too (2); the refusal states the table, the text, the word and what it reads as before and after, and names no route (3); the rename beside a rebuild is lifted in a second pull request, #3544 (4); views and triggers that name the table are not in this (5).

- **Why a read-back is not the answer, measured on the bundled 3.54.1** (`a_rename_keeps_a_dangling_double_quoted_word_a_string_and_an_add_does_not`). `ADD COLUMN blocked` leaves `CHECK (status <> "blocked")` as it was, and the word then reads as the new column: silent, `verify` clean. The same holds for `TRUE` and `FALSE` beside a column of that name. An in-place rename is another thing: the engine writes a double-quoted word that no column binds in single quotes on every rename of the table (`'blocked'`, whichever column is renamed, to `blocked` or to `z`), and rewrites a word it binds to the renamed column. The apply's read-back finds the text unlike the declared one and rolls the plan back, so a rename to the word is rolled back today and not silent. The refusal here says so before any statement. The rewrite on every rename is a separate matter (a kept dangling `"word"` and any rename of the table) and is not decided here (the rehearsal's answer for a rename or a drop is DEC-3323.1).
- **The question and its answer.** For each name the plan adds or renames (the old and the new name of a rename, an added column) that a kept text spells (the scan of DEC-3536.2: a string in single quotes is not spelt), `reads::binds(text, columns, word)` asks the engine on a private in-memory database, as DEC-3536.2 does, over the columns of the state: the table is made of the columns of the state the text spells, the text held as what it is (the differ says whether it is a check, an index predicate or an expression key, and the probe holds it as that and no other: a check takes a call an index refuses, such as `random()`), and the word renamed. The answer is a column (the engine rewrote the word), not a column (it did not, or the word is no column of the state and the text still stands over the table: a double-quoted word, a call, a type, `TRUE`), or cannot say (a bare name, a backtick or a bracket with no such column, a rowid name that is a column of the state, a qualified name, a holder that will not take the text). The plan is refused when the word is a column or cannot be said in either state. Binding does not depend on a type or a constraint (the table is made of names only).
- **The probe compares with a control** (and DEC-3536.2's `holds_column`, which shares it, answers by the same rule). The engine rewrites the stored text for a rename itself, whatever the renamed column binds: a double-quoted word no column binds is written in single quotes (see above), so "the stored text changed" is one step too wide. In the holder the spare column, which no text reads, is renamed first and the stored text read (the baseline, the engine's own output for a rename that binds nothing of the text); then the asked column is renamed and its stored text is compared with the baseline, engine output against engine output, the check's column list built from the names after each rename. Measured: the unrelated rewrite is complete after one control rename (a second rename of the spare changes only the new name's bytes) in all three holders (`a_rename_of_a_column_no_text_reads_is_the_whole_unrelated_rewrite`); the rows of both existing tables keep their answers; `length(status) > 0 AND status <> "blocked"` over {status, length} is not a column of `length` where it was held, and `"length" > 0 AND status <> "blocked"` still is. `holds_column` over `length(b) > 0 AND b <> "zz"` was not held before either (every word is a column of its probe table, so no word is dangling), so the control changes no answer of DEC-3536.2.
- **Which names are moved.** A name is moved when the column that answers to it, as the engine folds names (`fold_ident`), is not the same column before and after the plan: an added name, and both names of a rename between names the engine reads as different ones. A rename to another case of its own name (`a` to `A`) moves nothing: measured on the bundled library, the engine accepts it and stores every spelling of the kept text (`"A"`, `"a"`, `a`) as `"A"`; a column added under the old spelling beside it is a duplicate name the engine refuses. A dropped name is not asked, and neither is one the plan also adds, compared by the same folding.
- **A rowid name** (`oid`, `rowid`, `_rowid_`) that is no column of a state is "not a column" there, as for any name; the engine's other binding of it (the hidden rowid) changes no verdict, because a moved name is a column in at least one state and the plan is refused for that state. Measured, for a check and a predicate and for add, rename from, rename to and swap beside a kept `oid > 0`, `rowid > 0` and `_rowid_ > 0`: every shape is refused, the state in which the name is a column saying cannot say (the engine does not rename a column so named) (`a_rowid_name_that_a_plan_moves_is_refused_whatever_the_state_it_is_no_column_in`). No list of these names is kept in the code.
- **Measured rows** (`the_engine_says_what_a_word_binds_over_the_columns_of_a_state`): `"a" > 0` is a column over {a,b} and not over {z,b}; `status <> "blocked"` is not over {status} and is over {status,blocked}; `v <> TRUE` is not over {v} and is over {v,true}; `length(b) > 0` is not a column of `length` in either state; `a > b` is a column in both states of a swap; a bare `a` over {z,b} cannot be said; `oid`, `rowid` and `_rowid_` cannot be said in either state (a check cannot see the rowid, and the engine refuses to rename a column of that name); `0 AND c`, `c AND 0`, `1 OR c` and `c * 0 = 0` are held where `c` is a column.
- **What the message says is of the declared text in the two column sets**, true for an added column and for a rename alike: the engine reads the word as not a column, a column or something it cannot say among the columns before the plan, and as the same among the columns after it.
- **What is asked.** A text is kept when it is equal in the base, with the plan's renames applied, and in the declaration. A name is moved when the plan adds or renames it. A name the plan drops is not asked, and neither is one it drops and adds again: a kept text that reads a dropped column is refused by the drop itself (DEC-3272.1, DEC-3536.2), double-quoted or not, and asking again would say it twice. A table that a rename beside a rebuild refuses (DEC-2950.42) is refused by that alone. Offline and connected plans ask the same, of the two Sides, with no database.
- **Where.** `Dialect::rebound_by_moved_names`, with a default that asks nothing: PostgreSQL and SQL Server are unchanged by construction (no edit in `pbps-pg` or `pbps-mssql`, no golden file). The pass is `schema_diff/rebound.rs`, called from `diff_surviving_table` after the constraints, so every plan asks, rebuilding or not.
- **Cost.** One question is two probes of one holder each: about 0.3 ms in a dev build with the control rename (800 questions 0.25 s, 3,200 questions 0.97 s). It is paid only for a kept text that spells a moved name.
- **Not covered:** views and triggers that name the table (a different holder, not measured); generated columns: a generated column is a name like any other to the probe (not measured on one, since a declaration of one is refused); and the rewrite of a double-quoted word on every rename, above.

Pinned by `the_engine_says_what_a_word_binds_over_the_columns_of_a_state`, `a_kept_text_is_rebound_only_by_a_moved_name_it_spells` and `a_rename_keeps_a_dangling_double_quoted_word_a_string_and_an_add_does_not` and `a_rename_of_a_column_no_text_reads_is_the_whole_unrelated_rewrite` (`reads.rs`), `a_kept_text_that_a_moved_name_would_capture_is_refused_by_its_text_and_word`, `a_text_the_plan_changes_or_a_name_it_does_not_move_is_not_asked` and `a_rename_beside_a_rebuild_is_refused_once` (`rebuild_fold_tests.rs`), `every_refusal_says_exactly_what_it_said_and_every_variant_is_built` (`split_pin_tests.rs`) and, through the tool, `a_kept_check_that_a_column_the_plan_names_would_capture_is_refused` `a_dropped_column_is_refused_by_the_drop_and_a_word_it_only_spells_by_the_rehearsal`, `a_kept_text_spelt_unlike_its_declaration_is_not_a_rewrite` and `a_dangling_quoted_word_beside_a_call_is_no_reason_to_refuse_the_plan` (`flow_sqlite.rs`).

<a id="dec-3557-3"></a>

**DEC-3557.3. The name-slot replay finds the holders of a slot by the slot, where equality is the only way two slots are one name (#3557; refines DEC-3122.1).** DEC-3122.1 left the scan alone because dropping the unanswered comparisons was enough at 5,000 steps. A plan that adds a column to each of N tables is the other shape: every claim compared with every holder, and the baseline's names were seeded by asking each of them of every claimed name, about N² comparisons each (19 of 20 stack samples of a plan that creates 3,000 tables, once the identity lookups were indexed). The rule is not restated. `same` is unchanged in meaning; its first test, whether two namespaces can hold one name at all, is now `NamespaceClass`, a function of the namespace that `same` itself calls. Two uses follow from it:

- **Holders by slot.** With no catalog facts and a verdict that drops the comparisons it cannot make (`Unknowns::Dropped`), `same` answers `Yes` for equal slots and for no others, so a claim, a read and a release look at the holders of their own slot, in the order they were taken (the order a scan meets them, so the first holder named is the same). With facts, the pairs the catalog reports alike are not an equivalence a key could carry, and with `Listed` every unanswered pair is an output: both keep the scan. A reader must not index them.
- **Seeding the baseline.** A baseline slot is held if some claimed slot may be it. With no facts `same` of two different slots depends on their classes and the engine's rule alone, so the question is asked of one claimed slot of the baseline slot's class (and of the slot itself, for an engine that compares by spelling), through `same`.

The old replay is kept as a test oracle (`order/slots/scan_oracle.rs`). Pinned by `finding_holders_by_slot_gives_the_verdicts_of_asking_every_holder` (a generated family of 120 seeds, five plan sizes, both engine rules, with and without facts, both verdict modes: the violations and the skipped list are equal), `a_claim_on_a_name_a_catalog_row_holds_is_refused_at_the_first_holder` and `the_replay_of_a_plan_over_forty_tables_compares_ten_times_what_four_tables_do` (48 and 480 comparisons; the scan makes 318 and 29,820). A step that frees or moves held names (a table or column drop, a table moved to another schema) asks every holder whether it goes, once per such step, as it always did, but takes out only the holders that go, each with its one position in its slot's list (no index is rebuilt; a step that removes nothing writes nothing), and a move leaves the holders that stay where they are, so the order a claim names them in is the order of the scan. Pinned by `a_plan_dropping_forty_tables_writes_the_index_ten_times_what_four_do` (52 and 520 writes; a rebuild per step makes 250 and 20,500).

<a id="dec-3557-4"></a>

**DEC-3557.4. The steps that ask which foreign keys reference a table ask one index, built once by the pass that reads them (#3557).** Five kinds of step ask it of the baseline: a table drop, a column drop, a column retype, a primary key change and a row delete. Each answered with its own walk of every table, once per step and in each of the two passes that read a plan's effects, so N such steps over N tables did N x N work. Measured in the release build over tables in a foreign-key chain, the walk of one kind of step took 26 to 33 ms of a plan at 400 tables, 134 to 185 ms at 800 and 665 to 775 ms at 1,600.

- **One walk.** `InboundKeys` holds the baseline's foreign keys under the table each references, a key to its own table included. `Cx::inbound(target, exempt, keep)` is the only reader, and the five functions are that lookup with their own filter. No function walks the tables for foreign keys but the one that builds the index.
- **Held by the pass.** `EffectsPass` owns the owners and the two snapshots a pass reads its steps against, and the index beside them, built on the first step that asks and not at all when none does. The answer depends on the baseline and on who owns each baseline name, and on nothing a step says: `InputOwners` hands every baseline spelling to the pass's owners, whatever address chain the step carries. `effects` is the pass of one step. The index is not kept in `Snapshot`, the identity file or the owners, for the reason DEC-3557.1 gives against a cache there: those are built and written at many sites, and a pass's own value cannot be read against another baseline than the one it was built from.
- **The refusals are the scans'.** Every scan read a table's owner before its keys, so the first table in map order whose owner could not be read refused the step, whether or not it had anything to do with it; a table drop alone passed over its own table before asking. The walk records the unreadable tables and raises nothing; each lookup raises the first of them that is not its exempt table. Two are recorded, which is enough: one table at most is exempt. A table with no recorded owner is passed over and a table with no keys adds nothing, as before.
- **The order is the scans'.** Tables in map order and a table's keys in name order, which is the order one walk appends them in.
- **Left alone.** `partition_default_gaps` (per retype) and `type_releases` (per dropped type) also read every table per step and ask nothing of foreign keys; the first took 23 ms of a plan of 1,600 retypes.

The five old scans are kept as test oracles. Pinned by `the_inbound_index_answers_as_each_scan_did_for_every_table`, `the_inbound_index_refuses_as_each_scan_did_when_an_owner_is_unreadable`, `a_drop_skips_its_own_owner_and_no_other_step_does`, `a_pass_walks_the_baseline_once_whatever_mix_of_steps_asks` and `a_pass_with_no_asking_step_walks_nothing_and_a_single_step_walks_once` (`operation/effects/tests.rs`); the counter is `inbound_walks()` behind the `count-index-builds` feature.

<a id="dec-3611-1"></a>

**DEC-3611.1. The order rows are supplied in is released by counters, built once (#3611; refines DEC-1545.1).**

- **What it was.** `data::supply_order` ran Kahn's algorithm by rescanning: each round it filtered every undone table and, for each, walked its whole set of needs, asking a `Vec` of the names (`contains`, linear) whether each need is one of them, until the first need not yet done. A chain of foreign keys releases one table per round, so the cost was rounds x candidates x the scan: quadratic work times a linear lookup. The number of lookups before a candidate's first unfinished need follows the order the needs sort in, which is the order of the names as strings: with names up to `t999` the first need of a table was mostly unfinished at once, and with four-digit names (`t1000`..) it was mostly finished. Measured on a chain with one declared row deleted per table, 1,000 tables took 6.4 s and 1,200 took 61 s (`names.contains` called 2.2 million times against 82.7 million), 1,600 about 350 s; the same chain with zero-padded names took 7.3 s at 1,200 and 13.5 s at 1,600. No foreign keys, or a star, was linear.
- **What it is.** One pass builds, once: an id for each distinct name, the needs of each name restricted to the names (the walk still goes through a table that has no `data:` block), a count of unfinished needs per name and, per name, the list of names waiting on it. A round releases the names whose count is zero when the round begins and then decrements their dependents; a name that reaches zero waits for the next round. Nothing re-reads a need set or scans `names`. The closure of the needs is still built per name (N(N-1)/2 entries on a chain of N, 0.26 s at 1,200, held as references with no clone of a name).
- **What does not change.** The order: a round emits every table ready at its start, in the order of `names` (not one released during the round); tables left in a cycle follow in the order of `names`; a table never needs itself, through a cycle either (the root is skipped at every depth of the walk); a name that is no table, or a need outside the names, is no wait; a name given twice is emitted once per occurrence, in the same round (the callers cannot pass one, the signature allows it).
- **Measured after** (release build, one run each): chain 400 / 800 / 1,000 / 1,200 / 1,600 tables 0.76 / 2.2 / 3.0 / 4.2 / 7.2 s, zero-padded names 4.2 s at 1,200 and 6.6 s at 1,600 (the two spellings now cost the same; before, 61 s against 7 s), no foreign keys and a star at 1,600 are unchanged (three alternating runs of both builds: 3.4 to 4.2 s before and 3.4 to 3.9 s after with no keys, 4.1 to 4.3 s and 3.7 to 4.1 s for the star). `plan-bench.py delete-rows` 400 / 800: 1.84 / 6.03 s before, 0.74 / 1.85 s after; the other shapes are unchanged.

The previous function is kept as a test oracle (`supply_order_oracle`, counting its `names.contains` checks in the counter the new function counts its releases in). Pinned by `generated_graphs_come_out_as_the_oracle_has_them` (4,000 seeded random graphs with random subsets, orders, repeats and names that are no table, each in both spellings, 8,000 cases), `named_shapes_come_out_as_the_oracle_has_them`, `a_round_does_not_emit_a_table_that_became_ready_inside_it`, and, for the cost, `the_work_on_a_chain_does_not_depend_on_how_the_names_sort` (719,400 releases on a 1,200-chain, the same for both spellings; the old loop under the same name counts 82,679,450) with `the_oracles_checks_see_the_difference_the_pin_holds_to`.

<a id="dec-3557-5"></a>

**DEC-3557.5. The module edges are a value of the pass: built at most once, only when a change reads them, and the guessed ones never to be thrown away.** `parts_in` built the pass's modules, its functions and the edges between modules (declared and guessed, one text question for each ordered pair of modules) for every change it was asked about, and `constraints_in` built the guessed edges and read them only under `infer_modules`. On a PostgreSQL project of new tables, functions and triggers the plan was quadratic to cubic in the number of modules; on the shapes below it is now linear to quadratic.

- **One value.** `ModulePass` (`order/generated.rs`) holds the pass's changes and builds, each at most once and on first ask, the modules, the functions and the edges. `expand_in` makes it once before its loop; `plan.changes` is replaced only after the loop, so the value never outlives what it read. The resolver's table pass makes one for all its changes, with the module declarations of the desired schema read once. The providers of a consumer are read from the edges by an index, and in the edges' own order.
- **Asked only when needed.** `parts_in` asks for providers only when it pops a prerequisite that is a module. `constraints_in` always has the declared edges and builds the guessed ones only when `infer_modules` holds. No caller runs the inference to drop its result.
- **Left alone.** The inference itself (`infer_module_dependencies`) still asks one question per ordered pair of modules whenever the edges are needed, and a table whose generated column names a function still checks every module against its text. Both are quadratic in the modules; at 800 tables each with a generated column naming its own function the plan takes 12.0 to 12.7 s, and at 800 tables of which one has such a column 2.2 s, the difference being the per-column check (attributed by the difference, not profiled).

Measured on one machine under load, three alternated runs of `plan` with no git baseline, release builds of the commit before and after, PostgreSQL offline. Walls in seconds, the range of the runs:

| shape | N | before | after |
|---|---:|---:|---:|
| independent functions | 1,600 | 4.24–4.59 | 0.10–0.11 |
| functions in a chain | 1,600 | 4.93–5.33 | 0.10–0.11 |
| views over functions | 1,600 | 12.16–12.82 | 0.21–0.22 |
| tables with a trigger and a shared function | 200 | 13.05–13.42 | 0.05 |
| tables with a trigger and a function each | 200 | 56.59–57.54 | 0.06–0.07 |
| tables with a trigger and a function each | 1,600 | not run | 0.64–0.65 |
| tables in a key chain, a function and a trigger each | 200 | 135–163 | 0.09–0.13 |
| tables with keys, checks, a view, a function and a trigger each | 200 | 192–197 | 0.28–0.32 |
| tables with a generated column naming a function | 400 | 100.4–101.1 | 2.60–2.74 |
| the same, one table of the N | 400 | 104.8–116.7 | 0.58–0.70 |

For N = 40 tables with a trigger and a function each, 80 modules, the edges are built 0 times when no table reaches a module, and once for the pass when one table does, when five do and when all forty do; that build asks 6,320 pair questions (80 × 79) in each case. The plans (the JSON without `created_at`, and the SQL) are the same before and after on eight shapes of 15 to 40 tables.

Pinned by `tables_with_no_generated_column_never_build_the_edges`, `the_edges_are_built_once_whether_one_table_reaches_a_module_or_all_of_them_do`, `a_prerequisite_that_reaches_a_module_builds_the_edges_and_a_plain_table_does_not`, `the_shared_pass_gives_each_change_what_a_pass_of_its_own_gave`, `the_edges_of_the_pass_are_the_edges_of_the_eager_function_in_its_order` and `the_constraints_build_the_guessed_edges_only_when_a_constraint_wants_them` (`order/generated_tests/module_edges_tests.rs`); the counters are test-only. The eager `module_dependencies` is kept as the test oracle. `scripts/plan-bench.py` carries the shapes `pg-functions`, `pg-triggers` and `pg-generated`.

<a id="dec-3323-1"></a>

**DEC-3323.1. The SQLite rehearsal refuses a plan whose statements rewrite a kept check or index predicate that the plan does not write, by the comparison `apply` makes of it (#3323).** A double-quoted word that no column binds is stored again in single quotes by `ALTER TABLE .. RENAME COLUMN` of any column of the table, and by `ALTER TABLE .. DROP COLUMN` of a column the text does not read (measured on the bundled 3.54.1, for a check and for a filtered index predicate). The differ cannot see it (DEC-3540.1 asks only the names the plan moves), the rehearsal read the difference as a spelling difference that converged, and `apply` refused the result as "moved while this plan was running, and not because of it", rolled back and recorded `failed`: a plan that could never apply, with words that blamed another session. The answer follows the decisions already made for this family, and is not a new choice: the rehearsal refuses a plan whose statements rewrite what the plan does not write (DEC-3165.1, for views and triggers), and a refusal over a kept text states what was read and names no route (DEC-3540.1). So: refuse, do not restate; no route in the words; the rehearsal uses the apply's own comparison.

- **One comparison.** `PartChanges::kept` (`deploy/guard/parts.rs`) returns the parts that read differently (`PartMoved`: table, part, and the text of each side where the part has one: a check's expression, a filtered index's predicate) and each caller words them. `apply` words them as before, byte for byte (`as_apply_says`); the rehearsal words them with `as_the_plan_made_it`. `moved_kept_parts` (`deploy/pinned_movement.rs`) is the rehearsal's entry: the same `PlanNames`, `TableChanges`, `ColumnChanges`, `PartChanges`, `CreatedChanges` and `Tables` rename undo, the same skip of a part the plan writes, a table asked only where it stands on both sides and the plan names it. It makes no read: its two sides are the plan's read of the target (`read_back`, now passed whole as `Plan::read` in place of its modules) and the scratch's read that `rehearse_in` already makes (`Findings::scoped`, moved out, not cloned).
- **Scoped as DEC-3165.1 is.** The comparison is in `rehearse_connected` of the SQLite plan session, beside the module comparison, which it leaves as it was (same words, same tests; folding it into the same call would not have made the diff smaller). PostgreSQL and SQL Server take the trait's `rehearse_connected`, which compares neither, so their plans are unchanged by construction. `plan --db` is the only caller (read from code); offline `plan`, `apply` and `--no-rehearse` are as they were.
- **Agreement of the two reads (read from code).** `apply` refuses unless the database's scoped read has the checksum the plan holds (`drift_checksum`, which covers every part of every table), so apply's `before` has the parts of the plan's read; the plan's `read_back` is that read with only the rows set. The undo inputs are the saved plan's changes and `ids`, which are `resolved.ids`, the identities of the plan's desired side that the rehearsal holds as `desired.ids`.
- **Why the exact comparison is safe.** The scratch is a page copy of the target's file, made in memory (`pbps_sqlite::rehearsal::scratch`, called by `rehearse_connected`; the base statements the rehearsal replays are empty), so every part starts with the text the target stores, and the plan's read and the scratch's are the same catalog reader's: a text that the declarations or the ledger spell otherwise (the ledger holds what a plan wrote as declared, ` b>0 `, where the engine stores `b>0`) is not on either side of the comparison (read from code). Measured: a check and a predicate declared ` b>0 ` over a database made with `CHECK(b>0)` and `WHERE b>0` are restated once by a plan (a written part), then stand with a declared text unlike the stored one and no change to plan; a plan that renames another column of the table is planned and applied and the stored texts are unchanged (`a_kept_text_spelt_unlike_its_declaration_is_not_a_rewrite`).
- **Words.** The table, the part (check or index and its name) and the text before the plan's statements and after them, and that the statements made the change: "after the plan's statements ran on a copy of the database, a part of a table that the plan does not write was changed by them: main.t check `ck`: before the plan's statements `b <> "zz"`, after them `b <> 'zz'`", with the remedy "nothing was written". No route, no mention of another session.
- **What stays as it is.** A plan that restates the part (a rename that the declaration follows, which plans as a drop and an add of the check) or rebuilds the table is not refused: measured, a check and a predicate holding a dangling `"blocked"` beside a retype that rebuilds the table plan and apply with and without the rehearsal, because the plan writes the parts. `--no-rehearse` writes the plan and `apply` refuses it in its own words, as before. The shapes of the issue's table (a kept text that spells the renamed name) are refused by DEC-3540.1 before the rehearsal runs.
- **Measured over the suite.** The whole `pbps-cli` suite (`flow_sqlite` and every other target) ran with the refusal in place: two tests, which planned a drop beside a dangling `"zz"` and did not apply it, now meet the refusal, with the two texts `length(b) > 0 AND b <> "zz"` and `b <> "zz"` before, the same with `'zz'` after; no other test changed. No false refusal was found.
- **Not decided here / not checked.** A text rewritten in a part kind that has none of its own (a foreign key, a unique key) shows no text in the words, only the part; no such rewrite was found. Views and triggers are DEC-3165.1's. `rename-table` was not re-measured; the engine leaves a text as written for `RENAME TO` (the issue's comment, not re-run). The live PostgreSQL and SQL Server suites were not run (no engine here); no code they run changed behaviour (`Findings::scoped` is filled and not read).

Pinned by `the_kept_parts_that_the_statements_moved_are_returned_for_each_caller_to_word` (`deploy/guard/tests.rs`: the same movement is refused by `refuse_pinned_movement` in `as_apply_says`'s words, and a standing text, a part the plan writes and a table the plan does not name are not returned) and, through the tool, `a_plan_whose_statements_rewrite_a_kept_text_is_refused_at_plan`, `a_dropped_column_is_refused_by_the_drop_and_a_word_it_only_spells_by_the_rehearsal`, `a_kept_text_spelt_unlike_its_declaration_is_not_a_rewrite` and `a_dangling_quoted_word_beside_a_call_is_no_reason_to_refuse_the_plan` (`flow_sqlite.rs`).

<a id="dec-3623-1"></a>

**DEC-3623.1. A text is read once for all the names asked of it, and a name the text does not hold skips the exact question; held `PublicExecution` steps are put back in one merge.** Issue #3623, on DEC-3557.5, which left the pair scans alone.

- **Measured before** (release build, one offline `plan`, counters in a patch that was not committed; PostgreSQL, N new tables each with a generated column naming its own function; 200 / 400 / 800). Three loops were pair scans over module texts: each table against each module's text (`constraints_in`, `generation_names_table`) asked 40,000 / 160,000 / 640,000 pairs and lexed 2.0 / 8.1 / 32.6 MB in 263 / 1,014 / 4,190 ms; each module against each other module (`infer_module_dependencies`) asked 79,600 / 319,200 / 1,278,400 questions over 4.0 / 16.2 / 65.0 MB in 141 / 511 / 2,182 ms; each part against each module (`calls::add`) 80,000 / 320,000 / 1,280,000 pairs in 76 / 296 / 1,227 ms. The loop the issue guessed (`parts_in`, each generated expression against each function) was 1 % of the wall (143 ms of 11.9 s at 800). In `pg-functions` at 1,000 / 3,000 / 9,000, `settle_public_execution` read 1,499,500 / 13,498,500 / 121,495,500 steps looking for the place of each held step and took 8 / 84 / 1,072 ms of 101 / 439 / 2,487 ms.
- **The rule: skip only a certain no.** `Dialect::generation_names_of(text)` returns what the text can name (`TextNames`). Its contract is one way: where `generation_may_call`, `generation_calls` or `generation_names_table` says yes, the set says yes. The default says every name may be there, so SQL Server and SQLite ask as they did. PostgreSQL's set (`generated/names.rs`) is the identifiers of the text and of each string literal's contents, read by the very tokenizer `mentions` uses (`impact::tokens`, so the two cannot disagree on what a token is); it ignores what only narrows a match (a reserved word needing a dot) and answers "may" for a table name too long for its array spelling. `pbps-diff` holds no text rule: `Lexed` (`order/generated.rs`) pairs a text with the set and asks the exact question only of a name the set holds. It is used by all three loops, by the module reads of `parts_in`, by `split_moving_defaults` and by the `calls` closures of `parts_in`; every cache (module texts, part texts, `table_use` per change) is read once for the pass, on the first ask.
- **The order is untouched**: the loops and the order edges are pushed in are as they were. The plan listing of `pg-generated` 60 and 200, `pg-functions` 1,000 and `pg-triggers` 400 is byte for byte the one the commit before made (compared with `cmp`; only the random identities written beside it differ).
- **Measured after** (counters, N = 200 / 400 / 800): exact `may_call` 800 / 1,600 / 3,200, exact `names_table` 0 / 0 / 0, 3,400 / 6,800 / 13,600 texts lexed. Release builds of the commit before and after, `plan-bench` alternated, three rounds, medians in seconds: `pg-generated` 200 / 400 / 800 from 0.94 / 3.21 / 12.39 to 0.13 / 0.28 / 0.71 (exponent 200 to 800 from 1.86 to 1.24); `pg-functions` 1,000 / 3,000 / 9,000 from 0.09 / 0.33 / 2.14 to 0.09 / 0.23 / 1.01; `pg-triggers` 400 / 800 / 1,600 from 0.21 / 0.44 / 1.12 to 0.21 / 0.45 / 1.00; the SQLite shapes `create-tables` and `add-column` at 1,600 from 2.03 and 2.60 to 1.80 and 2.64 (no change beyond the spread of the rounds). No SQL Server shape exists in `plan-bench`; SQL Server takes the default set and was not measured.
- **Held steps.** `settle_public_execution` finds each held step's place from one pass (the last module that creates or alters its routine, the first role, grant or data-mode step) and builds the result in one merge. Where several land in one gap, those put after a module come first in reverse order of holding and those put before an anchor or last follow in order of holding, which is what putting them back one at a time did; `PublicDecisions` holds the routine of each step, read when it is taken, so no step of another kind can be held.
- **Left alone.** The pair loops still run (a lookup per pair, no lexing): `pg-generated` is not linear, 1.24. A sampling of `pg-functions` at 9,000 puts 24 of 150 samples in `slots::preceding` and 6 in `creation_order_with`; neither was timed.
- **Pinned by** `the_set_holds_every_name_an_exact_scan_finds_in_the_hard_cases` and `..._in_the_sql_of_the_repository` (quoted and folded names, reserved words, literals, dollar quotes, comments, escapes, array spellings, non-ASCII; the SQL of the repository), `a_name_the_text_lacks_is_not_held`, `the_guessed_edges_read_each_text_once_and_ask_the_exact_question_of_the_names_it_holds` (the same edges as a dialect without sets, far fewer exact questions, one read per text; `PAIR_QUESTIONS` still counts the pairs of one build and the tests that use it are unchanged) and `the_merge_puts_the_held_steps_where_one_at_a_time_did` (400 generated plans against the one-at-a-time function kept as the oracle). Each was made to fail by dropping a spelling, asking every pair, or not reversing the gap.
