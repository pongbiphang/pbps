# Modules

Views, routines and triggers: identity, rebuilds, binding and ordering. Part of
the [decision record](../DECISIONS.md), which says how to add an entry here.

<a id="decision-28"></a>

28. **Modules are matched by name and have no uid** (constraint 7). The managed
    set for them is therefore supplied per command: `verify` passes the
    recorded state's modules, the commands that record a state pass the
    declared ones, and `apply` passes the recorded set plus what its own plan
    creates — which is what keeps it applyable with no checkout.

<a id="decision-29"></a>

29. **The emitter adds no terminator to a module.** The engine stores what was
    sent, introspection reads it back, and a semicolon the declaration did not
    have would come back inside the body and read as a change on every plan.

<a id="decision-30"></a>

30. **`introspect::split_module` may refuse.** It reads exactly as far as
    `emit::module_definition` writes; a view with `WITH SCHEMABINDING` has
    nowhere to keep its options, so the module is inventoried as unmanaged
    rather than recreated later without them.

    *Amended by [DEC-2329.1](#dec-2329-1): `WITH SCHEMABINDING` on a view now
    has a place in the model; other view options still make a module
    unmanaged.*

<a id="decision-164"></a>

164. **A module leaves the managed set when its `DROP` runs, not when the plan
    is written — and an empty new parent is an answer.**
    **The scope.** `modules_after` built the set the *finished* plan leaves,
    and a staged run used it at every checkpoint. So a module whose `DROP` had
    not happened yet was already outside the managed set: absent from each
    checkpoint's schema, and invisible to `--resume`, which scopes the live
    side the same way and therefore compared two states that both omitted it.
    A pause, a hand edit to that module, and the remaining `DROP` ran against
    an object nobody had looked at since the plan was approved.
    The function now takes `Settled` — the same one the movement guard uses,
    because it is the same question — and only removes a dropped module under
    `Whole`. Keeping it mid-run needs no knowledge of which statements have
    run: one already dropped is simply absent from the catalog, which the read
    records truthfully; one still standing stays watched.
    One function with a required argument rather than two functions, on the
    reasoning the `Deployment` struct records: five call sites choose between
    these two answers, and a choice you have to write down is one you cannot
    make by not thinking about it.
    **The probe.** `rows_after` returned `None` for a table this plan creates
    that declares no rows, and `AddForeignKey` read that as "no question" and
    emitted no probe at all. But an empty parent is a very definite answer:
    *every* non-NULL reference on the child side is an orphan. Measured, the
    empty typed relation asks it — `SELECT TRY_CONVERT(varchar(10), NULL) AS
    k0 WHERE 1 = 0` counts 2 of 3 rows, the NULL exempt as the rule says. Under
    `apply --staged` this is the difference between a refusal before statement
    one and a table creation plus every row change committing before the
    constraint fails.
    Absent, empty and unreadable are three different things: this is the third
    time in this phase that "no rows to compare" was returned where "no rows"
    was the finding.

<a id="decision-200"></a>

200. **A module is identified by a typed `ModuleId`, and which fields carry
    that identity depends on the kind.** `Schema::modules` was keyed by
    `ObjectName`, which says every module in a schema has a distinct name.
    Measured on PostgreSQL, that is false twice over: functions and procedures
    overload, so `app.f(integer)` and `app.f(text)` are two objects with one
    name; and a trigger's name is unique only within its table, so `audit` on
    `orders` and `audit` on `customers` are two objects with one name in one
    schema. `ModuleId` is therefore an enum — `Named(ObjectName)` for a view,
    `Routine { name, args }`, `Trigger { on, name }` — and the shape of the
    key is the shape of the identity.

    **The signature is a `Vec<ColumnType>`, not a string.** Two semantically
    identical schemas must be `==` (the inviolable constraint), and
    `f(int)`/`f(integer)`/`f( INTEGER )` are one signature spelled three ways.
    A string key would have made three modules of one. The `Display`/`FromStr`
    pair exists for the JSON map key and for messages, and parses back to the
    same value; it is not the identity.

    **The trigger's table lives in the key, not in `Module`.** `Module::on` is
    removed. Containers hold names, elements do not: with the table in both
    places a snapshot could say `app.audit` is on `app.orders` in the key and
    on `app.customers` in the value, and nothing in the type would stop it.
    Removing the field makes that unrepresentable rather than checked. The
    declaration file keeps both lines — `trigger:` and `on:` — because that is
    where a human writes them; the loader folds them into one key and refuses
    an `on:` on a kind that has no table, or a trigger whose schema disagrees
    with its table's.

<a id="decision-202"></a>

202. **Routine identity is normalized by its own hook, and a collision is
    reported rather than merged.** PostgreSQL discards type modifiers when
    identifying a routine — measured, `f(varchar(10))` and `f(varchar(20))`
    are one function — which `normalize_type` must not do, because a column's
    modifier is part of the column. `normalize_routine_arg` is therefore a
    separate hook, applied to the loaded schema in one CLI pass after loading.
    When two declarations normalize to one id, the pass reports both and the
    command bails. Silently keeping the second would have left the first a
    declared module that no plan ever mentions — absent and unreadable are not
    the same, and only one of them is good news.

<a id="decision-204"></a>

204. **A guarantee the map key used to give is now a check, because removing
    the reason for one is not replacing it.** `Schema::modules` keyed by
    `ObjectName` made two modules with one name *unrepresentable*: the map
    held one entry per name and that was the end of it. Keyed by `ModuleId`
    they are representable — a trigger is told apart by its table, a routine
    by its signature — and on an engine that keeps every kind in one namespace
    per schema, `app.orders.audit` beside `app.customers.audit` is two objects
    it cannot both have. Nothing caught that: `check_module_names` compared
    each module against the *tables* and never against the other modules,
    because under the old key there was nothing to compare. `validate` passed,
    and the refusal arrived from the engine partway through a staged apply.

    So the check now groups the kinds the dialect keeps beside tables and
    refuses a repeated `object_name`, naming both identities — "one of these
    is wrong" is not a finding anyone can act on. The kinds with namespaces of
    their own are left alone, because there `ModuleId` *is* the whole identity
    and two keys are two objects. This is the guard-whose-reason-has-gone rule
    turned on the change that removed the reason: the key was the guard, and
    it had to be replaced in the same breath it was taken away.

<a id="decision-205"></a>

205. **A module whose name the id's string form cannot carry is inventoried,
    not recorded.** `ModuleId` crosses a snapshot, a plan and every message as
    a string in which the punctuation is structural: `.` separates the parts
    and `(` opens a signature. A legal quoted identifier may contain either —
    `[audit.v1]`, `[sales(archive)]` — and such an id would be written
    faithfully and read back as a *different* module: a trigger on
    `dbo.audit`, a routine with an argument named `archive`. Under the
    `ObjectName` key the same read failed loudly, because `dbo.audit.v1` was
    no shape a name could take; the typed key gave every such string a
    meaning, and so turned a loud failure into a quiet one. The check sits in
    introspection — the one place engine names enter the model — and asks the
    round trip itself, `id.to_string().parse() == id`, rather than listing
    forbidden characters, so it stays right if the string form changes. The
    module is inventoried with the reason, as every other shape the format
    cannot carry is, because a quiet refusal at the snapshot would leave the
    next plan proposing its destruction. Not in `ObjectName::new`: engine
    names arrive there for tables too, whose string form has the same
    property and is out of this change's scope. The same check guards a
    grant target read back from the catalog: `GrantTarget::Object` on
    `[dbo].[sales(archive)]` would be read back as a grant on a routine, so
    the permission is reported as unexpressible. The structured target is
    kept on the report — only its string form is ambiguous — because the
    target is what scopes an unexpressible permission to the managed set; a
    first version dropped it, and a grant on an *unmanaged* object of such a
    name was then reported, and refused, where an ordinary grant on the same
    object is ignored.

<a id="decision-209"></a>

209. **A binding is the dialect's to record, and SQL Server records none.**
    The candidate set of ADR-0013 §3 is a property of a search path, and SQL
    Server has none: an unqualified name binds to the *caller's* default
    schema when the statement runs, a property of the session and not of the
    object, so there is no set to record at creation that the catalog could
    later be asked about. Recording a guess — the identifier scan's qualified
    references, say — would give the field content that means nothing and
    could not move. The shape is in the format now, with a round-trip test,
    so the PostgreSQL crate adds the recording and the rebuild decision and
    changes no format.

<a id="decision-212"></a>

212. **Among the modules that share a routine's name, only `depends_on:`
    orders.** The identifier scan of ADR-0002 finds a reference by qualified
    name, and where a kind overloads, a name is not an identity (ADR-0009 §1
    says so of the scan itself). So `app.f` in a routine's body matched every
    `app.f(...)`: each overload got an automatic edge to all its siblings, and
    a body that mentions its own name — a recursive overload, or two that call
    each other one way — made a cycle of them. `creation_order` then fell back
    to name order, so `app.f(integer)` came before `app.f(text)` even where
    `depends_on:` said the opposite, and the escape hatch could not repair it:
    it adds an edge and cannot remove one.

    `creation_order` now takes no automatic edge from a routine to a module
    with the same referenced name. Two things follow, and both are chosen:

    - **A reference to an overloaded name from any other module still orders
      that module after every overload.** The scan cannot tell which one is
      meant, and creating a caller before one of them fails; over-ordering
      costs a position in the plan, under-ordering costs a failed apply.
    - **A routine that genuinely references a same-named module of another
      kind needs `depends_on:`.** PostgreSQL lets a view `app.f` and a
      function `app.f(integer)` coexist (ADR-0009 §1: views share `pg_class`
      with tables, routines do not), and the scan cannot tell that reference
      from a sibling's. The rarer case pays, and it pays with the hatch that
      exists for what a scan cannot see.

    No dialect overloads yet — MSSQL answers `overloads → false` — so nothing
    in the plan changes today. The rule is here rather than in the PostgreSQL
    crate because it is about what a *name-based scan* can know, which is the
    model's question and not an engine's.

<a id="decision-301"></a>

301. **A routine argument type is its own text type, not a `ColumnType`.**
    `RoutineId` held `Vec<ColumnType>`, which was right while the only dialect
    was SQL Server, where a parameter's type is a column's type. PostgreSQL
    identifies a routine by the types in `proargtypes`, printed through
    `format_type` — the same text `oid::regprocedure` writes — and that text is
    a wider language than a column type is.

    Measured on 18.6, from the identity of two functions declared with ordinary
    parameters:

    ```text
    id.a  ->  id.a(character varying,"char",integer,numeric,
                   timestamp with time zone,integer[],text[])
    id.d  ->  id.d(id.pos,time without time zone,interval,
                   bit varying,character)
    ```

    Of those twelve, three parse as a `ColumnType`. The rest are arrays, a
    quoted name (`"char"` is a real type and is *not* `character`), a
    schema-qualified domain, and spellings a column type does not model. Making
    them `ColumnType` would mean either widening `ColumnType` with things no
    column declaration may hold, or refusing routines this tool must be able to
    read back.

    **The identity is text, and the text is compared.** `RoutineArg` is a
    validated string: it must be writable into an identity string and readable
    back out of one, so it refuses an empty argument, a top-level comma, and
    unbalanced `()`, `[]` or `"`. It canonicalizes only what every engine
    agrees on — outside double quotes, case folds down and the whitespace
    beside `(`, `)`, `[`, `]` and `,` is dropped; inside them nothing is
    touched, because `"char"` and `"CHAR"` are two types. So `INT` and `int`
    and `decimal(10, 2)` and `decimal(10,2)` are one key, and the canonical
    spelling is the one the identity string carries.

    **`normalize_routine_arg` stays the dialect's.** A dialect that does model
    its parameters as column types parses the text, normalizes it as a column
    type, and prints it back; text that does not parse as one is left alone.
    That keeps SQL Server's `INT` -> `int` folding (72) and lets PostgreSQL
    answer with the catalog's own spelling.

    Not a `ColumnType` extended with a "raw" variant: that variant would be
    reachable from a column declaration, where none of these spellings is
    valid, and the loader would have to refuse it there. A type that cannot
    hold the bad value beats a branch that checks for it.

    Closes the question 59 left open.

    **Amended: the dot is punctuation too.** Measured, the engine accepts a
    space around a qualified type's dot and never writes one back —
    `CREATE FUNCTION md.spaced(a md . my_type)` reads back as
    `md.spaced(md.my_type)`. Left unfolded, the declared key and the catalog
    key are two keys for one routine, and every plan drops it and creates it
    again: the cry-wolf loop ADR-0002 names as the failure to avoid. The fold
    now drops the whitespace beside `.` as well, outside quotes only, so a
    quoted name keeps whatever it holds.

    **Amended: the standard's array spelling is peeled too.** Measured,
    `text ARRAY`, `text ARRAY[4]`, `int ARRAY [2]` and `character varying
    array` are identified as `text[]`, `text[]`, `integer[]` and `character
    varying[]`, while `text ARRAY[]` and `text[] ARRAY` are syntax errors. So
    the word is peeled once, after the brackets and never before them. Left
    in, a declared `text ARRAY` was keyed as a routine the catalog spells
    `text[]`, and the routine the `CREATE` had just made was not found under
    its own key — a valid plan refused.

    **Amended: a Unicode-escaped identifier is the plain quoted name it
    spells.** The engine accepts `U&"…"` wherever an identifier goes, a
    routine's argument type included — measured, `r12.a(v r12.U&"\006doney")`
    has the identity `r12.a(r12.money)`, and with `UESCAPE '!'` the escape is
    the one given. `RoutineArg` decodes the form the way the engine does
    (`\XXXX`, `\+XXXXXX`, a doubled escape, a surrogate pair) and canonicalizes
    it to `"…"`, so one spelling of a name is one key; a form that does not
    decode is refused as text that is not one argument, which is what the
    engine says of it too. The decoder lives in the model, and the emitter's
    trigger scan (302) reads it from there. The escape character may itself
    be the punctuation an identity is split on — measured, `UESCAPE ','` and
    `UESCAPE ')'` are accepted — so the identity's own split steps over the
    clause as the three characters it is. The quoted form is then spelled
    the way the engine spells a quoted name in an identity: bare where its
    `quote_identifier` leaves it bare — `[a-z_][a-z0-9_]*` and not a keyword
    the grammar reserves in some position — and quoted everywhere else.
    Measured, `zq."my_type"` and `zq."zone"` are `zq.my_type` and `zq.zone`,
    while `zq."select"`, `zq."Order"` and `zq."möney"` keep their quotes; the
    keyword table is read from `pg_get_keywords()`, not from memory. The
    same rule runs the other way for an unquoted name: measured, `s.Ätype`
    and `r8.a\u{a0}b` declared bare are identified as `s."Ätype"` and
    `r8."a\u{a0}b"`, and the key kept bare was one `module_oid` compared
    against `format_type` and never matched — so the routine a plan had just
    created was not in the catalog to the next.

    **Amended: the parameter scan steps over the clause too.** A parameter's
    mode may follow its name, and a Unicode-escaped name carries its
    `UESCAPE 'x'` after it: measured, `CREATE FUNCTION dq.f(U&"n!0061me"
    UESCAPE '!' OUT integer)` has the identity `dq.f()`, and with `INOUT` or
    a bare type after the clause, `dq.g(integer)` and `dq.f(integer)`. The
    scan looked for the mode where the clause was, counted the parameter,
    and refused a correctly keyed routine.

<a id="decision-302"></a>

302. **A PostgreSQL trigger's table is in its identity *and* in its
    definition, and a declaration where the two disagree is refused.**
    ADR-0002 fixed where a module's `definition:` begins by what the emitter
    can derive, and for a trigger that was `CREATE OR ALTER TRIGGER <name> ON
    <table>` — T-SQL's grammar. PostgreSQL's is not the same shape:

    ```text
    CREATE TRIGGER audit AFTER INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION …
    ```

    The table comes **after** the event list, which is text only the
    declaration holds. Splitting the prefix there would mean finding the end of
    the event list, and that is parsing SQL (§8.2). So the emitted prefix is
    `CREATE TRIGGER <name>` and the table appears twice.

    Measured, the duplication is not caught by anything else: the engine
    accepts `CREATE TRIGGER audit AFTER INSERT ON app.other` under the key
    `app.t.audit` without a word, and the mismatch surfaces a plan later as
    `DROP TRIGGER audit ON app.t` finding nothing. So `validate_module` refuses
    a trigger whose definition does not name the table its identity does, by
    ADR-0002's own best-effort identifier scan.

    **The scan is used in the direction where a miss is loud.** A declaration
    that does name its table in a spelling the scan cannot see is refused here,
    and the fix is to qualify the name; the alternative — accepting and
    discovering it later — creates the trigger somewhere else and leaves the
    key pointing at nothing.

    Also measured, and the reason the trigger's own name is emitted bare:

    ```text
    CREATE TRIGGER m1.audit AFTER INSERT ON m1.t …   syntax error at or near "."
    ```

    A trigger name is not schema-qualified on this engine, which is the same
    fact ADR-0009 §1 records from the other side — the schema in
    `ModuleId::Trigger` is the table's, and there is nowhere else for it to
    come from.

    **Amended in review: the check reads the `ON` clause, not the whole text.**
    The first version asked ADR-0002's identifier scan whether the definition
    mentioned the table *anywhere*, and that answers yes to

    ```text
    AFTER UPDATE OF t ON app.other ...        under the identity app.t.audit
    ```

    because the column list mentions `t`. Measured, the engine accepts it
    without a word and creates the trigger on `app.other` — the exact silent
    mismatch the check exists to prevent, waved through by the check. What
    decides the outcome is the name after `ON`, so that is what is read: a
    lexical scan that steps over literals and comments with the emitter's own
    `skip_datum`, counts parentheses so an `ON` inside a `WHEN (…)` is not the
    clause, and takes the first bare `on` at depth zero. The grammar puts
    nothing else there, and `INSTEAD OF` is `OF`.

    A definition with no readable `ON` is refused rather than guessed at, which
    is the direction a scan may be wrong in: the remedy is to write the clause
    where the engine expects it.

    **Amended: the dot is a token of its own.** Measured, `ON app . orders`,
    and a comment or a line break on either side of the dot, all create the
    trigger on `app.orders`. The scan wanted the dot glued to the name, read
    `app` as the table, and refused a valid declaration; it now steps through
    the same gap on both sides of every dot — in the scan that finds the name
    and in the comparison that reads it, which are two readers of one slice.
    The gap after `ON` itself is one too: measured, `ON /* c */ app.t` creates
    the trigger on `app.t`, and the scan steps through it as well.

    **Amended: `U&"…"` is one identifier.** Measured, `ON U&"r11".U&"\0074"`,
    `u&"r11"."t"` and `U&"r11".U&"!0074" UESCAPE '!'` all create the trigger
    on `r11.t`, and `U & "r11"` with a space is a syntax error. The scan read
    `U` as the table and refused a valid declaration. A Unicode-escaped part
    is read whole now, with its own `UESCAPE` or the default, and decoded the
    way the engine decodes it — `\XXXX`, `\+XXXXXX`, a doubled escape, a
    surrogate pair. A part that does not decode is one the gate cannot be
    certain about, and it refuses only what it is certain about: the engine
    refuses that spelling by name, and the catalog assertion after the
    `CREATE` covers the rest.

<a id="decision-303"></a>

303. **A routine argument this dialect's catalogue does not know is passed
    through, not refused.** `Postgres::normalize_type` refuses an unknown
    column type, and the obvious move was to answer the same way for a
    routine's arguments. It is wrong here for a reason that does not apply
    there: a column's type has to be one this tool can spell, and a routine's
    argument only has to be the text the engine's identity carries.

    Measured, of one function's twelve parameters the catalogue knows three by
    name, and the rest are a domain, an enum, `"char"`, arrays and spellings a
    column may not hold. Refusing them would refuse ADR-0009 §1's own example
    and make the routines of an ordinary database unreadable.

    The bargain is ADR-0009 §1's, stated there and taken here: *"the declared
    signature is what the emitter writes into `DROP FUNCTION` … and a mismatch
    produces a `CREATE` the engine refuses or an object the next plan reports
    as one to drop and one to add. Both are loud, both are inside the plan's
    transaction, and neither is silent."* The user writes what `pull` showed
    them, which is the engine's own text.

    What the fold does do is what every engine agrees on and ADR-0009 §1
    measured: a modifier is discarded (`varchar(10)` is `character varying`),
    an array collapses to one `[]` (`text[][]` is `text[]`), and everything
    else goes through the column catalogue's alias table so `int4` is
    `integer`. `float(24)` is why the modifier is not thrown away *before* the
    catalogue is asked: it is `real`, and `float` is `double precision`.

    **Amended in review: the modifier goes whether the catalogue knows the type
    or not.** "Returned unchanged" was written as one rule and turned out to be
    two. Discarding a modifier is what the engine does to *every* routine
    argument; consulting a closed catalogue of column types is a different
    question that only some arguments have an answer to. Tying the first to the
    second left a declared `bit varying(4)` — a perfectly ordinary parameter,
    absent from the column catalogue because ADR-0012 §1 has no need of it —
    permanently unequal to the `bit varying` the catalog reads back, so the
    routine was one to create and one to drop on **every** connected plan.

    That is not the bargain this entry struck. DECISIONS 303 accepts one loud
    mismatch that a user fixes by writing what `pull` showed them; it does not
    accept the cry-wolf loop ADR-0002 names as the failure to avoid. So the
    fold is three attempts — with the modifier, without it, and without it and
    unfolded — and only the *fold* is the catalogue's. Measured on 18.6, the
    identity of one function's five parameters:

    ```text
    bit varying(4)  bit(3)  interval hour to minute  interval second(3)  m8."odd(name)"
    bit varying     bit     interval                 interval            m8."odd(name)"
    ```

    Two more rules fell out of that measurement. `interval` is the one type
    this grammar follows with words rather than a parenthesis, and its field
    qualifier goes the way a modifier does. And a quoted name's own parentheses
    are part of the name — `m8."odd(name)"` keeps them — so the modifier is
    found outside quotes or not at all.

    **Amended: an alias the engine identifies as something else is not a
    spelling the catalogue does not know.** Passing `varbit` through as
    written keyed a routine the `CREATE` never made — measured, `varbit(4)`
    is identified as `bit varying` — and `module_oid` resolved nothing. The
    aliases the column catalogue does not carry (`varbit`, `bpchar`, `nchar`,
    the `national …` spellings, `char varying`) are folded to the identity
    `format_type` writes, each measured, in a table a test keeps disjoint
    from the column catalogue so that one rule is not spelled twice. A
    domain, an enum, a composite still pass through: the engine is still the
    normalizer for what this table does not know. And a built-in written with
    its schema is the built-in: measured, `pg_catalog.int4`, `PG_CATALOG.INT4`,
    `"pg_catalog".int4` and `pg_catalog."int4"` are all `integer`, so the
    qualifier is dropped before the name is folded. So is the catalog's own
    name for a built-in's array: measured, `_int4`, `_varbit` and
    `_numeric(10,2)` are `integer[]`, `bit varying[]` and `numeric[]`. Built-ins
    only — `ar._my_type` is `ar.my_type[]` but `ar._solo` is `ar._solo`, and
    which of the two a user's name is cannot be decided offline, so it passes
    through as written and the engine decides.

<a id="decision-304"></a>

304. **A module whose deparsed statement this reader cannot cut is named and
    left out, never recorded with an empty body.** The declaration holds
    everything after the object's name, and PostgreSQL hands back the whole
    statement, so the pull has to cut it. Measured, the three shapes:

    ```text
    CREATE OR REPLACE FUNCTION m4."odd Name"(a integer)⏎ RETURNS integer …
    CREATE OR REPLACE PROCEDURE m4.p(a integer)⏎ LANGUAGE sql …
    CREATE TRIGGER "audit x" AFTER INSERT ON m4.t FOR EACH ROW …
    ```

    The name is **stepped over**, not searched for: looking for the first `(`
    finds the wrong one in `"f(x)"."g"`, and rebuilding the name to compare
    against would mean reproducing the deparser's own quoting rules, which is
    the deparser's job and not this reader's.

    Where the text is not that shape, the module is left out with a warning
    naming it. The alternative — an empty `definition` — is the failure mode
    this project keeps finding: absent, empty and unreadable are three
    different things, and an empty body is one the next plan writes back over a
    working object.

    The same round trip the tables are asked for applies to the identity: a
    view called `f(int)` reads back as a routine with an argument list, so a
    module id that does not survive `ModuleId::from_str(&id.to_string())` takes
    its object out of the pull rather than into a schema that will not load.

    **Amended: a trigger is held only where its relation is.** The trigger
    arm read every user trigger; the table reader does not hold every table.
    Measured, the engine allows a trigger on a partitioned table and on an
    `UNLOGGED` one, and read back without its relation the trigger was a
    module whose `on:` named a table the schema did not have — `check_names`
    refused the pull whole. The arm now selects by the table reader's own
    predicate (or a view the view reader holds — measured, a user's `INSTEAD
    OF` trigger on a view an extension owns is not extension-owned itself),
    the complement is named as a limitation beside the relation's own, and a
    test ties the three to one string.

<a id="decision-306"></a>

306. **On this dialect every carried attribute refuses the rebuild today,
    because there is no declared grant for one to come back from.**
    ADR-0009 §3 decides that a grant to a **declared** role survives a module
    replacement, by the machinery ADR-0005 built — and roles and grants are
    Phase 5 step 6. Until that lands, `pbps-pg` has no `Grant` to emit, so an
    object carrying anything at all is one this dialect cannot rebuild.

    The conservative direction is the only one available, and it is also the
    right one to start from: warning and proceeding would put "the application
    lost access" behind a line of output nobody reads at 3am. The step that
    adds grants narrows this to what the declarations still cannot reproduce;
    it does not remove it, because ADR-0010 §5 records that pbps cannot express
    "revoked from `PUBLIC`" and therefore must not take it away.

    What is enumerated is the catalog and not a list — the ADR's own rule,
    after three review rounds each found the same shape one attribute further
    out. Measured on this branch, and each a refusal: a grant in `relacl` or
    `proacl`; a revocation from `PUBLIC`, which is the *absence* of a row and
    so invisible to a check that compares rows; an owner other than the
    deploying account, which a `DROP` and `CREATE` silently transfers and which
    turns a `SECURITY DEFINER` routine into a privileged one; `reloptions`;
    a view column default in `pg_attrdef`; a trigger's `tgenabled`; and the
    grants a *new* object would arrive with from `pg_default_acl`, which no
    comparison against the old object can see.

    **Amended in review, twice, and both are the same sentence proving itself
    again.** A fifth attribute: a grant on one *column* lives in
    `pg_attribute.attacl`, and measured, `GRANT SELECT (a) ON v TO r` leaves
    `pg_class.relacl` **NULL** — so an object-level ACL check reports nothing
    carried, the rebuild goes ahead, and the column grant is gone. An object
    with an empty ACL is the easiest case to wave through, for the second time
    in this entry.

    And the §4 half had the same shape one catalog over: the dependent
    enumeration had an arm per catalog it had thought of, and measured, a
    function behind a cast has its reverse edge in `pg_cast` and one behind an
    operator in `pg_operator`. Neither had an arm, so the edge was dropped
    entirely, `dependents` reported the rebuild unblocked, and the emitted
    `DROP FUNCTION` failed at apply — the applyable-and-predictably-fails
    outcome SPEC §7.5 exists to prevent. There is now a fallback arm, and the
    class list the arms handle is one constant the fallback excludes, pinned to
    the arms by a test.

    **A list obeys "enumerate from the catalog, not from memory" only when it
    has a fallback.** Three enumerations in this design have now been written
    as the cases somebody thought of, and each was corrected by finding the next
    one. What ends that sequence is not a longer list.

    **Amended: a comment is a carried attribute, and the list is now closed by
    measurement rather than by memory.** `COMMENT ON` puts a row in
    `pg_description`; a `DROP` takes it and a `CREATE` does not bring it back —
    measured on all three kinds and on a view's column. `Module` has a
    `description`, but nothing writes it to the database (the `COMMENT ON`
    round trip is a decision of its own, and `SetColumnDeprecated` says so from
    the other side), so there is nothing to restore it from and it refuses like
    the rest.

    That was the second time this enumeration was short — a column ACL was the
    first — so the other half was measured too: `pg_get_functiondef` writes the
    volatility, `SECURITY DEFINER`, `LEAKPROOF`, `COST` and every `SET` clause,
    so a routine's settings come back with its body; a view's column cannot
    hold `attoptions` at all, since `ALTER VIEW … ALTER COLUMN … SET` is `not
    supported for views`; and a trigger or a rule attached to a view is a
    *dependent*, enumerated and refused on its own terms.

    **And that argument was still wrong.** The round after it found a security
    label, and the round after that would have found something else: a `DROP`
    takes every row the catalog keys by the object's *address*, and there is no
    amount of thinking that turns a remembered list of those into a complete
    one. So the list is now asked of the engine:

    ```sql
    SELECT c.relname FROM pg_class c
     WHERE c.relnamespace = 'pg_catalog'::regnamespace AND c.relkind = 'r'
       AND EXISTS (SELECT 1 FROM pg_attribute a
                    WHERE a.attrelid = c.oid AND a.attname = 'classoid')
       AND EXISTS (SELECT 1 FROM pg_attribute a
                    WHERE a.attrelid = c.oid AND a.attname = 'objoid');
    ```

    Five on 18.6 — `pg_description`, `pg_seclabel`, `pg_init_privs`, and the
    two `pg_sh*` ones — and the reader reads all five, including the two a
    module can never be in, because "a module cannot be there" is the shape of
    claim that has been wrong every time. A live test runs that query and
    compares it with the reader's list, so a sixth catalog in a later release
    fails a test instead of passing unnoticed.

    Beside them, one thing `pg_depend` keys the other way: `ALTER FUNCTION …
    DEPENDS ON EXTENSION` writes a `deptype = 'x'` row *from* the routine, and
    measured, `pg_get_functiondef` does not write the clause — so a rebuild
    creates a routine that outlives the extension it was tied to. Measured too,
    the grammar allows it on a routine and a trigger and not on a view; the
    query runs for all three anyway, for the reason above.

    **A list is closed by a test against the engine, not by an argument about
    what is on it.** Three arguments were made here and three were wrong.

    **Amended: a fallback covers a missing arm, not a leaky one.** The next
    case arrived inside a class the list already knew. A domain's check
    constraint is a `pg_constraint` row with `conrelid = 0` — measured, it
    names its domain through `contypid` — so the arm's own inner join to
    `pg_class` threw it away, and the fallback could not see it because
    `pg_constraint` is on the known list. `NOT tg.tgisinternal` did the same to
    a trigger the engine owns. **Every arm is now total over its class**: a row
    an arm cannot represent comes back with a sentence saying so, never as no
    row at all. A filter inside an arm turns "there is something here this
    project cannot put back" into "there is nothing there", and the second is
    what makes a plan applyable and predictably failing.

    **Amended again: an arm can be total and still name the wrong object.** A
    user rule on a view (`CREATE RULE ins AS ON INSERT TO app.v …`) has its
    `pg_depend` edges in `pg_rewrite`, whose `ev_class` is the view the rule
    is on — the view itself. The arm reported the view as its own dependent,
    and the walk discarded that as the root. Measured, `DROP VIEW` deletes the
    rule and `CREATE VIEW` does not restore it: the rebuild went ahead and the
    rule was silently gone. Only the engine's `_RETURN` rule *is* the view;
    any other now comes back as a dependent this model cannot put back, and
    refuses. The same silence as the filter's, reached another way — a row
    that was there, named as something the reader already held.

    **Amended: a view's row type is a reference to the view.** Measured, a
    routine that takes `v` or `v[]` as an argument, or returns `v`, depends on
    `type v` or `type v[]` with `deptype` `n`, and the type depends on the
    view with `i`; `DROP VIEW v` names all three routines. Filtering the
    internal edge is right — the type is not a dependent anybody drops — but
    never asking about the type as a *reference* left those routines unseen,
    and the walk called the rebuild unblocked. The reverse-edge predicate now
    names the view, its row type and the row type's array type, in one
    spelling shared by the dependents query and the argument query.

<a id="decision-307"></a>

307. **The rebind test is a name and a path, not a position on it.**
    ADR-0013 §3 requires that a same-named object a plan introduces rebuilds
    the modules it could capture, in that same plan. The obvious
    implementation asks which candidate is *earlier* on the write path than the
    current binding, and it cannot be written: an overload in the same schema
    captures a call without anything moving, and what an unchanged declaration
    would bind to today cannot be computed without parsing it (§8.2 forbids) or
    creating it (planning must not).

    So the test is: this plan brings an object into a schema on that module's
    effective write path, and the module's text mentions that object's bare
    name. One rebuild, once. A declaration that qualified the name in full is
    rebuilt too — deliberately conservative, and the ADR says so.

    Measured, all three states, which is what makes "one plan late" a cost and
    not a phrase:

    ```text
    before anything arrives:                    caller() = 'shared'
    after the shadow arrives, with no rebuild:  caller() = 'shared'
    after the rebuild:                          caller() = 'app'
    ```

    The middle line is a whole plan cycle in which the environment means one
    thing and the declarations mean another, with nothing in the plan that
    created the shadow having said so.

    **Amended: a trigger arriving is not a shadow.** Nothing calls a trigger
    by name, so the test asks for the name a body would reference the
    arriving object by (`ModuleId::referenced_name`), which a trigger does not
    have. Asked for the object name instead, a trigger `app.orders.audit`
    rebuilt every caller of `audit()` for a binding that cannot move — and
    where such a caller has dependents, that rebuild is a refusal of a plan
    that was valid.

<a id="decision-308"></a>

308. **A routine's parameter list is checked against its identity, and only
    where the disagreement is certain.** The emitter writes
    `CREATE FUNCTION <name>` and the declaration writes everything after the
    name (301, ADR-0009 §1), so the identity's argument types live in the key
    *and* in the body — the same split the trigger's `ON` clause has, and the
    same silent failure. Measured: `CREATE FUNCTION app.f\n(x text) …` under
    the key `app.f(integer)` is accepted without a word and creates
    `app.f(text)`. The key names an object that does not exist, and every later
    plan creates it again and drops nothing.

    So `validate_module` reads the list. Three facts from the engine make that
    a scan and not a parse:

    ```text
    CREATE FUNCTION me.noparens RETURNS int …   syntax error at or near "RETURNS"
    CREATE FUNCTION me.o(out int) …             identity  me.o()
    CREATE FUNCTION mf.a(a out int) …           identity  mf.a()
    ```

    The list is mandatory, `OUT` is the one mode that keeps a parameter out of
    `proargtypes`, and a mode may be written on either side of the name. With
    the mode off, a parameter is `type` or `name type` and the grammar offers
    nothing else, so exactly two readings are tried.

    **Only a certain disagreement refuses.** A count is always certain. A type
    is not: `format_type` under the empty read path always qualifies a user
    type (ADR-0013 §3), so a key reading `app.f(md.my_type)` over a body
    reading `(a my_type)` is one object whenever the write path reaches `md` —
    and this dialect cannot know whether it does. Refusing that would refuse a
    valid plan, which is the one direction this gate may not be wrong in. A
    spelling the dialect cannot parse counts as agreement for the same reason:
    a scan that cannot read a spelling has not learned that it is wrong.

    What stands behind the cases it cannot decide is the catalog assertion
    after the `CREATE` (ADR-0009 §3), which is keyed by the identity and fails
    inside the transaction. An offline gate that decides what it can and a
    connected assertion that decides the rest is the split; a gate that guessed
    would be neither.

    **Amended: the second reading is not offered for a spelling the catalogue
    knows.** Trying both readings unconditionally introduced an ambiguity of
    its own. `(double precision)` splits into a parameter named `double` of
    type `precision`, and with a user type of that name the qualification rule
    above then accepts the body under the key `f(app.precision)` — while the
    engine creates `f(double precision)`. Measured, with `mq.precision` in the
    database:

    ```text
    CREATE FUNCTION mq.b(double precision) …   ->  mq.b(double precision)
    ```

    The engine does not offer that reading, so neither may the gate: where the
    whole remainder is a spelling this catalogue knows, that is the type and
    there is no second reading. A gate is allowed to be undecided; it is not
    allowed to invent a reading the grammar does not have.

    **Amended: every gap in the parameter is a gap.** The first comment case
    was fixed at the front of the parameter and nowhere else. Measured,
    `(value /* note */ OUT integer)`, `(OUT /* note */ value integer)`,
    `(value OUT /* note */ integer)` and a line comment between the name and
    the mode all have the identity `()`, and `(IN /* note */ x /* note */
    int)` has `(integer)`. The scan now steps through the gap on every side of
    the mode, not only the first; a scan that knew comments were whitespace
    in one position and not the next was refusing a valid declaration for a
    count only it got wrong.

    **Amended: the scans' whitespace is ASCII.** The rule of 313, applied to
    the emitter's own scans: measured, `CREATE FUNCTION r10.f(a r10.x\u{a0}, b
    int)` has the identity `r10.f(r10."x\u{a0}",integer)`, the non-breaking
    space being the last byte of the type's name. `str::trim` at a parameter's
    boundary, before a default and after a gap cut that byte off and compared
    `r10.x` with a catalog that says `r10."x\u{a0}"`. Every trim in these
    scans is an ASCII one now.

    **Amended: a `$` after an identifier byte is part of the name.** `$`
    continues an identifier on this engine, and measured, `CREATE FUNCTION
    dq.f(foo$tag$ integer)` is accepted with the identity `dq.f(integer)`.
    The per-character scans asked the literal test from the `$` alone, read
    `$tag$` as the opener of a dollar-quoted literal nothing closed, and
    refused the routine. The literal test now knows the byte before it — the
    rule the dialect's normalizer already applied — in one helper every such
    scan goes through.

<a id="decision-309"></a>

309. **A module the deparse could not find is the catalog moving, not a reader
    out of step with its query.** The pull reads the catalog in one
    `REPEATABLE READ READ ONLY` transaction so that it cannot report half of a
    change as a whole schema, and 267's guard turns the `XX000` a moved catalog
    raises into a retryable message. The module queries opened a second way for
    the catalog to move, and it does not raise. Measured:

    ```text
    pg_get_viewdef(999999, true)  ->  NULL
    pg_get_functiondef(999999)    ->  NULL
    ```

    A deparser resolves its oid through the syscache against a *fresh*
    snapshot, so an object dropped between the scan and the deparse comes back
    as a row with a name and no definition. Read through the ordinary
    `missing` helper that said "the query and this code have gone out of step",
    which is the one diagnosis that is certainly wrong — nothing is out of
    step, and a reader sent to look for a renamed column will not find one.
    **Absent, empty and unreadable are three different things**, and a vanished
    object is the third.

    So the modules read takes the definition as optional and turns `NULL` into
    the same "the catalog changed while it was being read" the `XX000` path
    gives. Not into a limitation and not into a skipped module (304): 304 is
    for a statement this reader cannot *cut*, which is a fact about the object
    and stays true on the next pull. This is a fact about the moment, and the
    answer to it is to read again.

    It was found by the live suite going red under its own parallelism, which
    is what that suite is for: every test builds a schema and drops it, so a
    pull is nearly always running across somebody's `DROP`. A defect that only
    appears when two things happen at once has no other way to be found.

<a id="decision-310"></a>

310. **A pull and a rebuild can deadlock, and the answer is a sentence rather
    than a lock order.** Reading a module's definition means deparsing it, and
    `pg_get_viewdef` opens the view — so a pull holds `ACCESS SHARE` on every
    view in the database for as long as that query runs. A rebuild takes
    `ACCESS EXCLUSIVE` on the object it is about to replace (ADR-0009 §3).
    Neither can be reordered: the pull's order is the catalog's, and the
    rebuild's is one object. Measured, from the server log:

    ```text
    deadlock detected
    Process A: LOCK TABLE "app"."granted" IN ACCESS EXCLUSIVE MODE
    Process B: SELECT … pg_get_viewdef(c.oid, true) …
    ```

    The engine detects the cycle, picks a victim and rolls it back **whole** —
    there is no half-read schema and no half-applied plan, which is the only
    property that matters here. What was missing was the words: `40P01` reached
    an operator as `db error` and nothing else, on both paths.

    So both say it: the pull's guard (267) gains a `40P01` arm beside its
    `XX000` one, and `before_a_rebuild` wraps the lock it takes. Each says the
    same three things — it was a tie, nothing changed, run it again — and the
    rebuild's names the likely other side, because "a `pull` or a `status`
    opens every view in the database" is not something an operator can be
    expected to know.

    Not solved by taking a weaker lock: the lock is what makes the catalog
    enumeration before the `DROP` mean anything. Not solved by holding the
    deployment lock either — that serializes deployers, and a `pull` is not
    one.

    Found by the live suite, where fifty tests read the catalog while a handful
    lock objects. The suite retries, and says in the helper that the retry is
    its own concurrency rather than the product's.

<a id="decision-311"></a>

311. **The drop order for dependents is a topological order, not a depth.**
    A breadth-first walk gives each dependent the depth of the *shortest* path
    to it, and two dependents at one depth come out in whatever order the
    catalog gave. Measured, that is wrong the moment a diamond appears:

    ```text
    a and b are both views over v, and b is also over a
        DROP VIEW mj.a  ->  cannot drop view mj.a because other objects
                            depend on it
                            DETAIL:  view mj.b depends on view mj.a
    ```

    which is the applyable-and-predictably-fails outcome SPEC §7.5 exists to
    prevent — the same one the depth walk was added to fix, one shape further
    out. So the walk records the *edges* and the order comes from them: a node
    is ready when everything that depends on it has already gone, ties broken
    by name so that a plan is the same plan twice.

    **A cycle is a case, not an impossibility.** `CREATE OR REPLACE` closes one
    between two `BEGIN ATOMIC` routines — measured, `pg_depend` then holds both
    directions and neither routine can be dropped first. There is no order, so
    each member is named as something the plan cannot put back rather than
    emitted in an order that fails. The same for a cycle that runs through the
    module being rebuilt: it is not one of its own dependents, and what the
    walk coming back to it really says is that no rebuild of it is possible
    without `CASCADE`, which SPEC 14.3 does not offer.

    A depth is the answer to "how far", and the question was "in what order".

<a id="decision-313"></a>

313. **A routine argument folds ASCII case only.** `RoutineArg` lower-cased
    with `char::to_lowercase`, which is Unicode's fold and not this engine's.
    Measured:

    ```text
    CREATE FUNCTION mn.f(a mn.Ätype) …   ->  mn.f(mn."Ätype")
    ```

    The engine left the byte alone and *quoted* the name rather than folding
    it. A Unicode fold turns the declared spelling into `ätype`, which names a
    type that does not exist — so the key points at nothing, `module_oid`
    resolves nothing, and the object is planned as absent. The emitters' own
    `unquoted` has always been `to_ascii_lowercase`; this is the same rule in
    the model, where the two were quietly disagreeing.

    **Amended: whitespace is ASCII too.** The same rule, one character class
    over. `char::is_whitespace` is Unicode's answer, and a non-breaking space
    is whitespace to it; to this engine every non-ASCII byte is an identifier
    character. Measured, `CREATE FUNCTION r8.f(v r8.a\u{a0}b)` is accepted with
    the identity `r8.f(r8."a\u{a0}b")`, and `r8.a b` with a plain space names
    no type at all — so the fold turned a valid key into one that resolved
    nothing. The fold trims and collapses ASCII whitespace only, and the
    whitelist admits any non-ASCII byte, which is `continues_ident`'s rule.
    The dialect's normalizer follows the same rule wherever it looks for a
    gap — before the array keyword, after `interval`, around a modifier — so
    `a\u{a0}array` is a type name and not `a[]`. And so does the emitter's
    trim of a module body: measured, `CREATE VIEW v AS SELECT 1 AS x\u{a0}`
    names the column `x\u{a0}`, and `str::trim` had taken the byte off the
    end of the body before the `CREATE`, so the view the plan made had a
    column the declaration does not name. And the identity's own test for an
    empty argument list: measured, a type may be named by one non-breaking
    space and `g(\u{a0})` is a routine of one argument, which a Unicode trim
    read as `g()`. And `$`, which `continues_ident` names and the whitelist
    did not: measured, `CREATE FUNCTION dl.h(a dl.money$type)` is accepted
    with the identity `dl.h(dl."money$type")`, and the argument was refused
    before it reached the engine.

    **Amended again: `$` is admitted only where an unquoted identifier is
    already open** (issue #204). The character was admitted at any position,
    which gave back the property the whitelist exists for. The whitelist is not
    about which types exist — it is what makes the identity safe to interpolate
    verbatim into `DROP FUNCTION` and `GRANT` by construction rather than by
    review, and a `$` that opens a token is where the interpolated text stops
    being a name. Measured on 18.6:

    ```text
    CREATE DOMAIN dq.a$$b AS numeric …   ->  dq.f(dq."a$$b")
    CREATE DOMAIN dq.$x   AS numeric     ->  syntax error at or near "$"
    DROP FUNCTION dq.f($$)               ->  unterminated dollar-quoted string
                                             at or near "$$); SELECT 1;"
    ```

    Inside a word the `$` is a byte of the name — the identifier is the longer
    match, so `a$$b` is one name and not a quote opening — and that spelling
    stays accepted. A token that *opens* with one names no type in any case, so
    refusing it costs nothing and takes the swallowed statement with it.

    **And "an identifier is open" is state, not the last character emitted.**
    The first rule read back one character and asked whether a name may contain
    it, which a digit may — so `1$$` passed, and review round 1 on #520 was
    right that it should not. An ASCII digit continues an identifier and cannot
    begin one, so a token that starts with one is a numeric constant and the
    `$$` after it opens a quote like any other. Measured:

    ```text
    SELECT 1$$;                              ->  unterminated dollar-quoted
                                                 string at or near "$$;"
    DROP FUNCTION app.f(numeric(10$$)); …    ->  unterminated dollar-quoted
                                                 string at or near
                                                 "$$)); SELECT 1;"
    ```

    The second is the one that matters: the parse is still live inside the
    modifier, so nothing refuses the statement before the quote swallows its
    suffix. The parser now carries which token is open — closed, an identifier,
    or a numeric constant — updated in one place so no arm of the whitelist can
    forget it.

    **Three states and not two**, which review round 2 was right to ask for
    even though its reasoning does not hold on any server this suite runs.
    `1e2$$` passed a two-state parser, because the `e` made a token that had
    begun with a digit look like an identifier. Measured on 18.6 and 16.15,
    that spelling does *not* open a quote — `SELECT 1e2$$;` and `SELECT 0x1$$;`
    are `trailing junk after numeric literal`, and so is `1e2$q$a$q$` — so
    there the engine refuses it and nothing is swallowed. The junk check
    arrived in PostgreSQL 15 and this tool sets no lower bound on the server it
    will talk to, so the whitelist models the lexer rather than that check: a
    token that opened with a digit stays numeric however many letters follow,
    because an exponent and a base prefix are part of the number. A letter
    inside a name is still a name (`a1$b`), which is the case the two-state
    parser got right and this one keeps.

    **And the decimal point does not end the number, though it does end a
    name.** Round 3 found `1.e2$$`, where the dot closed the token and the
    exponent's `e` opened an identifier. Measured on 18.6 and 16.15, that
    spelling is junk like the others — but `SELECT 1.5$$;` is `unterminated
    dollar-quoted string` on both, with no junk check to catch it, because a
    number followed by a quote is exactly what it is. So the dot is carried
    through a numeric token and closes an identifier one, which is the lexer's
    own asymmetry: `1.e2` is one constant and `a.b` is two names. With that,
    every character the engine counts as part of a number — digits, the point,
    an exponent's letter, the `0x`/`0o`/`0b` prefixes and the `_` separator —
    is inside the numeric state, and the family is closed rather than patched
    one round at a time.

<a id="decision-420"></a>

420. **PostgreSQL module rebuilds reach the carried-state check, on both sides
    of the DDL.** The connected planner checks explicit alterations and
    synthesized drop/create replacements in a transaction it rolls back. Apply
    checks before dropping and after creating, inside the transaction that
    also records the result. The second check catches an event trigger or new
    default privilege that changes what the new object carries. Every carried
    item still refuses under ADR-0009 §3; grant restoration remains #248.
    A staged rebuild refuses because its checkpoints cannot preserve the
    check/lock/DDL transaction. Ordinary module drops are not rebuilds.

    The successful live rebuild also exposed a false refusal: its PostgreSQL
    deparsed definition differed from the declaration, and 160's comparison
    assumed SQL Server's preserved text. The pure dialect now answers whether
    a read-back matches a written module. PostgreSQL checks kind and existence,
    not deparsed text or repository descriptions (SPEC §7.6's explicit limit);
    SQL Server keeps its exact comparison. Untouched modules still compare two
    catalog reads exactly. This does not claim to detect another writer's
    change to the text of a module this plan itself writes.

<a id="decision-422"></a>

422. **Rebinding is part of the typed diff, before ordering and approval.**
    The connected seam reached the carried-state guard but not the pure
    `modules::rebound_by_this_plan` rule (307). Measured through the CLI:
    a parsed caller of `f(1)` stayed bound to `f(bigint)` after a plan added
    `f(integer)`; apply recorded success and verify was clean.

    The pure dialect trait now supplies the unchanged modules to rebuild for
    arriving module names, new table names, and table-rename destinations.
    PostgreSQL uses the existing write-path/name scan; the default adds none.
    The differ deduplicates those modules and adds ordinary `AlterModule`
    changes before risk classification and dependency ordering. Offline and
    connected plans therefore agree on the rebuild, and the approved plan
    carries it through the existing transactional carried-state checks. No
    SQL or new state field is added outside the dialect's existing emitter.

    A live CLI regression observes the new overload's result in the same
    apply, no repeated rebuild on the next plan, and refusal for carried
    comments or staged execution. Removing the diff integration restores the
    old runtime binding despite a successful apply. The prior engine test
    retains that bad middle state by deliberately omitting the synthesized
    alteration, then executes the alteration from the actual typed plan.

<a id="decision-447"></a>

447. **A module rebuild restates a declared role's grant because the plan says
     so, not because the declarations do.** ADR-0009 §3 refused any module
     carrying an ACL at all, with the reason DECISIONS 306 gave: step 6 (#81)
     had made a grant expressible but nothing yet re-emitted it after the
     `CREATE`. That reason held only while true, and it stopped being true when
     `pbps_diff::diff_roles` learned to treat an `AlterModule` as a drop for
     grant-comparison purposes — a new `Dialect::rebuilds_modules` capability,
     `false` by default (SQL Server's `CREATE OR ALTER` needs no such thing)
     and `true` on PostgreSQL, folds the rebuilt identity into the same
     `dropped` set a `DropModule` already populates, so every declared
     permission on the target is granted again after the rebuild by the
     mechanism ADR-0005 built for exactly this shape (table replacement).

     The connected check in `pbps_pg::modules::before_a_rebuild` therefore asks
     the plan's own `ChangeSet` what will be restored — the `Grant` entries the
     differ already built for this `GrantTarget` — rather than re-deriving the
     answer from `Schema.roles`. Asking the plan is what the postcondition
     after the `CREATE` re-checks against, and a check that consulted the
     declarations directly could pass while restating something the plan in
     hand does not actually carry.

     The ACL comparison itself moved from "any non-empty ACL refuses" to a
     structural read: the live ACL and the engine's own `acldefault` for the
     object are each exploded by `aclexplode` (never parsed as text, the same
     instrument `pull`'s `RawGrant` reader already uses) and compared row by
     row, in both directions, on **every** rebuild carrying any ACL at all —
     not only when every remaining row can be explained away. That symmetry is
     what still catches `REVOKE EXECUTE … FROM PUBLIC`: after the revoke the
     only row left is the owner's own, which would read as nothing left to
     explain if the check stopped there, and only the comparison against
     `acldefault` surfaces the row that is *missing* rather than one that is
     present. `PUBLIC` stays off the restorable path *for good*: there is no
     grantee named `PUBLIC` for a declaration to hold, so no `Grant` can ever
     restate on its behalf, whatever else the plan restates on the same object.

     What still refuses: a grant to a role the plan's `ChangeSet` does not
     carry on this exact target, and the same role holding more than that
     `Grant` promises — an out-of-band permission would not come back, so
     losing it is exactly the state this guard exists to name. And, unchanged
     from before #248 because none of them is expressible at all, six other
     shapes: `WITH GRANT OPTION` (held even by a role the plan does grant
     plainly — the model has no flag for it), a column-level grant, an owner a
     rebuild would transfer, `reloptions`, a view column default and a
     trigger's `tgenabled`.

<a id="decision-450"></a>

450. **Trigger-function trust includes inherited ownership rights.** The direct
     owner check in 445 misses PostgreSQL memberships with INHERIT TRUE and
     SET FALSE: a member can replace the function without being able to act as
     the deployer. Function replacement preserves its OID and does not conflict
     with the guarded table's ROW EXCLUSIVE lock. Authenticate every role for
     which `pg_has_role(role, function_owner, 'USAGE')` is true, including the
     direct owner and transitive inheritors; each must have a SET path to the
     deploying role. Both planning and the immediate pre-write check use this
     predicate. Disabled inheritance confers no effective ownership rights;
     inheritors that can already act as the deployer remain trusted. This
     narrows the execution policy without granting any additional privileges
     or extending the guard to transitive routine calls and indirect writes.

<a id="decision-473"></a>

473. **A user constraint trigger is one trigger module, including its
     `CONSTRAINT` marker, rather than a second table constraint.** Measured on
     PostgreSQL 18.6, `CREATE CONSTRAINT TRIGGER` creates a non-internal
     `pg_trigger` row and a `pg_constraint` row with `contype = 't'`. The latter
     has an internal `pg_depend` edge (`deptype = 'i'`) to the trigger:
     `DROP TRIGGER` removes both, while `ALTER TABLE ... DROP CONSTRAINT`
     refuses and tells the operator to drop the trigger instead. Reading the
     companion as a separate unsupported constraint both duplicated the object
     and prevented its table from being managed (issue #229).

     The trigger keeps the identity and drop/create path of ADR-0009. Its
     opaque `definition` begins `CONSTRAINT AFTER ...`; the emitter moves that
     leading marker into `CREATE CONSTRAINT TRIGGER <name>` and keeps the
     remaining text, including `DEFERRABLE INITIALLY DEFERRED`, intact. A new
     model kind or PostgreSQL-specific flag would duplicate a distinction the
     opaque definition already holds. Ordinary trigger declarations retain
     their existing spelling. DECISIONS 302's `ON` scan still validates the
     same identity against the same clause.

     `constraints_query` excludes only `contype = 't'` for this reason. The
     module query still excludes `tgisinternal`, so an FK's internal
     `RI_ConstraintTrigger` objects remain represented by their FK, not by
     modules. The reference-data guard uses the same conversion as the pull:
     stripping only `CREATE TRIGGER` would refuse a recorded managed constraint
     trigger, while stripping the constraint marker would equate different
     definitions. The live CLI fixtures cover serialized pull, adoption with
     an empty connected plan, bootstrap, module alteration, deferred execution,
     internal FK exclusion and enforcement, and the guard's acceptance of the
     exact record and refusal of an ordinary or absent one.

     **All deferred trigger work must finish before the success record.** The
     first implementation passed the inventory round trip but, measured on
     18.6, a managed `INITIALLY DEFERRED` trigger could rewrite an inserted
     label at `COMMIT`: `apply` reported success and `verify` immediately
     reported drift. That is a wrong recording with a single deployer, so it
     is part of this fix under the review rule. Every PostgreSQL transactional
     apply now flushes `SET CONSTRAINTS ALL IMMEDIATE`
     after all plan statements, while its locks and transaction still hold,
     then rereads the managed state. A change from the state that passed the
     row statements' checks rolls back the entire apply. Only the settled
     inventory may feed the remaining absence checks and success record.
     Flushing after each row would refuse a valid constraint requiring two
     rows the same plan inserts; the positive fixture requires both, and the
     negative fixture rewrites a label after the ordinary statement check.
     Staged row writes already commit before their checkpoint read, so they
     have no pre-commit success snapshot to settle by this rule.

     **The authentication closure is not a pending-work inventory.** Draft
     review measured an approved ordinary trigger inserting into another
     managed table, whose deferred constraint trigger then rewrote the first
     table's declared row. The direct-DML and FK-action closure authenticated
     the ordinary trigger but never reached the second table through its
     routine; conditioning the flush on a constraint trigger in that closure
     therefore committed a stale record. Flush on every PostgreSQL
     transactional apply, including an apply without a directly reachable
     constraint trigger. Remove the obsolete guard flag instead of extending
     a lexical scan into a promise about routine effects.

     **A deparsed trigger body does not carry its enable mode.** Second draft
     review found that omitting the companion also removed its warning about
     a disabled, replica-only or always-enabled constraint trigger. Measured,
     `pg_get_triggerdef` has the same CREATE text in all four modes; pulling a
     non-ordinary mode as a module would recreate an ordinary enabled trigger.
     The same shape applies to ordinary user triggers, so the module reader
     now holds only `tgenabled = 'O'` and the omission inventory names every
     other mode on a held parent. This is a module limitation, not a duplicate
     table constraint. Internal FK triggers remain excluded and extension-owned
     triggers retain their existing exclusion. A managed non-ordinary trigger
     makes verify report drift and baseline refuse to erase the distinction;
     restoring ordinary mode makes the original record verify clean again.
     ADR-0009's rebuild guard still checks carried enable state under its lock.

<a id="decision-499"></a>

499. **A module rebuild re-resolves its name once the lock is held (issue
     #232).** `before_a_rebuild` resolves the module's oid **once** and keys
     every carried-state read by it — deliberately, because two independent
     name matches are two chances to disagree and the direction they fail in is
     the one that waves a rebuild through. But the lock that serializes those
     reads is taken by **name**: `LOCK TABLE <schema>.<view> IN ACCESS
     EXCLUSIVE MODE` for a view, and its parent table's for a trigger. A name
     is not an object, and PostgreSQL resolves a `LOCK TABLE`'s name when it
     runs the statement. **Measured** on 18.6, A being the rebuild and B
     another session:

     ```text
     A: BEGIN;  -- module_oid resolves m.v to 16389
     B: ALTER VIEW m.v RENAME TO v_old;  CREATE VIEW m.v AS …   -- 16393
     A: LOCK TABLE m.v IN ACCESS EXCLUSIVE MODE;   -- LOCK TABLE
        pg_locks: A holds ACCESS EXCLUSIVE on 16393
     ```

     So the answer said `Serialized::By("the view's own ACCESS EXCLUSIVE
     lock")` while the lock was on the replacement and every read described the
     original — and the `DROP VIEW` that follows goes by name, so it would have
     destroyed the replacement. The same window is one relation over for a
     trigger, measured the same way: rename the parent table away, create a
     replacement, and the lock lands on a table whose trigger is not the one
     the reads are keyed to.

     **The fix is the second resolve, not a second lock.** With the lock held,
     the name is asked once more and has to still mean the same object;
     nothing can move it in between, because a rename needs the lock this
     transaction now has. This is the device `data_triggers::lock_by_oid`
     already uses for the mirror-image problem — there the *oid* is known and
     the name read for the lock, here the name is known and the oid read for
     the reads — and 445 records why it is enough: once the lock is on the
     intended relation, it keeps it that way.

     **Refused, not retried.** The caller is inside the apply's transaction
     (ADR-0009 §3), and what the refusal buys over SPEC §7.6's read-back is not
     safety but a message: §7.6 catches this at the end of the apply, as two
     unrelated-looking surprises — an object appearing that the plan does not
     touch, and a change to one it never approved over — where this says which
     two objects, one statement after the cause. The message names both by oid
     beside `pg_describe_object`'s words for them, because by then they share a
     name and "view m.v" twice would say nothing; an oid that is no longer in
     the catalog is said as that, since an object dropped rather than renamed
     aside is exactly as much of a mismatch.

     The routine arm needs none of this *for the question this entry asks*: its
     lock is `SELECT … FROM pg_proc WHERE p.oid = $1 FOR UPDATE`, taken by oid,
     so there is no name between the resolve and the lock to move, and the lock
     cannot land on the wrong row. That is where this entry stopped, and it is
     only half the question — the `DROP FUNCTION` one statement later still
     goes by name. 503 asks the other half, for every arm, and the routine arm
     does the second resolve too.

<a id="decision-503"></a>

503. **A rebuild's lock pins an object; the `DROP` that follows names a
     qualified name, and the two halves of that name are held by different
     things (issues #547, #548).** 499 closed the window between the module's
     oid resolve and its lock by asking the name again with the lock held. It
     answered the question for the relation arms and stopped one statement
     short of the rest of it: what the plan actually runs next is
     `DROP VIEW <schema>.<view>`, `DROP FUNCTION <schema>.<name>(<args>)` or
     `DROP TRIGGER <name> ON <schema>.<table>` — emitted at plan time and
     pinned by the plan's checksum, so the apply cannot substitute an
     oid-derived identity for it without running a statement the plan does not
     contain (SPEC 14.3). The name is what runs, so the name is what has to
     hold still.

     **The local half holds itself.** Measured on PostgreSQL 18.6: with the
     routine arm's `SELECT … FROM pg_catalog.pg_proc WHERE oid = $1 FOR UPDATE`
     held, another session's `ALTER FUNCTION r.f(int) RENAME TO f_old` is
     `canceling statement due to lock timeout … while updating tuple … in
     relation "pg_proc"`. A rename rewrites the very row the lock holds, so it
     queues behind it exactly as a relation rename queues behind `ACCESS
     EXCLUSIVE`.

     That measurement is why the routine arm now asks 499's question too, and
     why the answer stays `By`. #547 proposed the second resolve but expected
     it to buy only a narrowed window — "no lock the routine arm can take stops
     a rename after the check" — and offered `Serialized::Not` as the honest
     alternative. The engine says otherwise: the row lock does stop it, so the
     second resolve here pins rather than merely checks. What the lock by oid
     already guaranteed was that the lock lands on the right *row*; what it
     never guaranteed was that the *name* still reaches it, and those are two
     different facts about the same statement.

     **The schema half holds nothing.** `ALTER SCHEMA … RENAME` updates a
     `pg_namespace` row and takes nothing at all on the relations or routines
     inside the schema. Measured, with A the rebuild and B another session:

     ```text
     A: BEGIN; LOCK TABLE q.v IN ACCESS EXCLUSIVE MODE;   -- q.v is 152249
     B: ALTER SCHEMA q RENAME TO q_old;                   -- accepted
        CREATE SCHEMA q; CREATE TABLE q.t(i int);
        CREATE VIEW q.v AS SELECT i * 3 AS i FROM q.t;    -- 152257
     A: DROP VIEW q.v;  COMMIT;
        -- 152257 destroyed; 152249, the object A locked and read, survives
     ```

     The routine arm loses the same way one statement later, measured the same
     way: with the `pg_proc` row lock held on 152289, B renames the schema and
     creates a replacement, and A's `DROP FUNCTION m7.f(int)` destroys the
     replacement while 152289 survives under the old schema's new name. Every
     arm has this hole, and it is the same hole.

     **So the schema's own row is locked, first.** `SELECT … FROM
     pg_catalog.pg_namespace WHERE nspname = $1 FOR UPDATE`, before the
     object's lock and before the second resolve — a pin taken afterwards would
     leave open exactly the window the second resolve exists to close. Measured
     on the same server, it costs only what it must: the rename waits, while
     another session's `CREATE TABLE q.other(i int)` is accepted and the
     rebuild's own `DROP`/`CREATE` of both a view and a routine in that schema
     run unaffected. Only a statement that rewrites the schema's own row waits.

     **And it is out of reach for the accounts this tool is built for**, which
     is the routine lock's problem in a second place. Measured as the
     non-superuser owner of the schema, every row-lock strength is `permission
     denied for table pg_namespace` — `FOR UPDATE`, `FOR NO KEY UPDATE`, `FOR
     SHARE` and `FOR KEY SHARE` alike, because a row lock of any strength needs
     `UPDATE` on the table. There is no weaker request to fall back to, so the
     fallback is a sentence, not another lock, and the attempt goes inside a
     savepoint for the reason the routine arm's does: a failed statement dooms
     a PostgreSQL transaction, and this one is *expected* to fail.

     **The fallback says `Not`, and says which half is held.** A rebuild whose
     schema can still move is not serialized in the only sense the answer is
     read for — whether what the `DROP` destroys is what the plan approved —
     even though its reads are perfectly well held. `By` there would answer a
     question nobody asked in the words of the one they did. The message names
     the lock that *is* held beside the one that is not, because either fact
     alone misleads: "not serialized" would deny a lock this transaction holds,
     and naming only the missing one would not say what an operator still has.
     The routine arm says both for the same reason in the other direction: the
     two locks are refused by the same privilege, so that account is usually
     missing both, and the sentence that called the `pg_proc` row lock "the
     only lock that would serialize it" — true until this entry — would now
     read as a claim that the schema half is held.
     SPEC §7.6's read-back remains the backstop it always was — this prevents
     for the accounts that can and reports for the accounts that cannot.

     **Not fixed here: the savepoint the routine arm leaves standing.** The new
     pin releases its marker on both paths; the routine lock beside it rolls
     back to its own and does not, which is issue #534 and stays there. Two
     savepoint names, two owners.

<a id="dec-314-1"></a>

**DEC-314.1. A PostgreSQL plan puts every dependent of a module it drops on
the right side of that drop, and the apply refuses a plan that no longer does
(#314).** Every module change on this engine is a drop and a create (ADR-0009
§3), and the engine refuses the `DROP` while anything depends on the module.
ADR-0009 §4 said so, and `modules::dependents`, `unmanaged_refusal` and
`to_rebuild` were written for it, but nothing called them. So a function edit
with a check constraint on it was an applyable plan that predictably failed
(SPEC §7.5).

`plan --db` now reads the dependents of every module the plan drops, whether
it is rebuilt or dropped for good, inside its planning transaction and before
`before_a_rebuild`. Each dependent is removed before the drop, and one the
declarations keep is restored after the create.

- **Moved, not duplicated.** A change the plan already has is moved rather than
  added again: a view the declarations drop goes before the function under it,
  and a view they edit is split into its drop and its create, one on each side.
- **Synthesized from the declarations.** What the plan lacks is built from the
  declarations, the only place pbps can put an object back from. A declared
  module the plan does not touch is handed back to the differ to rebuild
  (`pbps_diff::diff_rebuilding`), as `rebound_modules` does (DECISIONS 422).
  A rebuild is more than its two statements: the grants it takes with it and
  the `PUBLIC` execute it gets back come from the differ's permission passes,
  and a drop-and-create pair added after those passes ran would restore
  neither. `before_a_rebuild` would then refuse the rebuild.
- **Taken away with its owner.** A dependent whose table or column the plan
  drops before the module's drop is already removed. The differ sorts
  `DropColumn` and `DropTable` ahead of `AlterModule`. Nothing is synthesized
  for it, because a `DropCheck` written after its table is gone would fail.
- **Placed next to the module.** The changes are inserted beside the module
  rather than left to the differ's order. A `DropCheck` sorts after a
  `DropModule`, and an `AddCheck` sorts before a `CreateModule`, so the order
  that works everywhere else is exactly wrong here.
- **Reversed for the creates.** Removals go in `dependents`' order, deepest
  first, and restorations in its reverse (DECISIONS 311).
- **Refused by name.** A dependent the model cannot represent, one the project
  does not declare and the plan does not remove, and a declared dependent of a
  module dropped for good all refuse the plan. `CASCADE` is not offered (SPEC
  14.3).

A synthesized change carries the dialect's own risks for its kind, so a view
dropped to be rebuilt asks for `--allow destructive`. Saved-plan verification
recomputes each change's risks from the change and would refuse any other
answer, and the approver is in fact approving a `DROP VIEW`. Restoring a check
asks for `constraint` for the same reason: it revalidates the table.

The apply asks only whether the saved plan still removes, before each module's
drop, everything that depends on it now. A dependent created after planning is
one the approver never saw, so the plan is refused rather than extended. A
staged apply runs outside a transaction and cannot ask this. It is covered at
planning: staged plans already refuse rebuilds, and a plain drop's dependents
are put in order before the plan is saved.

<a id="dec-322-1"></a>

**DEC-322.1. A `SECURITY DEFINER` routine a plan writes must set
`search_path` with `pg_temp` last, checked from the stored `proconfig` inside
the transaction that wrote it (#322).** A definer routine runs with its
owner's privileges. An unqualified name in its body binds when a caller
invokes it, through the `search_path` in force then, which is the caller's
unless the routine pins its own. `pg_temp` is searched first unless the path
names it. So a caller who can create in any schema on their own path, or in
their own temporary schema, can supply the helper that the owner's privileges
then run. PostgreSQL's manual prescribes the remedy under "Writing SECURITY
DEFINER Functions Safely": a `SET search_path` on the routine, with `pg_temp`
named and last. That form is required, and nothing weaker.

*Why the stored setting and not the declaration.* The declaration is the
user's text, passed to the engine verbatim (`create_module`). Finding
`SECURITY DEFINER` and a `SET` clause in it would mean parsing a header this
tool never parses (DECISIONS 517 gives the same reason for closing every
routine to `PUBLIC`). The engine's own answer is `prosecdef` and `proconfig`
after the `CREATE`. The check therefore runs inside the transaction that
wrote the routine, and a refusal rolls it back:
- a transactional apply, after its statements;
- `bootstrap`, after its statements;
- a staged run, in a transaction of its own for each transactional step of a
  plan that writes a routine, so that nothing unsafe commits.

A path value is split as the engine writes it, so a quoted schema holding a
comma is one entry, and `"pg_temp"` and `pg_temp` are the same. Only
whitespace outside quotes separates entries: `"pg_temp "` names another
schema and leaves the real `pg_temp` implicit (#1009). `pg_temp` must also
appear exactly once. The engine searches in order, so `pg_temp, app, pg_temp`
searches the caller's temporary schema before `app` however the path ends
(#1012). Both were measured on 18.6.

*Why not pin the bindings instead.* #322 asked for either this refusal or
pinning a definer's external dependencies. A binding is made at run time, long
after `apply` has checked anything. DEC-319.1 pins what an apply can observe,
and a caller's later path is not one of those things. The maintainer chose
the refusal (2026-09-25).

*What it does not judge.*
- Whether a role other than the owner can create in a schema the pinned path
  names. That would re-derive the engine's authorization (DECISIONS 521), and
  it is #1004.
- A definer routine the plan does not write. One already in the database in
  the unsafe form is not this plan's change, and refusing an unrelated plan
  for it would refuse a valid plan.
- Transitive helpers. A helper that a definer calls is resolved on the
  definer's pinned path, which is what this entry fixes. A helper that is itself
  a definer is held to the same form only when the plan writes it.

<a id="dec-942-1"></a>

**DEC-942.1. When a PostgreSQL plan creates or rebuilds a function, what the
plan itself adds that can call one goes after the last function it creates
(#942).** DEC-314.1 places what the catalog says depends on a dropped module.
An addition this plan makes is not in the catalog yet, so that pass never sees
it. The differ puts a check or an index in class 13 and a default in class 9,
ahead of every module in class 14. A check calling the rebuilt function was
therefore created against the old one, and the rebuild's `DROP FUNCTION` was
refused because of it.

Which function an expression calls cannot be known without parsing it, and the
planner does not parse expressions (DECISIONS 174). So the rule is positional
rather than per call. When the plan creates or rebuilds a function, these move
after the last function the plan creates, keeping their order. A function new
to the database counts as well (#1168): what calls it names a function that is
not there yet, and the engine refuses it. A routine counts as a rebuilt
function when the plan drops and creates it and either side is a function. A
procedure that becomes a function counts (#1024), and so does a function that
becomes a procedure, since the same revision may create another function a new
check calls (#1047). What moves:

- every check;
- every index with a filter, since an index's columns are names and its filter
  is the only place a call can be;
- every default being set.

A unique index with no filter stays where it is: it holds no expression, and a
foreign key in its class may rest on it.

Two shapes are left to the engine, and they fail loudly: the apply is refused
and rolls back.

- **A default a row the plan writes takes.** That is an insert that omits the
  column, or an update that sets it back to its default. Row writes come
  before the modules, and such a row would take the old default, which records
  rows the declarations did not ask for. A write that spells the column, or
  touches only other columns, takes nothing from it, and the default moves
  (#1030).
- **A column added with a default that calls the function.** The column has to
  exist before any module that reads it.

A table the plan creates carries its checks, indexes and column defaults
inside one `CreateTable`. That change cannot move, since views and routines
may read the table. So when the plan creates or rebuilds a function, a new
table ahead of the last function create is split first (#1027):

- its checks become `AddCheck`;
- its filtered indexes become `AddIndex`;
- its column defaults become `AlterColumnDefault`.

The rule above then places them. A default stays inside the `CREATE TABLE`
when a row the plan writes takes it, or when no ids file names the column.
A split-out check asks for `--allow constraint`, as any added check does. The
apply's read-back holds a created column to the default a later change of the
same plan sets, once every statement has run. At a staged checkpoint before
that change, either state passes. A split-out index answers for its whole
structure through its `AddIndex`, as a split-out foreign key does through its
`AddForeignKey` (DECISIONS 184). With only its name, a same-named index of
another shape, put there by another session during a staged run, would be
recorded as this plan's.

A plan that rebuilds no function keeps the differ's order. Measured on
PostgreSQL: a function edit together with a new check, filtered index and
default calling it applies, `verify` is clean, and planning again reports no
changes. Before the move, the plan put the check ahead of `CREATE FUNCTION`.

*Amended by [DEC-1364.1](#dec-1364-1): an addition moves only when its text
names a function the plan creates or rebuilds, a new table splits out only such
parts, and a column added with such a call follows the create instead of being
left to the engine.*

<a id="dec-230-1"></a>

**DEC-230.1. A routine arriving does not rebuild a view that names it only as
a bare relation after `FROM` or `JOIN`; every other shape keeps DECISIONS
307's conservative rebuild.** The name-and-path test rebuilt such a view
although a `pg_proc` row cannot capture a `pg_class` reference, and the
rebuild is refused wherever the view has a dependent the plan does not
manage, so a plan that only added the routine was refused.

The exception proves irrelevance rather than classifying syntax, which is
where PR #542 grew into a partial grammar and was abandoned. It answers only
for a view and a routine arrival, and only when every mention of the name in
the view's code-only text is a bare word after `FROM` or `JOIN`, followed by
neither `(` nor `.`. Any other mention, a qualified or quoted one, or no
mention this scan can see, keeps the rebuild. Its only possible error is
therefore the rebuild the test already synthesized.

Measured on PostgreSQL 18.6 and 16.15: a bare word without parentheses is
never a call (`SELECT z` beside `z()` is `column "z" does not exist`,
`FROM fonly` beside `fonly()` is `relation "fonly" does not exist`), and a
view reading `FROM orders`/`JOIN orders` keeps reading the table after
`CREATE FUNCTION orders()` earlier on its path. Qualified mentions are
excluded on evidence: `FROM` also opens `extract(... FROM t.dd)`, where
column notation reads `t.dd` as `dd(t)`, and that view recreated after a new
`dd(t)` arrives binds it. A relation arriving also brings a row type that
type positions capture, so relation arrivals stay conservative.

<a id="dec-1364-1"></a>

**DEC-1364.1. What a plan adds follows a function the plan creates or rebuilds
only when its text names that function, read by the engine's lexer; a new
column that names one follows its create, and what may read the column
follows the column (#1364).** DEC-942.1 assumed every check, filtered index,
default and expression change calls a function the plan creates, and moved
them all after the last create. For an added column that assumption breaks a
reverse edge: a function the plan creates may read the column, and the engine
resolves a SQL body's columns at `CREATE FUNCTION`. So such a column stayed
ahead of every create, and one whose default or generation expression called
a created function was refused by the engine, and the apply rolled back
(DEC-1168.1, #1350).

**Which functions a text may call** is read the way `creation_order_with`
reads a module (DECISIONS 315): the function's bare name as a token outside
literals and comments, by the PostgreSQL lexer (`pbps_pg::generated::may_name`,
the scan of DEC-1316.1). A string literal's contents count too, read by the
same scan, so a quoted name in one is one name, delimiters and all, except
that a reserved word bare is a name there: measured on 18.6,
`'select(integer)'::regprocedure` resolves the function `select`. A comment
is no literal, nor is a Unicode identifier's `UESCAPE` character
(`Lexicon::string_literals`, `pbps_pg::generated::may_call`).
Measured on 18.6, a literal an OID-alias type
reads names the function to the engine: `'app.f(integer)'::regprocedure`,
`'app.f'::regproc` and `regprocedure('app.f(integer)')` are refused before the
function exists, and record a dependency on it after. Without a cast, such a
literal may be read as a default of a column of that type, or compared with
one, so every literal counts, and so does `'app."my func"(integer)'`. The
schema is not compared, and a column, field or literal word of the same name
counts. A false yes costs a later position. A call
the text spells is never missed; one made inside another function the text
calls is that function's own, as before.

- `after_the_rebuilds` moves a check, an index holding an expression, a
  default being set and a changed generation expression only when its text
  names one; the rest keep the differ's place. What validates a recomputed
  column moves with its expression, as before.
- `split_new_tables` takes only such parts out of a new table. A check calling
  nothing the plan creates stays in `CREATE TABLE`, and asks for no `--allow
  constraint` of its own.
- `after_their_functions` places a column added with a default or a generation
  expression that names one. The stretch from the column to the last function
  create is ordered again as a stable topological order: the column waits for
  the creates its text names, and every later change that may need an earlier
  one keeps following it. Anything not shown independent keeps its order. What
  may need a new column: a module naming it, or naming its table; a row
  writing it or taking its default; a change of its table naming it; a foreign
  key referencing it. A module naming the table counts whatever it spells,
  because the ways to take a table's whole column shape without naming a
  column form no closed list. Measured on 18.6, a view's or a `BEGIN ATOMIC`
  body's `*`, a `NATURAL` join, and a positional `INSERT INTO t VALUES (…)`,
  atomic or not, are all bound to the columns when the module is created, and
  a column added later is not theirs. A module needs another it names, in code
  or in a literal as above, a view a trigger is on, an overload of its own name
  (DECISIONS 212), and what it declares in `depends_on:`. A row needs nothing
  to cross it: a trigger the plan creates must not fire on a row written
  before the modules.

When no order exists, the plan is refused by name, naming the column, the
functions, and what needs the column, with the two-plan remedy: the functions
in a plan of their own first, or the column without the call first. The
genuine case is a function that reads the column it is called from, directly or
through a function it calls. The engine refuses either create first, so there
is no order to find. A row the plan writes into the column is refused the same
way. Both used to fail inside the apply. Because both directions are
over-approximated, a refusal can name a cycle the engine would not have:
- a function that names the column's table but reads only its other columns,
  such as a default `app.next_id()` reading `max(id)`. That plan also failed
  inside the apply before this rule, which kept the column ahead of the
  function it calls.
- a column calling a built-in that shares a created function's name, beside a
  function naming the table. The earlier rule kept such a column ahead and
  applied it.

The remedy applies either in two plans.

Initially left to the engine: a generated column of a table the plan creates
that calls a function the plan creates or rebuilds. Taking only that column
out of `CREATE TABLE` would add it last and change column order. DEC-1274.2
introduced a whole-table hold; [DEC-1503.1](diff.md#dec-1503-1) now splits the
entire suffix in declaration order instead. The other corners on #1350 are
not this rule's. A release
(DEC-1316.1) whose new expression names no created function now keeps its
place, so its retype is refused only when the release names one.

Pinned by `an_addition_naming_no_created_function_keeps_its_place`,
`a_function_named_only_in_an_oid_alias_literal_is_followed`,
`a_function_named_only_in_a_comment_is_no_call`,
`a_module_naming_a_moved_module_in_a_literal_follows_it`,
`a_column_calling_a_new_function_follows_it_and_its_readers_follow_the_column`,
`a_module_naming_the_table_follows_a_moved_column`,
`a_declared_dependency_holds_a_module_behind_a_moved_reader`,
`a_column_calling_a_function_that_reads_it_is_refused_by_name` and
`a_row_writing_a_column_that_calls_a_new_function_is_refused`
(`crates/pbps-cli/src/dependents.rs`), and the live
`a_new_column_calling_a_new_function_follows_its_create`,
`a_new_column_calling_a_rebuilt_function_follows_the_rebuild` and
`a_new_column_calling_a_function_that_reads_it_is_refused_by_name`
(`crates/pbps-cli/tests/flow_pg.rs`).

*Amended by [DEC-1274.2](#dec-1274-2), then narrowed by
[DEC-1503.1](diff.md#dec-1503-1): creation parts expose a new table before its
generation calls planned functions; only the two unsplittable shapes without
expression-replacement capability retain the whole-table hold.*

<a id="dec-1274-2"></a>

**DEC-1274.2. A new table's generated column follows the function it calls,
in the plan and on scratch; DEC-1503.1 limits the whole-table hold to its two
unsplittable shapes (#1274).** DEC-1364.1 initially left such a table to the
engine: taking only its generated column out of CREATE would change column
order, so the table stayed ahead of the function and the engine refused it. The
resolver's scratch compile of the desired namespace failed the same way, even
for a plan that changed nothing (#1303 review).

The original `after_their_functions` rule held the whole `CreateTable` as it
held an added column: the table waited for the creates its generation text
named, by the same lexer scan, and every later change that might need it
followed it — a module naming the table, a foreign key referencing it, a row
it received. This preserved column order without splitting. A function that
needed the table it was called from closed a cycle, refused by name with the
two-plan remedy. DEC-1503.1 permits a generation function to read the prefix;
a suffix-column or whole-row dependency still closes that cycle.

Scratch reconstruction (DEC-613.1) originally applied the same hold to its
own phases: such a table, with what it held before the modules, joined the
modules phase after the last function its generation text named; a module ahead
of it that named the table, or named something so moved, followed it; and a
foreign key naming it waited for the end of the modules. The shared parts of
DEC-1503.1 now expose the prefix before those functions and delay readers
until the suffix is complete; the two unsplittable exceptions retain the hold.

The resolver's own ordering of a sealed plan treats a generation expression as
it treats a default, since both are the column's `pg_attrdef` (DEC-1168.1): the
step that writes one provides its surface, so a function it calls precedes it;
a rewritten expression releases what the old text bound, so it precedes the
drop of a routine that text called; an execute grant on a routine it calls
precedes it; and an unchanged expression that binds differently is rewritten in
place with its own text, which a server without `SET EXPRESSION` refuses by
name. A step's binding edge to itself is skipped, since a new table's
generation expression reads columns the same `CREATE TABLE` makes.

Whether a later change names such a table is read as `may_call` reads a
function: the name as code or inside a string literal, since an OID-alias
literal such as `'app.a'::regclass` names the table to the engine as a default
or view is created (measured on 16 and 18). A new table names an earlier one
only that way, through a column of its row type or through a foreign key;
otherwise two new tables stay independent. Its array type is not guessed: the
engine's spelling for it depends on what the namespace already holds, and later
objects can rename it (measured on 16 and 18), so a guessed spelling can name
another object and close a cycle no order has. A table named only by its array
type was left for #1503; DEC-1503.1 instead exposes that type at the table's
ordinary creation position.

*Narrowed by [DEC-1503.1](diff.md#dec-1503-1): the whole-table hold remains
only when a partition key is in the creation suffix or a generation reads a
later column, and no connected PostgreSQL 17+ capability permits expression
replacement. Other new tables create their prefix at the ordinary position;
the suffix preserves declaration order. Array spellings are neither guessed
nor ordered by trial.*

The retained hold is pinned by
`a_generation_reading_a_later_column_keeps_the_whole_table_hold_offline`
(`crates/pbps-cli/src/dependents.rs`). The shared parts are pinned by
`generated_columns_and_readers_follow_functions_but_relation_names_precede_them`
(`crates/pbps-pg/src/resolver/reconstruct/tests.rs`), and the live
`a_new_table_generating_from_a_new_function_follows_its_create`
(`crates/pbps-cli/tests/flow_pg.rs`) and
`a_table_generating_from_a_declared_function_compiles_on_scratch`
(`crates/pbps-pg/src/resolver/binding_tests.rs`).

<a id="dec-1576-1"></a>

**DEC-1576.1. A connected PostgreSQL plan whose expression names, in a
literal, a relation the plan creates only after it is refused with a two-plan
remedy; it is not reordered (#1576).** The differ sets a default, a check, an
index's text and a generation expression ahead of the indexes and views a plan
creates. PostgreSQL resolves an OID-alias literal such as
`('app.ix_new'::regclass)::text` when the expression is created (measured on
18: `relation "app.ix_new" does not exist`, and the apply rolled back). So a
plan that adds `ix_new` and sets that default fails the apply after approval.

Moving the expression after the relation, as DEC-1364.1 does for functions,
was rejected. The case is rare, the move would have to pass the plan's row
writes and the checks that judge them, and every such pass has invited its own
corner cases. A refusal costs the user one more plan: deploy the relation,
then the expression.

`names_a_later_relation` runs on the final order, after every reordering pass,
on the connected PostgreSQL path and on `bootstrap`; an offline plan is a
preview that `apply` never accepts. Bootstrap runs the reordering passes that
read no catalog since #1585, so it inherits the case: an index split out of a
new table and moved after a function of the same name, a match DEC-1364.1
makes by name alone, can follow a default that names it. It is refused before
any script is written or DDL runs. A qualified name is refused offline; an
unqualified one is asked of the target with `--db`, before a `--sql` script
beside it is written, and refused with `--sql` alone, which has no target to
ask (#1599 review).
- **The expressions read** are a default, a partition's own default, a check,
  an index's text and a generation expression, and a module's definition. A
  view and an atomic body bind a literal as they are created, and so does a
  SQL string body under the pinned `check_function_bodies = on` (measured on
  16 and 18), so a routine's string body, the literal after its `AS`, is read
  one level in. A view's or an atomic body's literals are data and are read
  once. A PL/pgSQL
  body binds its literals only when it runs; it is read alike, at the cost of
  a second plan where it names a relation created after it (#1599 review).
- **Where an unqualified name is looked up** is the path its expression is
  bound under: `pg_catalog`, then the expression's own schema (the write
  path). A routine's string body is the exception. It is analysed under the
  routine's own `SET search_path`, which the engine applies before the
  validator; an atomic body and a view are parsed under the session's path
  (measured on 16 and 18). The clause is read from the header at depth zero,
  past the parameter and return lists, in the engine's own lexis, the last of
  two winning and each quoted argument one schema, as the engine stores them
  (measured on 18). The header is read clause by clause, each `SET` value
  list to its end, so an entry named `begin` or `return` never starts a
  body; a clause it cannot read leaves where the body is unknown, and every
  literal is then read one level in.
- **A string body's literal binds nothing.** It is only checked as the
  routine is created, so any schema on the routine's path that holds the
  name by then satisfies it: it is refused only when none does and one will
  later, and the target is asked about every schema the plan does not fill
  later. A default, a view and an atomic body bind the relation their name
  first finds, so for them the path is walked in order and the first later
  relation is the reference (#1599 review).
- **Which spellings of that clause are read** (#1604). Two forms: the one
  `pg_get_functiondef` writes and `pull` therefore declares, one
  single-quoted literal per schema (`SET search_path TO 'a', 'b'`), and a
  list of plain or double-quoted identifiers. Clauses are read forward,
  each value list to its end, so an entry named `set` stays an entry and the
  last clause wins. Any other spelling (a dollar-quoted argument, an escape
  string, `FROM CURRENT`, `"$user"`, a comment inside the clause) is
  unread, and an unread path matches a later relation of that name in any
  schema. That costs a second plan, never a failed apply. Re-implementing
  the rest of the grammar was the alternative; five review rounds on #1599
  each found the next slice it lacked, so the contract is the readable
  forms, not the grammar. The path is walked in order up to the first schema
  the name binds in: a relation the plan makes earlier binds it there, one it
  makes later is the reference, and the target is asked about the schemas
  ahead of it. A path the scan cannot read (`FROM CURRENT`, `"$user"`, an
  escape string) matches a later relation of that name in any schema
  (#1599 review).
- **The relations a change brings:**
  - a table it creates, with the indexes, unique constraints and primary
    key the create holds;
  - a table renamed to a name;
  - an index or unique constraint added;
  - a primary key set;
  - a view created.

  An unnamed key's index arrives under the name the engine generates
  (#1619). Measured on 18, that name is `<table>_pkey`, with the table's part
  cut to fit 63 bytes. While any relation of the schema holds that name, a
  composite type included, the engine uses `_pkey1`, `_pkey2`… instead.
  - The cut counts the database's encoding, as above. So past the limit, the
    name is told only when the part kept is ASCII.
  - A generated name the plan also declares is the declared relation's.
  - Of two keys generating one name, as two tables sharing their first 58
    bytes do, only the first holds it, and the second is numbered (measured
    on 18, #1640 review).
- **What counts as later is the statement, not only the change (#1592).** A
  new table is several statements, and its own relations come after some of
  its expressions. Measured on 18, in the order the emitter writes them:
  - Its defaults and generation expressions see the table itself, but no
    index of it, not even the inline primary key's. That index is built at
    the end of the `CREATE TABLE`, after they are resolved.
  - Its checks are added after its primary key and unique constraints.
  - Its indexes come last, one by one in name order, and each one's
    expression and filter see only those before it.

  So a new table whose default names its own index is refused, though both
  are one change. Every other change is one statement, and the relation it
  creates exists only once that statement has run: an index whose filter or
  expression names the index, and a view naming the view, fail (measured on
  18). Only a new table is seen by its own defaults and checks (#1617
  review).
- **What counts as naming one:** a literal is read as `regclass` input reads
  it (measured on 18). The whole literal must be the name: optionally
  schema-qualified (a catalog before the schema allowed), with white space
  allowed around the dot. An unquoted part runs to a dot or white space, and
  only its ASCII letters fold to lower case; quoted parts are verbatim. An
  input of digits alone is an OID, not a name, and so is `-` exactly (OID 0).
  Each part, quoted or not, is cut silently to the 63-byte identifier limit,
  as the input's splitter cuts it, so a literal of 64 `a`s names the 63-`a`
  relation (#1593). The splitter counts bytes of the database's encoding,
  which an offline plan cannot know. So only a part whose first 63 bytes are
  ASCII is cut, the same in every server encoding. A part with other
  characters inside the limit is kept whole and matches no declared name.
  Cutting it by UTF-8 would refuse a valid plan in a single-byte database,
  LATIN1 or WIN1252, where 62 `a`s and `é` are 63 bytes (measured on 18,
  #1627 review).
  An unqualified name is a candidate only in the schema the expression is
  written in, the whole write `search_path` the CLI emits (it configures no
  extras). A literal that only contains the name, a name in a comment, or
  another schema's name is no reference. A literal that is the name but is
  not cast can be refused; that costs a second plan, where a missed reference
  costs a failed apply.
- **The target settles an unqualified candidate.** `pg_catalog` is searched
  ahead of the write path, so an unqualified name that resolves there, such
  as `'pg_class'`, binds the catalog's relation whatever the plan creates. It
  is asked, and only a name it does not hold is refused. The arrival's own
  schema is never asked, and a qualified candidate is always refused. A
  relation of that name there now is one the plan must remove before its
  create. Removed before the expression, the expression fails; removed after
  it, the removal does, since the expression depends on what it bound
  (measured on 18: `cannot drop index app.ix_new because other objects
  depend on it`). So a plan that rebuilds a relation an expression names is
  refused like one that adds it (#1589).

  A generated name is the exception. One held now makes the engine number
  the key's index, and the literal names what holds the name. So every
  schema whose later arrival is a generated name is asked, qualified or not:
  the arrival's own, and each such schema on a checked string body's path
  (#1619, #1640 review). A plan without a target refuses it.

Pinned by `an_expression_naming_a_relation_the_plan_creates_later_is_refused`,
`a_new_tables_own_indexes_arrive_after_its_expressions`,
`an_unnamed_keys_generated_index_name_arrives_with_the_key`,
`a_change_naming_the_relation_it_creates_is_refused`,
`a_relation_literal_is_read_as_regclass_input_reads_it` and
`a_later_name_is_looked_up_where_the_write_path_searches`
(`crates/pbps-cli/src/dependents.rs`), the live
`a_default_naming_an_index_the_plan_creates_later_is_refused_and_two_plans_deploy_it`,
`a_new_tables_default_naming_its_own_index_is_refused_and_two_plans_deploy_it`,
`a_default_naming_an_unnamed_keys_index_is_refused_unless_the_name_is_held`,
`a_name_that_already_resolves_on_the_target_is_not_refused`,
`a_name_the_plan_rebuilds_is_refused_although_it_exists_now`,
`a_default_naming_a_later_index_past_the_identifier_limit_is_refused` and
`a_literal_cut_differs_by_encoding_so_a_single_byte_name_is_not_refused`
(`crates/pbps-cli/tests/flow_pg.rs`), and the live
`a_relation_lookup_finds_every_kind_by_its_exact_name`
(`crates/pbps-pg/tests/live.rs`).

*Amended by [DEC-1645.1](#dec-1645-1): a connected plan tells the name an
unnamed key's index arrives under from what holds its candidates on the
target and what the plan frees and adds before the key, instead of asking
the target whether the generated name is held now.*

<a id="dec-1645-1"></a>

**DEC-1645.1. A connected PostgreSQL plan tells the name an unnamed primary
key's index takes by walking the plan from what holds its candidates on the
target now (#1645).** DEC-1576.1 read that index as arriving under
`<table>_pkey` and asked the target whether a relation of the schema held
that name now. Three plans it approved failed their apply:
- a second key cutting to the first's name, whose index the engine creates
  under `_pkey1`, named by a default of the second table;
- a key whose name a relation the plan drops before it holds now: the target
  answered for the relation, the drop freed the name, and the key took it;
- an unnamed key replaced, with a default set between the drop and the add
  naming the index: the old index answered, and was gone by then.

What the engine does, measured on 16 and 18 (`ChooseRelationName`):
- It tries `<table>_pkey`, then `_pkey1`, `_pkey2`…, cutting the table's
  part to fit 63 bytes each time: 58 bytes for `_pkey`, 57 for `_pkey1` to
  `_pkey9`, 56 for `_pkey10` on.
- It takes the first name that no relation of the schema holds, of any
  kind, a composite type's included, and that no constraint of the schema
  is named, a check or a unique constraint on another table included. An
  enum, a domain, and a constraint of that name in another schema hold
  nothing. `ALTER TABLE … ADD PRIMARY KEY` chooses the same way.
- It chooses when the statement runs: a holder dropped earlier in the same
  transaction frees the name.

So a connected plan reads the target's holders of every name each unnamed
key may try, relations and constraints, in the planning transaction. It
reads them in the key's schema and in every schema the plan moves a table
into it from: a table moved to another schema takes its indexes, its
constraints and the sequences its columns own along under their names
(measured on 16 and 18; a sequence no column owns stays, #1729 review).

The plan is then replayed from those holders, change by change. Each holder
is followed by its name and its owner's name as they are at that point, so a
change matches it by the name the change carries. A drop emitted before a
rename names the table as it was, and one emitted after names it as it is.
- A rename moves what the table owns, and the table itself.
- A drop frees what it drops: a relation, an index, a constraint, a key's
  index and constraint, a table with everything it owns, or a view.
- A relation and a constraint of one name are two holders. A check and an
  index of one name on one table can coexist, and dropping one leaves the
  other (measured on 16 and 18).

Before each key, the holders still there count, as do an earlier arrival,
an earlier constraint and an earlier key's index. The key takes the first
candidate left free, and that name is its arrival like any declared one, so
the target is no longer asked about it. Past the identifier limit, a
candidate is told only when every byte the cut may keep is ASCII, so the cut
falls in the same place in every encoding. In LATIN1, 57 `a`s and `é` keep
the `é` that a UTF-8 cut drops (measured on 18).

An earlier form judged each holder against the whole plan at once. Review
of #1729 found it applying a drop to a holder that had not yet moved where
the drop ran, and mapping a drop through a rename that came after it. A
replay counts each change where it runs, so neither can happen.

A holder the replay cannot tell is freed is kept, an index going with a
dropped column, for one. The key is then read as numbered where the engine
may not number it. That can miss a reference, the failed apply DEC-1576.1
accepts; reading it freed could refuse a valid plan. Offline, as in a
bootstrap without a target, the index still arrives under `<table>_pkey`
and DEC-1576.1's rule stands: the target would be asked, and with none the
literal is refused. A bootstrap with a target reads the holders as a plan
does.

Asking the target about each numbered name, as DEC-1576.1 asked about the
first, was the alternative. It cannot see what the plan frees or adds
before the key, the cause of all three failures.

Pinned by `a_key_takes_the_first_candidate_free_when_it_is_created`,
`a_rename_moves_the_names_a_table_holds` and
`key_name_prefixes_cover_every_candidate`
(`crates/pbps-cli/src/dependents.rs`),
`a_numbered_key_name_cuts_the_table_again_to_fit` (`crates/pbps-pg/src/lib.rs`),
and the live
`a_key_named_by_what_holds_its_candidates_when_it_is_created_is_refused`
(`crates/pbps-cli/tests/flow_pg.rs`) and
`key_name_holders_name_each_holder_its_owner_and_its_kind`
(`crates/pbps-pg/tests/live.rs`).

<a id="dec-2083-1"></a>

**DEC-2083.1. `depends_on:` declarations that close a cycle are refused by
name, before anything is planned.** Each member asks to be created after
another, so no order honours them all. A cycle of views is creatable in no
order; routines that call each other may be creatable in any, but the
declarations still ask for two orders at once. Planned in name order, as a
cycle the identifier scan reads still is, the plan broke one of them
without saying which. The debug-build verifier then reported that
`depends_on:` as broken and panicked. Run as a plan-time refusal, it would
have refused the plan anyway, with less to go on.

Refused like a rename cycle (DEC-1966.1). The cycle is named: every module
in it, and the remedy is to remove the declaration that does not hold.
`validate` reports it as `schema.dependency-cycle`, which `plan --db`
refuses before planning. The differ refuses it too, since an offline plan
does not ask `validate`'s questions first.

The alternative was to keep name order and have the verifier skip declared
edges inside a cycle. It plans what the declarations contradict and leaves
the engine to object mid-apply. A module that lists itself is a cycle of
one: the differ refuses it with the rest, and `validate` leaves it to
`check_dependencies`' own finding. A target that is not declared closes
nothing, since only declared modules are walked.

Pinned by `a_depends_on_cycle_is_refused_with_every_member_named`
(`crates/pbps-model/src/module.rs`) and
`a_depends_on_cycle_is_refused_before_planning`
(`crates/pbps-cli/tests/flow_neutral/validate.rs`). A broken acyclic declaration is still the
verifier's: `a_broken_depends_on_is_refused_as_declared`
(`crates/pbps-diff/src/order/tests.rs`).


<a id="dec-2181-3"></a>

**DEC-2181.3. Review opaque roots; rely on DEC-319.1 for their callees.** Owner and actor trust applies to every type and routine on the whole input path, including code-free and built-in objects: an untrusted owner can add code after validation. Pinning adds to that trust; it never replaces it, including the existing `trusted_roles` rule. Do not enumerate callees or require a function-level `search_path`: PL/pgSQL and string SQL have no complete catalog dependency closure on PostgreSQL 16 and 18. Review approves the shown routine, whatever it calls as those routines stand at plan time, and SQL built from data which pbps cannot show. Sessions use DEC-1564.1's empty path, but inside an emitted statement's scoped `search_path`, an unqualified call can resolve to a routine created during apply. DEC-319.1's broad pins detect that and roll back before COMMIT in transactional apply, or detect it after a nontransactional staged step: detection, not prevention. Measured on 16 and 18, an unchanged opaque root's replaced callee is refused before statements, and a newly created scoped-path overload can execute before the closing pin check rolls back the statement.

Pinned by `an_unchanged_opaque_root_has_a_changed_callee_refused_before_any_statement`, `a_scoped_path_overload_created_during_a_statement_is_detected_before_commit` and `pinned_type_routines_require_owner_and_actor_trust_on_postgres_16` / `pinned_type_routines_require_owner_and_actor_trust_on_postgres_18`, plus `whole_input_path_owners_require_trust_and_later_checks_invalidate_pins_on_postgres_16` / `whole_input_path_owners_require_trust_and_later_checks_invalidate_pins_on_postgres_18`, live on 16 and 18.

<a id="dec-2329-1"></a>

**DEC-2329.1. A SQL Server view's `WITH SCHEMABINDING` is a module option, not
text the model drops.** (#2329.) Decision 30 refused a schema-bound view
because the model had nowhere to keep the option. The choices that are not the
obvious ones:

*Where the option lives.* `Module.options.schemabinding` for a view, written
by the emitter between the name and `AS` and read back by `split_module` from
the same place. A function keeps `WITH SCHEMABINDING` in its header text,
which is the user's from the name on (parameters, return type): a flag beside
that text would be a second source of truth, and inserting the clause would
mean parsing it. So the YAML key is refused on a function, a procedure and a
trigger, by the loader and again by validation for a module that reaches the
emitter another way, and on PostgreSQL. The options sit in one struct so a
later option does not touch every place a `Module` is written. This change moves the plan format to 54, the state format to 33 and the
schema set to 62, because an older build would read the key as unknown or
drop it.

*It is compared.* The differ compares the options with the definition, so an
identical view is no change and turning the option on or off is an in-place
`CREATE OR ALTER`, which sets it either way (measured on 17.0.4075.5, the
view keeping its grants). The word in a definition is no proof of the clause
(DEC-1431.1): the splitter reads only the header, and the header must agree
with `sys.sql_modules.is_schema_bound` before a view is managed.

*What pull keeps unmanaged, and why it says so.* Any other view option
(`VIEW_METADATA`, alone or beside `SCHEMABINDING`) still makes the view
unmanaged. The reason now names which: a CLR object, a definition the login
cannot read (created `WITH ENCRYPTION`, or no `VIEW DEFINITION`), a view with
an option pbps cannot hold. Recreating a view without an option nobody noticed
it had is the one direction that removes a guarantee.

Pinned by `toggling_schemabinding_is_an_alter_and_an_identical_view_is_none`
(`crates/pbps-mssql/tests/engine_effects.rs`);
`a_schema_bound_view_is_managed_with_its_flag`,
`unmanageable_modules_are_inventoried_with_the_reason`,
`a_view_whose_header_and_catalog_disagree_about_schemabinding_is_inventoried`,
`a_views_schemabinding_round_trips_through_the_emitter_and_the_splitter` and
`an_unaccountable_definition_does_not_split`
(`crates/pbps-mssql/src/introspect.rs`);
`a_view_declares_schemabinding_and_absent_means_off` and
`only_a_view_may_say_schemabinding` (`crates/pbps-load/src/lib.rs`);
`a_views_schemabinding_survives_formatting_and_the_default_writes_nothing`
(`crates/pbps-load/src/fmt.rs`);
`only_a_view_carries_schemabinding_as_an_option`
(`crates/pbps-mssql/src/validate.rs`); and the live
`a_schema_bound_view_round_trips_through_pull_plan_and_apply` and
`pull_reads_every_kind_of_module_back`.

<a id="dec-2329-2"></a>

**DEC-2329.2. A plan drops and creates again the schema-bound modules a change
would strand, through the classes and the effects, not a pass.** (#2329.) A
schema-bound module is a dependent the engine enforces, and the order of
module drops (first) and creates (after the table changes) already brackets
what is needed. All that was missing was which modules need it.

*What the engine refuses* (measured on 17.0.4075.5). A bound view stops
`ALTER COLUMN` of a column it reads for a retype, a collation change and a
nullability change (5074 behind 4922), `DROP COLUMN` (4922), `sp_rename` of
the column or the table (15336), `DROP TABLE` (3729), and `ALTER` or `DROP`
of a view or function it reads (3729). A column it does not read, adding a
column, a default, a check and a primary key are not stopped.

*The rule.* `Dialect::schema_bound_teardown` names the bound modules the
plan's changes strand, plus every bound module bound to one of those, and the
differ writes a `DropModule` and a `CreateModule` in place of any `AlterModule`
or absence of change, before `diff_roles`, so the grants a rebuilt module
loses are written again. `Mssql::engine_effects` asks the same question
(`binding::torn_down_by`) and requires the module `Absent` while the change
runs, so the verifier refuses an order that leaves the view standing and one
that creates it before the change. No pass, rank or tie-break was added.
Creates already require a bound caller's callees `Final` (DEC-2192.1); that
now covers a bound view.

*Which callers.* The match is the lexical, over-approximating scan the rest of
the dialect uses (`may_name_qualified`, `may_name`): a false yes rebuilds a
view that needed no rebuild, a false no leaves the engine to refuse the apply,
which rolls back. A view over a column needs both its table and the column
named. A bound function is rebuilt around a column or table change like a view
is; around an in-place alter of a callee it keeps the ordering of DEC-2192.1
and DEC-2228.1, which is why only a view is stranded by a callee's alter.

*What a rebuild costs.* The drop keeps its `destructive` risk gate, as a kind
change does; a waiver would need the saved-plan validator to derive risks
across changes. Declared grants come back through `diff_roles`, which treats
the drop as it treats any other; a grant to a principal no declaration names
does not, as for any drop and create. An in-place alter is still `CREATE OR
ALTER` and keeps its grants.

*What goes with the view.* Measured on 17.0.4075.5, `DROP VIEW` also drops the
view's `INSTEAD OF` triggers (a `CREATE OR ALTER VIEW` after it does not bring
them back), while a view's grant is the one `diff_roles` writes again. A
trigger is not a name the view's body reads, so the lexical scan never finds
it. `Mssql::schema_bound_teardown` therefore adds the declared triggers on a
torn-down view (`binding::with_attached_triggers`), and the same loop turns
them into a drop and a create: the drop before the view's, the create after
it, by the order modules already have (a trigger after the object it is on).
Without it the apply succeeded, the read-back found the managed trigger gone
and the run was recorded as moved. A trigger on a view that stays standing is
left alone. Extended properties and statistics are not managed on this
dialect, so nothing else drops with a view that a declaration would restore.

Pinned by `a_bound_view_is_dropped_before_and_created_after_a_retype_of_a_column_it_reads`,
`a_bound_view_is_rebuilt_only_around_the_changes_the_engine_refuses`,
`an_unbound_view_is_left_standing_beside_the_same_retype`,
`a_bound_view_goes_before_the_drop_or_rename_of_its_table`,
`a_view_bound_to_a_rebuilt_view_is_rebuilt_with_it` and
`a_bound_view_is_rebuilt_around_an_in_place_alter_of_the_view_it_reads`,
`a_trigger_on_a_rebuilt_view_is_dropped_before_it_and_created_after_it` and
`a_trigger_edited_dropped_or_added_beside_a_rebuilt_view_is_planned_once`
(`crates/pbps-mssql/tests/engine_effects.rs`); and the live
`a_schema_bound_view_is_rebuilt_around_a_column_change`,
`a_trigger_on_a_rebuilt_schema_bound_view_comes_back` and
`the_catalogs_edges_refuse_what_the_engine_would`
(`crates/pbps-cli/tests/flow.rs`).

<a id="dec-2329-3"></a>

**DEC-2329.3. An indexed view's indexes are part of the module that carries
them, restated by every create and alter of it.** (#2329.) An indexed view is
a schema-bound view with a unique clustered index and any others. The choices
that are not the obvious ones:

*Why the indexes ride with the view.* Measured on 17.0.4075.5, `CREATE OR
ALTER VIEW` drops every index the view has, even when the text is identical
and the view stays bound. A view managed without its indexes would lose them
at the first restatement, and the read-back would show a different module.
So `options.indexes` and `options.clustered` belong to the module: the
differ compares them with the rest, an index edit is an in-place alter, and
the create and the alter both emit the `CREATE OR ALTER VIEW` and then one
`CREATE INDEX` per index, the clustered one first (1940 otherwise). A
separate `AddIndex` per view index was the alternative; it would carry a view
through code that finds a table by uid, and a restatement would still have to
re-create what the alter dropped. Restating all of them for one edit costs a
rebuild of the view's indexes, which is what the engine does anyway.

*What the engine wants* (measured). An index on a view that is not schema
bound is refused (1939), the first must be unique and clustered (1940), a
non-deterministic function in the view (`GETDATE()`) is refused at the index
(1949), and a view created under `QUOTED_IDENTIFIER OFF` is refused (1935),
which pull already inventories as unmanaged. Validation refuses what it can
know offline: an index without `schemabinding`, no or a missing `clustered:`,
a clustered index that is not unique or has `INCLUDE`, a filter, an
expression key. Determinism is the engine's to judge, as is the body.

*What pull keeps unmanaged.* A view with an index the model cannot hold (a
disabled one, `IGNORE_DUP_KEY`, a partition scheme, a filter, another kind)
is inventoried whole, naming the index. Managing the view without it would
drop it at the next restatement.

*Session options.* A write to a table under an indexed view needs
`ANSI_NULLS`, `ANSI_PADDING`, `ANSI_WARNINGS`, `ARITHABORT`,
`CONCAT_NULL_YIELDS_NULL` and `QUOTED_IDENTIFIER` on and `NUMERIC_ROUNDABORT`
off (1934 otherwise). The live test writes a row through the connection pbps
uses and it succeeds, so nothing is set per connection.

The same bump (plan 54, state 33, schema set 62) covers them: an older build
would not read the keys and would restate the view unindexed.

Pinned by `an_indexed_view_restates_its_indexes_after_every_create_and_alter`
(`crates/pbps-mssql/src/emit.rs`); `an_indexed_view_is_managed_with_its_indexes`
and `a_view_with_an_index_the_model_cannot_hold_is_inventoried`
(`crates/pbps-mssql/src/introspect.rs`);
`an_indexed_view_is_validated_against_what_the_engine_demands`
(`crates/pbps-mssql/src/validate.rs`);
`a_views_indexes_are_compared_and_survive_a_rebuild`
(`crates/pbps-mssql/tests/engine_effects.rs`);
`a_view_declares_indexes_and_only_a_view_may` (`crates/pbps-load/src/lib.rs`);
`an_indexed_views_indexes_survive_formatting` (`crates/pbps-load/src/fmt.rs`);
and the live `an_indexed_view_round_trips_and_is_restated_with_its_indexes`
(`crates/pbps-cli/tests/flow.rs`).

<a id="dec-2469-1"></a>

**DEC-2469.1. Object dependency references share one declaration registry, while legacy module annotations remain the only wire contract.** PR A of #2469. A reference has a typed root and selector, using existing names, ModuleId, PartKey and recorded UIDs. Both endpoints use that same type. The closed prefix codec retains bare ModuleId meaning and offers `object::{json}` when shorthand cannot round-trip. An explicit module prefix consumes its entire remainder; typed spellings that collide with a legacy module are refused by declaration-aware parsing. The legacy loader deliberately retains its ModuleId grammar until every new owner has an executable route. (C3b made `object_deps` the wire for the plan and the state: DEC-2469.7.)

The registry enumerates declared objects and facets, never SQL tokens, in one index. Dialect normalization precedes uniqueness, owner duplication and SCC validation. Binding delegates to the existing Owners/PlanNames spelling boundary: baseline and final references use their own identities, and inherited columns use their parent's recorded column anchor beside the child's table anchor. No UID is fabricated for a missing object or a name-keyed part. Missing, ambiguous and out-of-database providers are refusals, not absent edges.

The coordinator moved `object_deps` persistence and version-aware migration to the first PR that persists a non-module edge. PR A therefore keeps ModuleDeps as the only plan/state authority, converts legacy annotations through the general in-memory model and writes them back losslessly. IDs, plan/state versions and published schemas do not change. Typed parsing/validation is not authorization to accept new YAML or alter ordering; those belong to later PRs of this issue.


<a id="dec-2469-2"></a>

**DEC-2469.2. Inherited object references use the root column identity at every partition depth.** (#2469, #2507.) Column declarations and their recorded UIDs belong to the root table, while each descendant supplies its own table UID. The registry and serial grant resolution share the bounded ancestor traversal already required by DEC-2202.1; a missing ancestor or cycle supplies no column ownership facts. An intermediate partition's empty `columns` is not an empty effective shape.

Every level's `PartitionColumn` overrides contribute default and NOT NULL facets under DEC-1578.1: absent defaults and false NOT NULL flags inherit, and overrides cannot create a column absent from the root. The registry records facet presence, not expression values. Binding pairs the descendant's table UID with the root's column UID through the existing baseline/final Owners boundary. This changes neither partition deployment validation nor the YAML or persisted formats.

Pinned by the multi-level validation, binding, invalid-ancestry and absent-column tests in `crates/pbps-model/src/object_ref/tests/partitions.rs`, and the existing multi-level serial grant tests in `crates/pbps-model/src/role.rs`.

<a id="dec-2469-3"></a>

**DEC-2469.3. Explicit object annotations project hard boundaries through the existing settlements; only uncertain inference yields.** (#2469, PR B.) Baseline and final annotations bind separately through PR A's declaration registry and recorded identities. One kind-independent index projects provider installation before owner installation and owner removal before provider removal. Standing objects create no artificial operation; a removed provider cannot masquerade as standing. Legacy module adapters enumerate this same index, replacing their independent edge constructors and PostgreSQL's special scratch loop.

An annotation has its own hard source and structural reason. It never enters the old declared-module cycle fallback. Approved design §8.3 permits only text-derived or conservative inference to yield as Guess when the extended contract is present. Typed, effect, catalog, execution and binding facts remain hard. Without extended annotations the existing inference policy and serialized plan bytes remain unchanged.

Approved design §8.4 asks the dialect for an existing legal creation decomposition before projecting a demanded surface. It reuses the existing typed scratch recipe without adding engine facets, SQL, trial execution or placement. Actual operation payloads determine exposed surfaces: a bare table does not advertise a default extracted into a later operation. Where no decomposition exists, the indivisible group boundary applies; an owner requiring its own contained surface first is a named internal cycle. Unrepresented recursive engine boundaries are refused by name pending PR C rather than guessed.

The transient contract travels beside draft planning state, preserving logical source spellings across permutations. Each existing settlement and the generic verifier project it onto current operation identities. Scratch uses the same hard projection, including paths through skipped logical vertices, and its existing inference fallback. This introduces no pass, rank, tie-break, YAML, persisted field or format bump; legacy ModuleDeps remains the wire contract until the first PR that persists a non-module annotation.

Pinned by `order::annotations::tests` and its continuation tests, the explicit-cycle benchmark, and `annotations2469::module_to_object_annotations_drive_installs_and_removals` on PostgreSQL 16/18 and SQL Server.

<a id="dec-2455-1"></a>

**DEC-2455.1. SQL Server routine drops release ordinary DEFAULT holders through
module-dependent facts and the existing weave.** A schema-bound input change
requires DROP/CREATE even though ordinary module edits use CREATE OR ALTER
(DEC-2329.2). Measured on 17.0.4075.5, a DEFAULT's constraint object has a
schema-bound `sys.sql_expression_dependencies` edge to its function and blocks
DROP FUNCTION with 3729. Capture resolves that edge to its owning table and
column, behind the existing visibility proof; denied or unreadable evidence
refuses, rather than becoming an empty set. Only actual function drops enter
this SQL Server read, not in-place edits.

The shared DEC-1958.2 weave adds or reuses ordinary AlterColumnDefault teardown
and restoration operations, with its existing catalog edges and risks. After
normalization invalidates positional proof, SQL Server re-derives those same
weave edges for its final settlement. The existing effect-graph dependent
closure carries consumers with each restoration: an insert using an omitted
column's default or an update setting DEFAULT requires its final holder,
whereas an explicit value has no such requirement. Keeping just the catalog
edges would leave those writes in the release gap and could record NULL.
Apply re-reads those same facts and checks the saved order; it adds no runtime DDL.
When the caller column is also retyped, ReleaseGap(Default) (DEC-1896.1) keeps
it between the pair. Decision 461's DEFAULT-preserving batch finds no DEFAULT
there, so it performs no duplicate release or restoration. Without a routine
drop, the ordinary retype keeps that batch and gains no extra typed changes.
Computed callers (#1421) and general DEFAULT-rebuild classification (#1896)
remain separate work; no consumer verdict or wire format changes here.

<a id="dec-2469-4"></a>

**DEC-2469.4. Demanded portable creation facets reuse engine recipes and final hard order.** (#2469, C1.) Typed in-memory annotations may select a table, ordinary column, default, NOT NULL, generation, primary key, unique, foreign key, check or table index boundary. Dialects refine the existing creation recipe, and the portable extraction layer emits existing Changes. Origins, risk classification and immutable lowering remain authoritative. Neither a new ordering pass nor a sort rank is introduced. Empty demand follows the previous recipe byte for byte.

The engine supplies transient required-inline CREATE groups for the options and table kind it validates. The common recipe closes those groups over the existing source-local typed dependencies and the same may-read column-input query used by extraction and ordering. SQL Server retains its first ordinary physical column, PERIOD columns and their NOT NULL, and a versioned table's primary key and its NOT NULL columns; PostgreSQL retains locally declared partition-key columns. Identity and NOT NULL belong to the same column installation on both engines, so selecting identity NOT NULL moves the whole column when ADD is legal. After the engine's existing planned-call extraction, an independent prefix key, check or index stays inline unless actually demanded or reading an extracted column. A required group can depend on providers installed before CREATE; only an actual hard cycle is refused, with the engine requirement named. Diagnostics carry this transient context through existing settlements and do not alter edges, ranks or persisted data. Ordinary creation and scratch retain their distinct expression-extraction policies.

The first demanded ordinary column moves its entire suffix, including following computed columns, to preserve ordinal positions. Constraints depending on that suffix follow it; a primary key follows extracted NOT NULL. Other tightening blockers use the dialect's existing `nullability_dependents` and the same local column-blocker matcher as engine effects: SQL Server covering keys, INCLUDE/filter indexes and UNIQUE follow extracted NOT NULL, while PostgreSQL retains its existing shape. Required-inline blockers close over that same prerequisite and preserve named conflict refusal. A standing ADD COLUMN and its default remain one group because the statement can populate existing rows. Identity and NOT NULL stay together, and SQL Server retains its first physical column because a zero-column CREATE TABLE is illegal. Extracted NOT NULL shares an empty new root table's creation risk only before its first write; standing and post-write nullability retain the NotNull gate, and this grants no exemption to another generation installation. Moving-partition creation remains indivisible. An annotation within a legal indivisible group produces a named internal cycle rather than changing data or inventing an engine operation.

Generation demand participates in the existing complete-shape decision, including explicitly annotated provider paths. Hard column requirements traverse the typed goal graph even when module text names no table. Provider-only column/generation facets may remain in the legal prefix; the existing PostgreSQL suffix calculation decides which required columns need a placeholder. PostgreSQL placeholders expose column existence, not the final generation; the later SET EXPRESSION exposes that facet. A complete-shape requirement on PostgreSQL 16 is a named SET EXPRESSION capability refusal. SQL Server uses its existing ADD computed-column recipe. The shared annotation identity wrapper delegates to a creation hook so inherited-column identities stay centralized.

The library's atomic `schedule::diff_annotated` entry compares declarations, validates annotations and completes canonical scheduling before reconsidering the differ's computed-function class-order refusal. No deferred intermediate plan escapes. Every relevant installation must have an actual forward hard edge to the computed-column installer; drops, standing columns and missing edges retain refusal. Connected SQL Server planning additionally requires successful catalog-collation comparison, a unique function identity, its final installation before the owner, and no possible method receiver. This refines a class-order premise, not catalog dependency or binding facts.

PostgreSQL scratch creation consumes the same facets and hard projection. Skipped logical vertices retain reachability but prove no principal exists. PostgreSQL external roles have a fixed setup boundary: a newly declared role has no installation operation to move after another facet, and this is refused explicitly. A baseline role supplies availability, and native SET ROLE admission still verifies the actual principal before compilation. Domain facets and view-index owners remain separate design seams. C1 changes no YAML, recorded field, format number or published schema.

Pinned by the `creation2469` canonical, scratch and native fixtures and the computed-order annotation and connected-collation tests.

<a id="dec-2469-5"></a>

**DEC-2469.5. Demanded domain creation facets retain the type identity and replay the existing domain delta.** (#2469, C2.) PostgreSQL's shared creation hook may replace a selected `CreateType` with a bare domain and existing `AlterDomain` halves for its DEFAULT, each CHECK and NOT NULL. Selection needs no lexical match. The existing routine scan also removes planned callees from that selected prefix. Unselected creations retain the previous payload, SQL and proof. All pieces retain the type UID and logical origin; intermediate ownership uses the same name history as tables and roles, with unknown, vacant and unreadable outcomes kept distinct. SQL Server has no domains; its alias-type behavior and capability refusals are unchanged.

A bare domain is enough for a routine naming its type. Empty scalar columns need that availability, not every later facet; row evaluation and array layout retain the domain prerequisites the engine actually requires. Domain-on-domain creation copies the base domain's current default, so it waits for that default, while ordinary scalar columns use the current domain default when rows arrive. These constraints reuse C1's first-write evidence and the existing typed base chain. Routine calls keep the existing hard ordinary and trial-based PostgreSQL scratch policy. No boundary shape establishes module continuity: the existing ModuleEdits evidence remains authoritative.

Independent domain facets may execute in another order than their recipe snapshots. `DomainDelta::apply_to` applies only the existing half to the definition currently installed; authored records, PostgreSQL statement evidence and saved-plan admission use that replay. Final declared type pins still certify the complete definition after wire round-trip, where diagnostic provenance is absent. Standing domain changes retain their existing before-anchor admission rules. Intrinsic constraint/nullability risks and the single-logical-change staged gate remain in force; engine staged lowering does not authorize a multi-change staged artifact. The built-in-only type-code vetting policy is unchanged, including its refusal of the acceptance example's user-function CHECK. Native tests measure that SQL order separately and assert the policy refusal explicitly.

This adds no persisted field, format number, published schema or YAML route. C3 remains the first format-changing seam. Pinned by `domain2469` canonical, saved-plan and native tests and `type_boundaries2469` ownership tests, including empty-demand byte equality, multiple reordered facets, copied defaults, value/array prerequisites, missing facets, aliases and baseline removal.

<a id="dec-2469-6"></a>

**DEC-2469.6. Production carries declared and recorded annotations apart, and only extended input builds the contract.** (#2469, C3a.) `Hints` and `Declarations` carry `Annotations`: the declared set is the goal side and the set the state recorded is the before side, because the registry binds each against its own schema and a merged set cannot validate as the before schema (a declared provider the baseline never held is an unknown target there). The module-only view the ordering passes read, which is today's merge of every declared edge with the recorded edges of a module no longer declared, is derived in one place (`Annotations::modules`) from the two sets; the passes keep `&ModuleDeps`. The differ builds the transient `Contract` only when a reference is not module to module, since the contract needs the identity of every table of both states and an offline module-only plan may hold none; module-only input keeps the legacy adapters and the same bytes. The one entry that took typed annotations only for tests is retired: the differ attaches the contract and defers the SQL Server computed-call class-order refusal, and `schedule` judges it against the settled hard edges. At C3a the saved plan and the state still wrote `module_deps` through `Annotations::wire`, which refused a reference it could not write by naming it; C3b replaced that wire with `object_deps` (DEC-2469.7). Validation keeps the module renderers for module-only findings and maps registry findings about other references onto the same two codes. Dialect normalization of non-module references is not wired here: no input can carry one before the YAML contract exists. Pinned by `module_deps_wire` (order and bytes of a module-only plan), the `production` tests of the annotation projector, and the `Annotations` tests in the registry.

<a id="dec-2469-7"></a>

**DEC-2469.7. The saved plan and the state persist the declared annotations as `object_deps`, and an older state row converts on read.** (#2469, C3b.) Both formats replace the module-only `module_deps` with `object_deps`, a flat list of `{owner, target}` pairs. Each reference is the structured JSON that `ObjectRef` already derives, so the format fingerprint sees its shape. A pair has one spelling: the list is sorted by the derived order of the pair and holds no repeat, and a reader refuses a list that is unsorted or repeats an edge, naming the edge, rather than sorting it, because the plan checksum hashes this list and two spellings of one set would be two plans. The order follows the variant order of `Root`, so reordering those variants is a format change, pinned by a test. A reference is never an object key. An owner with no targets is not written: the loader never declares one and the ordering passes read an empty set as none. The state always writes the field, an empty list included, and a current row without it is refused by name: absent, empty and unreadable are three results, and a field that was lost must not read as "no edges". The plan differs on purpose (the maintainer chose this on 2026-11-12): it omits an empty list and reads an absent field as empty, like its other collections, so `"object_deps": []` and no field are one plan with one checksum; an unsorted, repeated or unreadable list is still refused naming the pair. The recorded side of the next plan is not stored; it is the previous state row's list, put there by `Annotations::record`. Only structure is checked on read. Whether an endpoint exists, or an edge closes a cycle, needs a schema and is asked where one is in hand (`Annotations::extended_problems`, the writers), so no historical row is refused for an endpoint that has since gone. `Annotations::wire` refuses only a duplicate owner, which has no wire form; the module-to-module refusal and `ObjectDeps::to_legacy` are removed. A plan is never migrated: an older plan is refused by its version under the exact-version admission, and a current plan that still carries `module_deps` fails the strict parse. A state row older than `OBJECT_DEPS_VERSION`, a constant of its own so that a later bump by another change does not move the cut, converts its `module_deps` explicitly and totally: each pair becomes a module-to-module edge with no schema lookup and no filtering, so the recorded edge of a removed module still orders its drop. An older row that already holds `object_deps`, or holds both fields, was written by no build and is refused; a current row with `module_deps` is refused as an unknown field. So a row that copies a state it read is written under the current version, never under the version it was read with: the failed-apply row copies the newest state, and under an older version it would be exactly the row that is refused, on every later read. The older row is rewritten through a generic JSON value, which keeps the last of two members with one name, so its text is read once first and an object that names a member twice is refused in the typed readers' words (`duplicate field`). That is one rule for the whole row and knows no field; it is stricter than the typed readers only for a repeated key of a map, which no build writes. The staged checkpoint takes the recorded edges of a module whose drop is pending and the plan's edges of every other owner, and keeps an edge only when the registry declares both endpoints in the checkpoint's schema, so an old edge is not copied onto a replacement that reuses a name. `state export` writes module `depends_on:` only and refuses by name a row that holds another kind of edge. The legacy `module_deps` read path goes away with `OLDEST_READABLE_VERSION` at the first release (#1159). Formats: plan 78 and state 47 (plans 73, 76 and 77 and state 46 belong to other changes; plans 74 and 75 and states 44 and 45 were reserved and never used); no schema-set change, since neither format appears in a published document. Pinned by the `Annotations` and `ObjectEdges` tests in the registry, `state::tests` for the conversion and its refusals, `plan::tests` for the bytes and the checksum, `module_deps_wire` (order and bytes of a module-only plan), `saved_plan_version` (an older plan is refused by version), the checkpoint filter tests in `deploy::limitations`, and `deploy::data_work_failure_tests` for the failed-apply row.

Superseded by DEC-3406.1 (#3406): an older state row is refused by its number, not converted; `ObjectEdges::from_legacy` and `OBJECT_DEPS_VERSION` are gone.

<a id="dec-2469-8"></a>

**DEC-2469.8. `depends_on:` is one key on every root that has an address, read by one converter, and the published schema set takes 117.** (#2469, PR D.) A table, a module (view, procedure, function, trigger), a role, an enum and a domain take `depends_on:`, in one of two shapes: a list of references the declaration itself follows, or a map from an owner reference to such a list, for a part the file declares (`"default::app.t.x": [module::app.f()]`). One DTO type (`DependsOnDto`) serves all five roots; it is written by hand because `serde-saphyr` does not keep a `Spanned` item inside a derived untagged enum, and a hand-written visitor over a sequence or a map does, so an error on an item points at it (the map keys carry no span, as `grants:` keys carry none). One converter (`convert_depends_on`) turns it into a `Written` value, the edges and the spelling of each reference, and knows no kind: the caller passes the root the list form names. One accessor (`LoadedFile::depends_on`) reads it, so the merge and the baseline reader cannot differ; an extension, a text-search object, a standalone sequence and a dependency file have no address (`contract::containing` refuses them) and their DTOs have no such field, so serde's "unknown field" stays the refusal for them. The loaded value of a file is sorted by owner, and two files that say the same are equal whatever the spelling (`Written` compares its edges only). The grammar is lexical first and declaration-aware after: the loader parses with the closed codec (`ObjectRef::from_str`), and once the project is whole `declare_annotations` asks `Registry::parse` of each spelling the file wrote, so a typed spelling that also names a declared module, or a declared cross-database dependency, is refused there, never reinterpreted. This lifts the clause of DEC-2469.1 that the legacy loader keeps its `ModuleId` grammar. A bare name is still a module, and `table::app.base`, which was a module in the schema `table::app`, is now the table; a spelling with `::` and a prefix that is not in the closed list (`x::y.base`) is refused as an unknown prefix, and its remedy is `module::x::y.base` (the maintainer confirmed this on 2026-11-14). An owner key must be declared by the file that names it: `Registry::declaration` names the declaration, and the source index, which already maps a partition to its parent's file, says which file holds it, so a table, a partition, a domain part and a view's index need no rule of their own. An owner no declaration holds is not refused at the merge; validation names it with the code every unknown reference has. These problems carry no span, since the file text is gone by the merge, and are `load.yaml` errors like a duplicate declaration. `exclusion::` joins the closed prefix list and the registry registers `Table.exclude`; its persisted form is the structured JSON and does not change. `sequence::` is accepted as a target and as an owner key: a serial column's sequence is created with its table, so the annotation holds the whole CREATE TABLE group (decision 8.4 = A, and `Demand::of` ignores `Selector::Sequence` by design). A view's index likewise holds the whole view. A policy and row-level security are installed after every module, so an annotation on them as an owner changes nothing and one asking a module to follow them is refused by the generic verifier, naming both legs; a role has no creating step on PostgreSQL, so an edge to or from one is refused there with the engine's own reason (`a fixed external setup boundary has no installation operation`), while on SQL Server the role is a step and orders. `annotation_findings` takes the dialect: on an engine other than PostgreSQL a reference made of `type`, `sequence`, `policy`, `row_security` or `exclusion` (one list, `POSTGRES_ONLY_REFERENCE_WORDS`) is refused by `validate` with a capability reason, and the edge is then not judged again as an unknown target; `row_security::` is registered for every table on both engines, so only this list stops it on SQL Server. `plan` itself keeps its generic refusal, since it does not run the declaration checks. `pbps fmt` writes the bare spelling of a whole module where it still reads back as the same reference (so a module list written before the prefixes keeps its bytes) and the prefixed shorthand otherwise, in the order of the reference type, which is the order of the saved plan; the list form is written when the root's own edges are the only ones, else the whole key is a map with the root's edges under its own reference. `plan --since` and every baseline read take the annotations of every kind of file from the one accessor. `state export` writes every kind of edge, each in the file of its owner, and refuses by name an edge whose owner no declaration holds; this lifts the sentence of DEC-2469.7 that it writes module edges only, and the refusal `state.export-annotation-not-writable` and its test are gone. The renderers take the file's edges, already spelled (`SpelledDeps`), as one more argument (`render_partitioned`, `render_role`, `render_type_with_value_renames`), and `render_module` takes them where it took a set of modules; the wrappers that already existed pass none, so no layer was added. Formats: schema set 117, with the complete archive; plan 78 and state 47 do not move. Pinned by `depends_on_takes_a_list_or_an_owner_map_on_every_declaration_root`, `an_owner_key_must_be_declared_in_the_same_file`, `a_typed_spelling_naming_a_declared_module_is_refused_as_ambiguous`, `a_depends_on_error_points_at_the_item` and `fmt_keeps_depends_on_on_every_root_kind_and_is_idempotent` in `pbps-load`; `exclusion_shorthand_round_trips_and_the_registry_declares_it` in `pbps-model`; `each_typed_prefix_orders_its_part_in_a_plan_from_yaml` (every prefix, both engines, each against the same project without the annotation), `a_baseline_revisions_typed_annotation_orders_the_removal_of_what_it_names`, `validate_names_each_typed_dependency_problem_from_yaml`, `a_routine_target_is_spelled_as_the_dialect_spells_it` and `a_prefix_that_only_postgresql_has_is_refused_on_sql_server_for_that_reason` in `depends_on_yaml`; `state_history_export_writes_every_kind_of_edge_and_the_tree_loads_back_to_it`; `depends_on_schema_and_loader_agree_on_every_root_and_shape` for the schema; and the live cases of `support/depends_on2469.rs` for the sequence, the policy, the exclusion and the view index. `plan --since <rev>` asks the same question of the older revision's spellings (`pbps_load::refused_spellings`, one function for both readers): a spelling that revision's own declarations refuse is the baseline's own defect, reported like a file that does not parse, because an ambiguous `table::app.t` recorded as parsed would order a removal against the wrong object. The same-file rule is not asked of a baseline: it says where an annotation is written, never what it means. Pinned by `a_baseline_revision_with_an_ambiguous_typed_spelling_is_refused`. The writers hold the same rule from the other side: every reader goes through `Registry::parse` and every writer through `Registry::spell`, which `Registry::render` also uses, so a reference is written as the shortest spelling that `parse` reads back as the same reference against the modules the project declares, and as the structured escape otherwise. A whole module is tried bare first, which is what keeps an older list byte for byte. `spell` does not ask whether the schema declares the reference, because an undeclared target is validation's to name and must still be written; `render` adds that check. `pbps fmt` (from the staged files of the project: the names it already judges a `renamed_from` against and every module, which is all that `Registry::parse` asks of the schema for a reference with no external assumptions; partitions are left out of that set because `RenameSource::of` reads it), `partitions extend`, `pull`, `adopt` and `state export` (from the schema they write) each build one registry of the project they write and spell every edge through it (`SpelledDeps::new`); a writer that spelled a shorthand with no project had written `table::app.t` where a view `t` in a schema `table::app` made it ambiguous, a file its own reader refused. Pinned by `fmt_spells_a_reference_the_way_the_project_reads_it_back`, `spell_is_what_parse_reads_back_and_render_adds_only_the_declaration_check` and `state_history_export_spells_an_edge_the_way_the_loader_reads_it_back`.

<a id="dec-2950-3"></a>

**DEC-2950.3. SQLite names, views and refusals are judged against the engine in both directions, and the text SQLite reads is scanned with its own lexis (#2950).** The dialect (`crates/pbps-sqlite`: `ident`, `lexis`, `names`, `validate`, `dialect`) answers the pure side of the engine. Each rule that says "SQLite takes this" or "SQLite does not take this" is run on the bundled SQLite 3.54.1 over a corpus, so the engine accepts a spelling if and only if the function does; valid SQLite refused on purpose is a named gap with a test that pins it. This entry sits beside the scanner decisions because the scanner is where SQLite differs most.

- **Names compare by ASCII case only.** `A` and `a` are one name, but non-ASCII letters never fold: `é`/`É`, `ß`/`SS`, `Σ`/`σ`/`ς`, full-width letters, the Kelvin sign and `k`, a composed and a decomposed `à` are all different names (measured). `fold_ident` is ASCII lower case; the case of a name is kept as written. Tables, views and indexes share one namespace for the whole database, across tables; triggers have their own; columns are per table; **constraint names are unique nowhere** (two checks, or a key and a unique constraint, may share one), so no constraint name is checked and `constraints_share_namespace_with_tables` is `false`. A table, view, index or trigger name starting `sqlite_` is refused in any case, quoted or not; a column may carry it.
- **A name that differs only in case is refused by a free function,** `names::check_collisions`, because the shared checks compare names exactly and the trait's one switch, `compares_names_exactly`, can say "exact" or "unknown", neither of which is SQLite's rule, which is known offline. Whoever wires the engine calls it beside the shared ones. The columns of one table are checked in `validate_table`.
- **`quote_ident` writes `"name"` with `"` doubled** and refuses a NUL (SQLite ends the statement there) and the empty name (SQLite takes it; a plan cannot show it). The lexicon says what the engine reads: `"`, `` ` `` and `[` quote a name (brackets do not double their closer), `x'..'` is a blob and `E'..'`, `N'..'`, `B'..'`, `U&'..'` are a name then a string, `$$` is a parameter, and a backslash escapes nothing. Only `A` to `Z` fold; a character continues a bare name when it is an ASCII letter or digit, `_`, `$`, or not ASCII.
- **The shared scanner is wrong for SQLite in two ways the `Lexicon` cannot say.** Block comments do not nest (`SELECT 1 /* a /* b */ c */` is a syntax error, and a `;` after `/* /* */` is a second statement), and the only white space is space, tab, line feed, form feed and carriage return (a vertical tab, a no-break space and an em space are not). `lexis` reads text the way SQLite does, `Dialect::code_only` is overridden with it, and a view body, a check expression, an index filter and a default are all checked with it, so a statement cannot hide behind a comment the shared scanner would nest. `normalize_definition` and the name scans (`may_name`) stay on the shared scanner: a named gap for route steps 4 to 6 of #2798, which the trait would have to widen to close.
- **A default is exactly one form,** because SQLite takes `DEFAULT 5 NOT NULL`, `DEFAULT 5, b int` and `DEFAULT 'a' COLLATE nocase` as the default and then a constraint, a column or a collation: a signed number, a complete string, a blob, `NULL`, `TRUE`, `FALSE`, `CURRENT_TIME`, `CURRENT_DATE`, `CURRENT_TIMESTAMP`, or an expression in parentheses whose parentheses close. Refused though valid: a bare word or a quoted name (read as the string it spells), a signed string or `NULL`, anything after the form.
- **A view is one statement starting `SELECT`, `WITH` or `VALUES`,** in `main`, with no options. A `;` followed by more code is refused, since SQLite runs it. Nothing parses SQL: a body that starts right but is not a whole query is left to the engine, which refuses it when the plan runs in its transaction.
- **A table is `main.<name>` and nothing else**: any other schema is refused as unsupported, and no model change was made. The model has no table flag for STRICT, WITHOUT ROWID or AUTOINCREMENT, so they cannot be declared.
- **Three words for a refusal.** `Unsupported`: SQLite has no such thing (roles and grants, identity and sequence columns, partitions, row security, filegroups, clustered keys, storage parameters, included columns, index methods, operator classes, system versioning, exclusion constraints, procedures, functions, a schema other than `main`), each shown to be refused by the engine. `NotBuilt`: valid SQLite that version 0 does not build (generated and computed columns, column and index collation, expression indexes, triggers, declared rows). `Invalid`: the declaration uses a feature wrongly (a missing column, a name starting `sqlite_`, a ledger name in any case, an unequal foreign key, a bad expression).
- **An expression is checked for structure, not meaning.** A check, an index
  filter and a default in parentheses must be one expression: closed, with no
  `;`, no empty group and no subquery (SQLite has none in these places, and
  `SELECT` is reserved, so the bare word is always one). Nothing here parses
  SQL, so what an expression means is the engine's to refuse at apply, inside
  the plan's transaction: a default that names a column, a filter that calls a
  function that is not deterministic, a name that does not exist. The other
  engines' dialects stop at the same line. A test pins three such rows as
  taken here and refused by the engine.
- **A foreign key must reference a key of its parent.** SQLite creates a child
  whose parent columns are neither the parent's primary key nor held unique
  together, and then refuses every write to it (`foreign key mismatch`), so
  neither `CREATE` nor apply says anything. The schema-aware hook
  (`validate_table_in_schema`) refuses the declaration. The columns' order is
  free, and a unique index over part of the rows does not count, both as the
  engine has it.
- **Valid SQLite refused on purpose, each pinned:** the empty name; a key, constraint or index naming a column twice or in another case; the empty type and a comment in a type's parentheses (DEC-2950.2); the forms of a default listed above; a second statement in a view; `MAIN` for `main`.
- **The version floor is a value** on `Sqlite`: `Sqlite::with_floor`, `floor` and `at_least`. The project field belongs to the wiring, because adding a field to `pbps.yml` or a dialect name to its schema changes a versioned format and the selection in `pbps-cli`.
- **`manages_roles` is overridden to `false`:** its trait default is `true`, which would claim SQLite's nonexistent roles are the tool's.

Rejected:
- **Folding names to lower case when loading.** It loses the author's spelling and disagrees with what `pull` reads back.
- **Letting the engine refuse a case collision at apply.** It fails late, in the middle of a plan, though atomically.
- **Reading SQLite text with the shared scanner.** It nests comments, so a statement can hide from it.

Pinned by tests that run each rule on the engine in both directions: the quoting round trip over every ASCII punctuation character, the fold and collision pairs for every kind of object, the reserved prefix for tables, views, indexes and triggers, the identifier and white-space characters, the default and view tables, the table of what SQLite lacks, the table of what is not built, and the smuggled-statement corpus.

<a id="dec-2950-5"></a>

**DEC-2950.5. SQLite's `DROP COLUMN` is ordered by what the engine refuses beside it, and the last column is left to the engine for now (#2950).** The in-place `ALTER` forms of the second part of the emitter (`DROP COLUMN`, `SET` and `DROP NOT NULL`, `ADD` and `DROP CONSTRAINT` of a check, `DROP CONSTRAINT` of a foreign key, a table renamed to its own name in another ASCII case) each have a statement the engine can refuse. This entry says which refusal is prevented by the order, which is answered by name before apply, and the one that is not prevented. All measured on 3.54.1 (`DROP COLUMN` over 36 cases).

- **Prevented by the order.** `DROP COLUMN` is refused for a column in an index (key, expression or partial-index predicate), a primary key or unique constraint, a table check or a table-level foreign key naming it, a foreign key of another table that references it, a view that reads it, a trigger and a generated column. The shared effects already require the structural dependents (keys, indexes, foreign keys) gone first, and `text_dependents` the checks and filtered indexes that may name the column. The text is read by `Sqlite`'s own `may_name`, which uses `lexis` (the shared scanner nests block comments, so it would miss a name after `/* /* */`). A view that reads the column is dropped before the drop and created again after it (`schema_bound_teardown`, the hook SQL Server's schema binding uses; a view reading a view goes with it).
- **Also the order's: an invalid view blocks every rename and `DROP COLUMN` on any table.** Measured: while any view names a table or column that is gone, `DROP COLUMN`, `RENAME COLUMN` and `RENAME TO` fail, whichever table they touch; the other forms and `ADD COLUMN` do not. A view that reads a dropped table, a dropped view or a dropped column is therefore torn down around the change, not only the view of the dropped column. The scan over-approximates (a double-quoted word SQLite falls back to a string counts as a name): a false yes tears a view down that needed none.
- **Answered by name before apply.** The keys and unique constraints SQLite cannot drop or add in place (`ADD CONSTRAINT UNIQUE` is a syntax error, `DROP CONSTRAINT` of one is "may not be dropped") are the rebuild's, so a plan that drops a key column is refused where the key's change is emitted. A form below the floor under the form gate is the rebuild's, and `DROP CONSTRAINT` of an unnamed constraint writes no statement (the empty name is not one the quoting function takes).
- **The engine's, inside the plan's transaction.** `SET NOT NULL` on a table holding a NULL ("constraint failed", table unchanged; the shared `NotNull` risk class already puts it in front of a reviewer), `ADD CONSTRAINT CHECK` that a row violates, that names a missing column or whose name any constraint of the table already holds (any kind, any ASCII case), `DROP CONSTRAINT` of a name the file does not hold, and **dropping the only column of a table**. The last is the one `DROP COLUMN` refusal that reaches the engine: a plan that replaces every column of a table is ordered drop before add, and a dialect cannot change that (an effect that requires the added column first only fails the order audit; the emitter is given the column and not the baseline's others; validation sees the declared table). The shared ordering rule is #2963; until it lands the apply fails atomically and a rehearsal of the plan on an in-memory database (decided for `plan` in items 6 and 7 of #2950) catches it before a plan is written. The effect that required the column was removed, not left to panic the audit.
- **A constraint is found by its name, so a table's constraint names are distinct.** `DROP CONSTRAINT` compares ASCII case folded, reads a quoted name with a doubled quote, finds a column-level `CONSTRAINT k` as a table-level one, and drops the *first* constraint of that name whatever its kind, while `ADD CONSTRAINT` refuses a name any constraint holds. `validate::table` calls the shared `Table::constraint_name_conflicts` (exact repeats, as PostgreSQL and SQL Server do) and adds only the ASCII case folding SQLite needs; a declaration with two constraints named alike is refused on purpose, though SQLite takes the `CREATE TABLE`.
- **A case-only table rename is two statements** through `__pbps_rename_<uid>`: SQLite reads `t` and `T` as one name and refuses the direct rename. The name is the table's own, and no declared table, view or index may start with `__pbps_rename_` (refused by validation, in any ASCII case), so nothing this tool manages can hold it; each statement records its rename so the plan sees the name that is in neither side (`intermediate_tables`). If an object the declarations do not know of holds the name, the first statement is refused and nothing changes; a failure between the statements is rolled back with the plan's transaction, so the name is never left behind.

Rejected:
- **An `engine_effects` requirement that the added column exist before the last drop.** The effects verify an order and do not move a statement; it failed the audit in test and debug builds and ordered nothing.
- **Refusing every `DROP COLUMN` beside an `ADD COLUMN` of the same table.** It refuses the plans that replace one of several columns, which work.
- **Copying the shared constraint-name check.** Called as it is, with only the case folding added.

Pinned by plans run through the differ's own route on a real SQLite for every dependent above (each compared with the declared schema built directly, and with the bare statement refused on the same baseline), the scan over a corpus of view bodies against the engine in both directions, the constraint forms and their atomic refusals, the case-only rename with each holder of the intermediate name, the form table under both gates below and at each release, and the test that replaces every column and fails atomically (catalog and rows unchanged).

<a id="dec-2469-9"></a>

**DEC-2469.9. A scratch refusal prints no `depends_on:` line, and the typed remedy of design item 6 is not built.** (#2469, part E.) The scratch trial loop tries a step again after every later success whenever its error is one of 42P01, 42883, 42704, 42703 and 3F000, or 42830 on a typed foreign key (`candidate()` in `reconstruct/trial.rs`); on PostgreSQL 16 a 42601 also parks the step for a later try. Only 42P01, 42883 and 42704 name a reference (`Diagnosis.reference`). An order-only problem inside one range therefore never becomes a refusal: the step compiles on its second attempt. A refusal is a cycle, a real engine error, or a step whose provider lies behind a data fill.

The module remedy of DEC-2465.2 needed a sole provider that is not pending. A stalled range cannot have one: the loop ends only when every pending step was last tried in the final success generation, so a provider the last diagnosis matched is still not done, and is pending. A real error is none of those codes, so it takes the non-retry path with no named reference. Behind a fill the line was withheld on purpose. So no real run could print it, and it is removed: the `fix: add to <file>` block of the creation failure, the `dependency` field of a pending entry, and the return-path walk that only the line used. The refusal's other text keeps its bytes. The typed remedy (owner and provider as references, spelled by the registry and written by the loader's writer) was built and measured to reach the scratch order for every kind it named, then dropped for the same reason, and is not merged.

Evidence, and what it is not: the sites read (the cursor in `pbps-diff` `order/scratch/trial.rs`, the loop in `reconstruct/trial.rs`, the guards of the removed code); a model of the cursor over 72,492 runs (every oracle "a step succeeds iff its needed set is done", three hard-edge shapes), in which no pending step held a diagnosis older than the final generation and the attempt budget never ended a run early; and one live case: a test that expected a refusal for a default that names a view only by a regclass literal got a success, which the loop explains by a retry (the run did not record one; it covered the first of the two configured PostgreSQL endpoints; its log does not name the major, and the second endpoint was not reached). This is a reading, a model of the cursor and one live case; it is not a proof.

Not chosen: a note on the success side that names the edge a retried step needed. It needs a new output channel from the compile to the command, and no measurement shows that a retry costs enough to be worth one. `Trial::can_precede` stays as a property of the order (two tests read it); its doc no longer speaks of a remedy.

<a id="dec-2469-10"></a>

**DEC-2469.10. A `depends_on:` line that reverses a creation fact is a cycle, and the refusal names the line (#2469, part F).** A creation fact is a need a step states in the effect table: a table needs its types, a partition its parent, an exclusion constraint and a trigger their table. Most of them are held by the differ's sort class and rank, and are no edge in any pass, so a line that reversed one made no cycle and the line won: seven kinds wrote a plan the engine would refuse (a domain over a domain, an enum under a domain, an enum or a domain under a column, an exclusion before its table, a partition before its parent, a trigger before its table), and a debug build panicked on four of them (`shadow.rs`).

- **The rule.** When a plan carries an extended annotation, `Contract::settling` returns, beside the annotation edges, the `Because::Creates` edges of the effect graph of the plan's steps, as `Source::Effect` constraints. `Schedule::settle` merges them with the lines, so every pass that settles by the annotations meets a reversed fact as an ordinary cycle, in the existing wording. Only the `Creates` edges are taken: a rewrite, a removal or a write order is not a fact a line can contradict and may be too wide (DEC-1364.1).
- **The effect table is the one home of the facts.** The edges are read from `pbps_model::operation::effects`, an exhaustive match over `Change`, evaluated over the logical timeline `Contract::constraints` already builds, where a step's table exists before its dependents. A second list of facts, by payload name, would drift from the table and would need the same guards for a renamed or reused name. A step the effects cannot read here refuses the annotated plan, naming the step and the reason: an unreadable step is not an empty one, and its facts would vanish. The names of every step are already read by the loop of `defines` before it, and a rebuild root is expanded before any pass settles, so no plan the differ emits reaches it (the full non-live suite and 96 projects of both dialects never did).
- **Only an annotated plan computes it.** The contract is built only for an extended input (`schema_diff.rs`), so a plan with no `depends_on:` states no fact and keeps its order and bytes. The passes that read the lines for other purposes (`annotation_edges`) are unchanged and do not compute the facts.
- **A trigger needs its table.** A created trigger required nothing. It now requires the table of its `on:` (`effects.rs`), so the debug check and the new edges say it. A trigger on a view finds no table of that name and states nothing: a view is a text-derived fact, which a line may displace (decision 8.3 = A, unchanged).
- **The line is named.** `Index::project_from` keeps, for each edge, the annotations it came from, and `Schedule` keeps them by the pair the edge orders. A refused cycle appends ``line you wrote: annotation `<owner>` depends on `<provider>` `` for each annotation edge in it, spelled by the one speller of the projection error (`Contract::spell`). The existing text is a prefix. An effect edge between a pair that another edge already orders the same way is not told twice, so the eleven refusals of a table's own parts keep their bytes. A line is named from a baseline revision too, since its reverse edge orders a removal, and as that revision spelled it: the labels of the two sides are kept apart, because an identity that survives a rename carries two spellings. The settlement in `deployment.rs` describes a cycle by the steps' subjects when the plan carries an extended annotation, as it does when handovers exist; before, it printed `#n` for the members of that cycle. A plan with no extended annotation keeps that text.
- **What stays.** The text-derived facts (a view over a view, a table under the view that reads it, a function over a function) are followed on purpose. A policy that a line puts before its table is now refused by the pass that settles the lines, not by the row-security pass, so its text is the cycle text with the line, not the old two-leg text.
- **Measured.** On 44 projects (both dialects) each of the seven kinds is refused (exit 1, not 101 and not 0); the eleven own-part kinds keep their text byte for byte as a prefix, except the policy one; the four text-derived projects still plan as before; every project without the line plans as before. The non-live suite passes unchanged apart from the tests added here. `Contract::constraints` over a plan of 1,000 steps with one annotation took 33 to 37 ms without the facts and 36 to 40 ms with them, in a debug build (nothing in that plan creates what another step needs, so it measures the effects and the graph and not a long edge list).

Rejected:
- **A check after the last pass.** It judges after the fact, needs the debug check's blind spots repaired first (steps it cannot own read as `unowned` and state nothing), and writes its own wording.
- **A hand list of pairs by payload name** (`row_security::edges` style). It duplicates the effect table, is not enforced by its exhaustive match, and drifts.
- **A static reversal table at projection.** It needs the types of the declarations, which the projection does not hold, and misses a chain of two facts.

Pinned by `depends_on_yaml.rs` (one table-driven test over every kind of reference a line can name as the provider: each has a case that must be refused naming the line, or a written reason; a new kind of reference does not compile until it is placed), the unit tests of `annotations/tests/facts.rs` (the facts are edges beside the lines, a reversed trigger is a cycle naming the line, an agreeing line and a plan with no annotation keep their order, an effect edge a pair already has is not told twice), and each rule's revert witness.

<a id="dec-2993-1"></a>

**DEC-2993.1. A name an effect reads has three answers and three refusals, and an unreadable name always refuses (#2993).** `effects` reads names through one door per kind (table, column, role). It had two habits at its call sites: `?`, where one name that was not found dropped every fact of the step, and `.ok()` or `let Ok(..)`, where every failure, a broken managed name among them, read as "nothing there". Ordering reads these facts, so an error read as an empty set ordered a plan wrongly without saying so.

- **The answers.** The door returns `Result<Answer<T>, OwnerError>`. `Held` is a name held at the asked moment. `Undeclared` is `OwnerError::Unmanaged`: the project does not declare the name. `Vacant` is `OwnerError::Vacant`: a declared name nobody holds at that moment. `Names`, `Outside` and `Rebuild` stay `Err` at every site: they say the models could not read the name, which is no evidence about the plan.
- **No helper turns an `Err` into `None`.** A site matches the answer with no wildcard arm, by the role of the name. The *subject* (the table the step changes) must be held; `Undeclared` and `Vacant` return the original `OwnerError`, because a step that cannot say what it changes has no facts worth stating. A *reference* (a table, column or role the step points at) states its fact when `Held`, states nothing when `Undeclared` and keeps the step's other facts, and refuses when `Vacant`. Two adapters (`Answer::subject`, `Answer::reference`) keep that rule in one place.
- **Why an undeclared reference states nothing.** A key into a table the project does not declare, or a trigger on a view, names something no step of the plan creates, drops or renames, so there is nothing to order against. The first reading dropped the whole step (`?`); the lenient one said nothing and kept the rest. Only the second keeps the facts that are true. It also does not hide an unreadable name: that is a different error.
- **Why a vacant reference refuses.** It is a declared name that nobody holds at the moment the step runs. Written out per site, no formerly lenient table site met it in the measurement, so refusing costs no plan; the one case that means something is below.
- **The moment the name belongs to.** The partitioned parent of an index comes from the desired state (`own.partition_of.parent` of the table as the plan leaves it), so the `AddIndex` site asks with `Spelling::Final`. At the step's own moment the plan may not hold the parent yet.
- **The computed column is an explicit branch.** A SQL Server computed column has no column uid. One that was never an ordinary column is `Undeclared` as a column. One that replaces an ordinary column of the same name has that column's address history, which is `Vacant` once the ordinary column is dropped. In `requires_column` both are looked for among the table's computed parts and state `PartKey::Computed`; if there is none, `Undeclared` states nothing and `Vacant` refuses.

Measured on the whole gate (about 16,000 plans, twice, on a scratch branch that logged the answers without changing behaviour): role lookups kept every plan's order and refused no plan that is accepted today; `Undeclared` references numbered 32 distinct (`AddForeignKey` to an undeclared parent, `CreateModule` triggers on an undeclared table or on a view); asked at `Final`, the partition parent answered in all 9 steps that could not answer at the step's moment, and no rebuild's order changed; the one `Vacant` at a formerly lenient site was a computed column replacing an ordinary column of the same name, in `requires-column`; the 7 formerly lenient table sites met `Vacant` 0 times. This slice changes the sites of `Cx::table`, the lenient column and role lookups and nothing else; the Base/Final helpers and the free functions that still read `.ok()` are the next slice.

Pinned by `operation/effects/tests.rs`: for a table, a column and a role the step points at, `Held` states the fact, `Undeclared` states nothing and keeps the step's other facts, and `Vacant`, `Names`, `Outside` and `Rebuild` refuse with the original error; the subject must be held; the partition parent is asked at the desired state; the computed column under both answers, and its negatives.

<a id="dec-2993-2"></a>

**DEC-2993.2. The lookups that point at a name go through the door too, and the public ones return the error (#2993).** Slice 1 (DEC-2993.1) moved the reads of `Cx::table`, the column and role lookups. Twenty lookups still went around the door, most with `.ok()`, `let Ok(..) else` or `if let Ok(..)`, so a name the models cannot read (`Names`, `Outside`, `Rebuild`) and a declared name nobody holds (`Vacant`) read as "the project does not declare it".

- **Which lookups joined.** In `effects.rs`: `Cx::base_table`, `final_table`, `base_column`, `final_column`, `type_input`, the source and target columns of `CopyTableRows`, `renames_of`, `BaseTable::column`, `base_table_named` and the public `base_table`. In `slots.rs`: the `CreateTable` column lookup in `names`, the four lookups of `baseline_names` (table, type, column, role), and one the measurement had missed: the table of a trigger in `CreateModule` and `DropModule`, which `.ok()` turned into "no scope". No lookup of an `Owners` name in the two files turns an `Err` into "nothing" any more, except the two functions named below.
- **They are references.** Each site reads a name a scan points at, so it takes the reference reading (`Answer::reference`): `Held` gives the key, `Undeclared` gives nothing exactly as before, and `Vacant`, `Names`, `Outside` and `Rebuild` return the original `OwnerError`. The columns a `CopyTableRows` moves are the subject of that step and use `Answer::subject`, which is what the old `?` did. A type that is not managed still falls to the package that stands in its schema, and only when it is `Undeclared`. The public `base_table` needs a held name, as before, and now says so through the door. No third adapter was needed.
- **The public functions return the error.** `base_table_named`, `BaseTable::column`, `baseline_names` (the model's and the dialect's), and with them the dialect's `constraint_names` and `names`, `carried` and `verify` of `pbps_diff::order::slots`, return `Result` and not an empty answer. An empty answer is a statement: a missing key reads as "the baseline does not hold it", a missing name as "nothing holds this slot". An unreadable name is no evidence of either. Every caller passes the error on into the refusal it already has: `Result<_, String>` callers use the error's text, `Refusal` callers wrap it, `engine.rs` carries it through `anyhow`, and `judge_slots`, which exists only under `debug_assertions` and in tests (`order/shadow.rs`), reports one failing line, `slot replay: <error>`.
- **Not through the door yet: `baseline_keys` and `baseline_bindings`.** Their one caller, `Baseline::of`, is used by functions that have no refusal to return, so making them return the error is a design decision about those callers and not a change of these lookups. They still turn an unreadable name into a key missing from the set, which `Baseline::holds` reads as "the baseline does not hold it". Superseded by DEC-2993.3.
- **Measured** on a scratch branch that logged every error of the 20 lookups without changing a result, over the whole corpus (7,688 non-live tests, 908 SQL Server live tests and 1,933 PostgreSQL live tests, all passing): the 20 sites met `Unmanaged` 2,865 times (932 distinct) and `Vacant`, `Names`, `Outside` and `Rebuild` 0 times. So no plan the corpus accepts is refused, and no expected text or order of an existing test changed. The most common undeclared names are a type that belongs to a package, roles the baseline names and the project does not declare, and the columns of a rebuild's temporary table. The trigger-table lookup was not logged; the non-live suite covers it.

Rejected:
- **An empty answer with a flag.** The caller must remember to read the flag; a `Result` cannot be ignored without a visible `unwrap`.
- **A second door for the free functions.** The same `door` serves `slots.rs`; a copy would drift.

Pinned by `operation/effects/tests.rs` (the four lookups, `type_input`, `renames_of`, the columns of a copy, `BaseTable::column`, `base_table_named`, the public `base_table`, `baseline_names`, the created table's column and the trigger's table: held, undeclared and each refusal) and by `slot_tests.rs` (an unreadable baseline table reaches `carried`, `verify` and `judge_slots` with its name; an undeclared one does not), each with its revert witness.

<a id="dec-2993-3"></a>

**DEC-2993.3. Baseline keys and bindings use the reference reading (#2993).** `baseline_keys` and `baseline_bindings` read each name through `door` and `Answer::reference`. A held name supplies its key. An undeclared name supplies no fact and keeps the rest. A vacant or unreadable name returns the original `OwnerError`.

`Baseline::of` returns that error before building a baseline. A shorter inventory would make `Baseline::holds` answer that the key is absent. A stored "cannot say" would be the first exception to DEC-2993.1 and would lose the unreadable name from the refusal.

- Scoped analysis returns the error through its analysis wrappers to the caller's existing refusal. A baseline lookup can fail without an operation. `unowned` records errors paired with operation IDs.
- The captured observer returns the error to the resolver's name refusal, the scheduled deployment refusal or the CLI's error. The differ's debug observer uses its existing `names refused` line.
- The resolver's schedule returns the existing `Error::Names` refusal to the planner.
- The carried moves pass returns the owner error to the CLI's existing `anyhow` error path.
- The benchmark returns the error to the fixture assertion at each test entry point.

Pinned by the model's scripted owners, the fallible baseline constructor, and the scoped analysis, captured observation, resolver and carried-move tests.

<a id="dec-2993-4"></a>

**DEC-2993.4. A step is asked for its key only when it can use one, and the dialect's table lookups stop reading an error as "none" (#2993).** Nine release sites still called `.ok()` on a name lookup. This entry covers seven of them. They are two different things.

*Steps that were asked without need.* The catalog replay and the carried moves asked every step for its key, and only a few kinds can use it: a table drop or rename, a column change that can free the name, and a partition detach. `catalog_action` now classifies the step first and asks only those kinds. Each of them carries its uid in its payload, so its key does not come from a name lookup, and an error there is returned. The release, move and detach readings take the classified action, so there is one list of kinds. Rebuild ordering reads the selected steps' keys once and returns a key error. A surface with no key at one end binds no step; before, an absent key could match a step whose lookup had failed.

*Table references in the dialect's slots.* The parent of a prospective partition and the table of a baseline trigger use the reference reading of DEC-2993.2: a held table gives its uid, an undeclared table gives no scope, and a vacant or unreadable name returns the original error. A partition step that matches its parent carries its own uid, so its key is required.

*The table a trigger sits on.* The trigger scope and the old trigger id asked the same question twice. They now share one read, `trigger_table`. It differs from the reference reading in one answer: a vacant table name gives no table scope instead of a refusal. A trigger can sit on a view, and the table history records only tables. When a view replaces a table of the same name and the trigger is edited, both lookups meet a vacant name, and that SQL Server plan is accepted today. A refusal there would refuse a valid plan. An unreadable name still returns the original error. `trigger_table` is for a trigger's own target only. The types do not enforce this; the name, its doc comment and this entry do.

Measured in the live run before the change: 6,082 carried lookups and 72 collision lookups, all held. 274,721 replay lookups, of which 154 were undeclared: a rebuild's intermediate table on copy, analyze and partitioned-index steps. 2,506 rebuild-ordering lookups, all held. 36 prospective-parent lookups, all held. 231 and 490 trigger lookups, with 24 and 12 undeclared answers (a trigger on a view or on a table the project does not declare). No site met a vacant or unreadable name. The baseline trigger table was not in that run; offline replacement probes met only held and undeclared answers there.

Rejected:

- Changing the return type of `Operation::key` for every caller. The keys that matter come from the payload and do not fail. The lookups that failed belonged to steps that should not have been asked.
- Asking, on a vacant table name, whether a view holds it. `Owners` has no relation lookup, and a new method on it for one caller is more than this needs.
- Refusing the two history builds in `order/generated.rs` here. They are not owner lookups, and a refusal would refuse plans accepted today. That is a later slice.

Pinned by the catalog movement and collision tests in `slot_tests.rs`, the missing-surface test in `rebuild/run/tests.rs`, the four answers at each lookup and the shared trigger read in the dialect's slot tests, and the SQL Server plan in `engine_effects.rs` that edits a trigger after a view replaces its table.

<a id="dec-2993-5"></a>

**DEC-2993.5. An unreadable name history gives no empty-column exemptions and keeps both policy replacement risks (#2993).** `empty_columns` returns an empty set when history construction fails. The failure gives no proof of emptiness. `risks` skips the build when the list needs no history. If the build fails, each policy drop and standing policy create carries `Revoke` and `RowSecurity`. The unreadable history cannot rule out a replacement. A readable history still pairs replacements by table identity and policy name.

The live measurement counted 65,519 history builds in `empty_columns`. Of the 59 failures, 58 were in accepted plans. It counted 19,922 builds in `risks`. All 17 failures were in inputs refused elsewhere. [Issue measurement](https://github.com/pongbiphang/pbps/issues/2993#issuecomment-7185354652)

`risks` has five release callers. Resolver preparation reads a provisional list. The failures in `empty_columns` show that a transient list can fail before an accepted plan settles. Returning an error could refuse a valid plan. `schema_diff/sort/finish.rs` derives risks for the partial report of a plan that already has an error. Passing owners from the callers would still require a fallback for that report.

Pinned in `generated_tests.rs` by `unreadable_history_gives_no_empty_columns` and `unreadable_history_gives_paired_and_lone_standing_policies_both_risks`.

<a id="dec-2993-6"></a>

**DEC-2993.6. The debug order check decides from a typed verdict on each finding (#2993).** Each finding fails, carries a named waiver, or is a note. The text only renders the finding. Reading the failure bit from a prefix lets a spelling change alter the result without a compile error.

The same findings fail and the same lines appear in the same order. The recorder label counts and existing text assertions pin the output. Tests pair each waiver with a failing case and check that a note passes and a waiver prefix cannot disguise a failure.

Rejected:

- Calling the check as a refuser in release builds now. The design repairs a broken stated fact. The cost of the check in a release build is unmeasured.
- Skipping typed waivers and writing the release settlement directly. The debug check and the settlement would each keep a waiver list, and the two would drift.

Unread steps and release settlement belong to later pull requests for this issue.

<a id="dec-2993-7"></a>

**DEC-2993.7. Order analysis couples step effects with the answer about unread steps (#2993).** The ordinary door gives every step's effects or the first unread operation ID and owner error. Six callers refuse on that answer. The carried-name and SQLite name-handover callers fall back. The second door pairs the effects with all unread steps. The resolver keeps every pair involving an unread step (DEC-2158.1). The report carries unread steps as `unowned` notes. The rewrite trigger scan uses the second door and settlement uses the ordinary door.

An empty effect set means the step touches nothing. Thirteen readers had to check a separate list or they could read unknown effects as independence. The position-aligned list stays private because the graph indexes it by operation position. An unread step contributes no effects to the paired view.

The order, refusal text and recorded notes stay the same. The recorder counts, existing text assertions and new access and fallback tests pin those rules. A compile-negative doc test pins the privacy boundary.

Rejected:

- Refusing inside analysis at the first unread step would replace the resolver's keep rule and both fallbacks with refusals. That could refuse a valid plan. A rebuild can be its root alone before expansion, with no pair to order.
- Changing the callers' rules for unread steps belongs to a later measurement.

The rewrite trigger scan reads an unread step as having no trigger before its refusal check. Whether an accepted plan relies on that rule remains unmeasured. The name-slot analysis still exposes the same pair of lists. Settlement in release builds is also open.

<a id="dec-2993-8"></a>

**DEC-2993.8. Name-slot analysis couples the rows with both answers about unread steps (#2993).** The ordinary door gives the position-aligned rows when both unread lists are empty. Otherwise it gives both lists. The second door pairs the rows with both lists so callers can apply their own rules. The row storage and both lists are private. One step can have both an unread owner lookup and a failed lowering. The rebuild refusal prints both lists.

The two doors preserve the order, refusal text and recorded notes. The recorder counts, existing text assertions, and new tests for complete access, unread steps and row replacement pin those results. A compile-fail example pins row privacy.

The second-door readers use unread steps as follows.

- `judge_slots` records both lists as notes after a successful replay.
- `handovers_of` builds edges from available names. A missing intermediate name adds no passing holder.
- `groups` groups the spellings from the rows and carried facts. Unread names add no spelling.
- `verify` replays the names present in each row. It still applies separate catalog actions.
- `unavailable_names` keeps occupants without a proven release. Missing claims add no names.
- Rebuild `prepare` extracts teardown releases after its description has refused unread steps.
- `Rule::slots` selects rows from a prepared rebuild that has already refused unread steps.
- PostgreSQL `Allocation::released` keeps a name occupied without a proven release.
- PostgreSQL `Allocation::clones` reserves the claims present in the rows. Missing claims add no names.
- SQLite `catalog_facts` compares the spellings present in the rows, baseline and catalog. Unread names add no spelling from their step.

Refusing inside `edges`, `handovers` or `verify` would change results for plans accepted today. The number of affected plans is unmeasured. Measuring those plans comes before deciding whether these readers should refuse. Settlement in release builds remains open.

<a id="dec-2993-9"></a>

**DEC-2993.9. Rewrite and SQLite name-handover ordering refuse unread step effects (#2993).** The rewrite pass reads every step before it looks for a trigger. SQLite reads every step before it settles a name handover. Each refusal names the object. SQLite also gives the step ID and the escaped target label.

An unread step may have a trigger or a prerequisite. Treating it as independent can silently put the steps in the wrong order. The resolver still keeps every pair involving an unread step (DEC-2158.1). The carried-name fallback keeps the current order when it cannot read the effects. Both rules handle the unknown conservatively.

The offline study found unread effects in two of 4,101 rewrite scans, both in `a_held_text_search_object_does_not_stop_a_base_building`. SQLite read every step in seven name-handover calls. The before and after recorder runs differ by three `unowned` lines from that rehearsal test. Giving its column a UID removes those lines. Every other recorder count is equal.

A SQLite-only fallback would leave one exception to remember. The rewrite pass must know whether a step has a trigger to order it. It has no safe order to fall back to when effects are unread.

If one of these refusals stops a valid plan, the fix is to make that step readable by stating the fact it lacks. The lenient reading does not come back.

The name-slot readers still apply their own rules through the paired view. Settlement in release builds remains open.

<a id="dec-2993-10"></a>

**DEC-2993.10. A fresh plan needs the final stage before it can become ordered (#2993).** The shared scheduler and resolver return engine-branded intermediates. The final stage alone makes a private `FinishedPlan<D>` after the route's last ordering pass. Only that value converts to `OrderedPlan<D>`. Until settlement lands, it proves only that the final stage ran.

The types pin the call where a convention would leave each lowerer and publisher to remember it. A standalone marker is selected on a differ result and returned by the same shared scheduler. The connected continuation has a separate type and reaches the final stage only with its route facts and catalog result. A connected result cannot take the standalone entry point.

The connected observer runs on the same inputs under its existing debug gate. The rebuild's own verifier still runs before that join and the stage trusts its success flag. The shared `Differ` observation stays where it is. The standalone stage carries the existing sequence. Refusals, plan bytes, mode, checksums and formats stay the same. Saved plans enter through checked admission and keep their reviewed order.

Two closed operations carry late connected metadata. Findings attach to the same indexed steps and refresh the existing proof. Resolver remap keeps each step's position and carries the resolver's edges and operation identities to that sequence. Both stay at their existing points in the refusal order.

Rejected:

- A generic payload mapper could change positions while keeping the final mark.
- A second final-stage call after the metadata would repeat the connected observation.
- Settlement in this pull request would combine a new ordering rule with changes to every route end before the measurement.
- Refusing first could reject a valid plan that the settlement is meant to repair.

The route-end measurement, final settlement and the rule for unread name-slot rows at a route end remain open.

<a id="dec-2993-11"></a>

**DEC-2993.11. The final stage checks the given fresh order in every build (#2993).** The stage borrows the completed plan and reads the stated effects, typed and module declarations, captured bindings, symbolic obligations and name slots. It scans stated legs for reversals and replays effects and slots from the baseline. A reversal names both steps by position and subject and states the reason in plain words. An unread managed owner names the step and the object when the reader can locate them. A replay failure names the step and carries the checker's own rendering of the requirement. The stage returns the same plan value with its sequence, origins, IDs, capture and proof. It has no permutation or recorder override. Wire bytes and checksums stay as they were. Saved plans enter through checked admission.

The standalone planner, bootstrap, rehearsal base and both resolver scratch builds supply their own declaration sides. They omit the computed-column releases owned by the connected SQL Server pass (DEC-1431.1 and DEC-2228.1). The ordinary connected join also supplies the catalog's name evidence. PostgreSQL carries the stored membership query and the planning server version from the shared schedule. An unqueried membership catalog and an empty queried catalog are distinct. The ordinary day-to-day read uses the same name timeline as the old final observer. Membership uses the registered boundary timeline and its operation IDs.

The early observer and final check make the same typed waiver decisions. An ordinary unprovided requirement or lasting slot contest retains its existing waiver. Unknown slot comparisons and intentionally unavailable intermediate lowering retain readable evidence. An unmet membership obligation refuses. Text guess, inferred and lexical candidate legs do not take part. Every other source is stated: effect, binding, declared, annotation, catalog, execution and search legs. Some stated requirements come from token matching in dialect effect readers. A false positive in one of those rules belongs to that reader. Connected computed-module release checks retain the old observer's behaviour. The existing catalog computed precedence pass still supplies exact ordering.

The PostgreSQL rebuild finish entry runs the exact verifier on the canonical sequence it will finish, using the input and prepared catalog from expansion (#3118). Replay and rule checks must succeed before the same plan becomes executable. The entry takes the dialect at the plan's engine type, as the offline and connected entries do, so another engine's dialect cannot finish the plan. The prepared evidence itself carries no engine mark. A refusal carries the verifier's text unchanged. Ordinary catalog evidence cannot waive the final check. Inside the CLI, the catalog pass owns its private result and consumes it at the join. A library caller can supply fewer facts and receive a weaker check or a refusal. The final check does not attest that a catalog pass ran. This removes the skip examined in #3102. The maintainer accepted this boundary as that issue's resolution: no extraction of the catalog pass into the library is planned.

Policy and module dependents, generated-input dependencies, the legacy text release window, the relation census, resolver edge sources and retained proof legs, SQL Server computed precedence, search legs and collation comparisons still belong to their existing passes. The final stage moves nothing across those checks. Rebuild parts still use prepared names and effects, and the ordinary typed annotation projection onto those parts remains open (#3112).

The earlier measurement recorded 3,230 offline route ends per profile and 16,214 live route ends. It observed zero backward stated legs. The 59 ordinary PostgreSQL symbolic refusals lacked the stored membership read. All 69 generic rebuild reads lacked prepared evidence and their exact paired checks passed. It also measured seven forced text cycles, two standalone computed release moves, and one synthetic role fixture without role identities.

Rejected:

- Repair in the same PR would require moving steps, retaining additional catalog facts and replaying across already checked regions. Repair remains C2b.
- Passing rebuild facts to the generic stage duplicates the exact verifier's prepared-name and expansion obligations.
- A detachable sequence proof leaves the prepared context outside the finish call. The same sequence can appear in plans intended for different contexts.
- Exempting rebuild would leave the exact check outside the stage boundary.

<a id="dec-2993-12"></a>

**DEC-2993.12. The final stage repairs a backward stated leg behind the route's
fences (#2993; amends DEC-2993.11).**

DEC-2993.11 refused an order whose stated legs run backward. The final stage now
repairs such an order where one permutation can, and refuses only what no order
can satisfy.

**The rule.** Both ends of each backward stated leg may move. The moving set
closes over the outgoing stated legs, and every incoming stated prerequisite
stays in the schedule. A chain keeps every other step in its incoming relative
order. Text guesses, inferred legs and lexical legs never seed a move. A direct
managed name handover is a stated leg and can seed one. The existing solver and
plan writer apply one permutation, so origins, ids, capture and boundaries move
with their steps. A stated cycle, including one made of declared dependencies
alone, is a named refusal. The legacy fallback that drops a declared-only cycle
does not apply here, because the declarations are still checked after the
repair.

**The check after.** The repaired order goes through the whole check of
DEC-2993.11 again: owners, annotations, symbolic obligations, the effect replay
and the name-slot replay. A membership plan renews its sequence-bound receipt.
A failure is a named refusal. An order that needs no repair comes back as it
came in: the same order, ids, proof, payload and checksum.

**Fences.** A connected route holds positional facts that the library cannot
check again. The route hands each one to the stage as a fence. A region fence
keeps its positions in order, and no step crosses one of them. A leg fence is a
stated leg the repair keeps forward. A repair a fence blocks is a refusal that
names the fence and both steps.

- SQL Server: the occupied-name region its name walk accepted, and the exact
  computed-column catalog legs, followed through the name search's permutation.
- SQL Server and SQLite: one leg for each pair of column renames whose names
  the collation reads as one but the plan spells apart. The rename that
  vacates the name runs first. A pair spelled the same is the plan's own
  effect, which the replay checks, and unrelated renames stay free to move.
- A connected resolver continuation: the legs of its original proof, projected
  onto the incoming order. The later publication check stays.
- PostgreSQL connected: one region over the whole plan. Its earlier catalog
  passes (policy and module dependents, generated-input releases, the carried
  names) keep their legs local and hand none to the stage. Inferring them from
  the final spelling could move a step across a fact the stage cannot see. So
  this route repairs nothing until those passes hand over their exact legs; a
  backward stated leg on it is refused by name, as before.

**What does not change.** No route re-runs its catalog pass. Standalone routes
keep the computed-column release exclusion (DEC-1431.1). The PostgreSQL rebuild
keeps its exact verifier and is not repaired. Saved-plan admission keeps the
reviewed order. No format number, plan byte or refusal text of DEC-2993.11
changes. The C2a tests that refused a backward leg now check that refusal on the
check-only path, and new tests require the repair at the public entries.

Rejected:

- A fence for everything. It would refuse repairs inside the library's own
  checks, which the check after already covers.
- Re-running every route's catalog pass on the repaired order. Each pass would
  have to accept a new order and may read the database again; that is several
  pull requests of work for an upstream fault no full gate has shown.

Still open: the PostgreSQL passes' exact legs, and the typed annotation
contract on rebuilt operations (#3112).

Pinned by `connected_finish_repairs_the_backward_declared_module_leg`,
`offline_finish_repairs_the_backward_row_effect_leg`,
`a_backward_stated_leg_moves_its_dependents_and_preserves_other_steps`,
`a_stated_cycle_refuses_even_when_every_leg_is_declared`,
`final_stage_preserves_the_complete_change_sequence`,
`a_text_guess_does_not_replace_the_incoming_order`,
`the_postgresql_catalog_passes_fence_refuses_a_crossing_by_name`,
`a_fenced_leg_stays_forward_during_repair`,
`a_backward_direct_handover_can_seed_repair`,
`the_final_stage_refuses_a_repaired_order_with_a_held_intermediate_slot`,
`a_repaired_membership_plan_requires_a_new_boundary_receipt`,
`resolver_fences_use_binding_halves_before_checking_direction`,
`occupied_name_fences_follow_the_accepted_walk_in_both_branches`,
`column_collation_fences_use_the_last_accepted_positions` and
`what_a_released_function_is_bound_to_follows_it`.

<a id="dec-3093-1"></a>

**DEC-3093.1. A SQLite trigger is declared as everything after its name and compared as text (#3093, PR 1 of 3).** The declaration is the one PostgreSQL has (`trigger:`, `on:` and a `definition:`); `pull` writes it, `validate` accepts it, and a plan of a pull against the same file is empty. This lifts the clause of DEC-2950.3 that triggers are not built, as far as reading and comparing go.

- **What the engine keeps** (measured on the bundled 3.54.1): `CREATE TRIGGER`, then the name as written, then everything as written up to the closing `END`. `IF NOT EXISTS`, a schema qualifier and `TEMP` are not stored (a temporary trigger is in `temp.sqlite_schema` and is not read), comments and layout inside are kept, and a comment after the final `END` is dropped. So `definition` is what the engine keeps after the name, and nothing interprets it.
- **Names** (measured): triggers have a namespace of their own, so one may share a table's name, and it is one namespace for the whole database, with ASCII case folded: two triggers of one name collide even on two tables. A new `Dialect::trigger_names_are_database_wide` makes the shared module-name check refuse two declarations of one name; it is `false` by default, since PostgreSQL keeps names per table. A name no view may have (`sqlite_`, a ledger or rename name, a schema other than `main`) is refused for a trigger too.
- **The table.** `tbl_name` holds the spelling of the statement, so the reader spells `on:` as the read table or view spells it. A trigger whose table or view is not read is left out with it, with the reason, as are one whose text creates another name or puts it on another table than the catalog does. `validate` reads the table of the `ON` clause by PostgreSQL's rule, with SQLite's lexis: the first bare `ON` outside every parenthesis, which a reserved word cannot be by accident. It must be the declared `on:` (ASCII case folded, `main.` allowed).
- **Comparison** is the view's, `lexis::layout` of `lexis::kept`. `kept` cut at the first `;` in code, which for a trigger is inside the body: two triggers differing after their first statement compared equal. It now cuts only at a `;` that nothing but `;`, white space and comments follow, which for a view is the same place.
- The rehearsal already compiles each trigger's writes (DEC-2950.16), so a read trigger is covered by what was there for the unread ones.

Pinned by `catalog::tests::triggers` (the measurements and the read), `a_trigger_is_compared_through_every_statement_of_its_body`, `two_triggers_of_one_name_are_refused_even_on_two_tables`, the trigger tests of `validate`, and `pull_writes_each_trigger_and_a_plan_of_the_pull_against_the_same_file_is_empty`.

<a id="dec-3093-2"></a>

**DEC-3093.2. Where a trigger's statement ends is SQLite's completeness rule, ported (#3093).** The definition must end at the `END` that closes the trigger, with nothing after it. `validate` asks whether `CREATE TRIGGER x <definition>;` is complete for the first time at its very end, and whether the last thing written is the `END` itself, since the engine drops a comment after it and the declaration would never read back. The rule is `sqlite3_complete` (`complete.c` of 3.54.1: its token classes and transition table), a lexical rule that holds a `CREATE TRIGGER` open until `;END;`, so a body's `;` and the `END` of a `CASE ... END` end nothing. It is ported to `crates/pbps-sqlite/src/complete.rs` and not called, because the workspace forbids `unsafe` and `rusqlite` 0.43 has no safe wrapper. The runs of comments, strings and quoted names are `lexis`'s. The port is held to the engine: what it calls complete creates the trigger, and what it calls incomplete is refused.

Rejected:

- A scan for `BEGIN ... END` nesting. A `CASE ... END` in a body is where such code goes wrong, and the engine's own rule needs no nesting.
- An `unsafe` call, or a new crate for one function.

Pinned by `complete::tests` and `a_trigger_definition_that_does_not_end_at_its_closing_end_is_refused_by_name`.

<a id="dec-3093-3"></a>

**DEC-3093.3. Until triggers can be changed, a plan that would create, change or drop one is refused before any statement runs (#3093).** The emitter answers `NotBuilt`, naming the trigger and what it was asked to do, so an offline script and a `bootstrap` stop there, and the connected session refuses first, before the checks that speak of views (a staged run among them). Creating, changing and dropping are the second pull request.

A **rename** of a table or column that a declared trigger names is refused the same way. Measured: SQLite rewrites the trigger's text on such a rename, so a trigger left as declared is not what the database then holds; the plan was written (the rehearsal calls it a spelling difference) and the apply refused its read-back as another session's change. Reading triggers made that reachable, since an unread one was never compared. The differ tears such a trigger down (`schema_bound_teardown`, as it does a view beside a drop), which makes the refusal come from the same place as any other trigger change, and the second pull request makes the same teardown the restatement. A trigger that reaches a renamed column only through a view is not rewritten (measured: the engine refuses the rename or leaves the text), so the trigger has to name the table itself. The scan is lexical (the trigger names the renamed table, and for a column the column too), so it may refuse a rename of a name a trigger only spells the same; the engine's own rewrite is what it must not miss. A column rename also rewrites a double-quoted string in every trigger and view of the database to a single-quoted one (measured: `SELECT "hello"` becomes `SELECT 'hello'`, in a trigger that names nothing renamed; a table rename leaves it). Whether a double-quoted run is a string or a name depends on what the names resolve to, so a column rename tears down every declared trigger that holds one. A trigger the project does not declare is not compared and does not stop a rename.

Rejected:

- Leaving the rename to the rehearsal. It passes, and `--no-rehearse` has none.
- Recording the rewritten text. The declaration would differ from the database until edited by hand, and the edit could not be planned.

Pinned by `creating_changing_or_dropping_a_trigger_is_refused_as_not_built_naming_it`, `a_trigger_is_torn_down_by_a_rename_that_rewrites_it_and_by_nothing_else`, `a_plan_that_would_create_change_or_drop_a_trigger_is_refused_before_anything_runs` and `a_rename_a_declared_trigger_names_is_refused_at_the_plan_and_another_applies`.

<a id="dec-3093-4"></a>

**DEC-3093.4. A SQLite trigger is created, changed and dropped as a view is, and only a drop nobody restates is destructive (#3093, PR 2 of 3).** This lifts DEC-3093.3, whose tests are replaced by the ones named here and below. An edit is `DROP TRIGGER` and `CREATE TRIGGER` in the plan's one transaction, so no write runs without the trigger. The emitter writes `CREATE TRIGGER main."g" <definition>`; the engine stores `CREATE TRIGGER "g" <definition>` (measured), which reads back as declared.

- **Risk.** A create and an edit are in no gated class. A drop is `destructive`, as every module drop already is. A plan that makes a trigger again around a change writes a drop and a create, so on SQLite the differ takes `destructive` off a drop that a later create restates: the same name (ASCII case folded) on the same table. The table is held by identity, so a table rename between the two keeps them a pair. A trigger moved to another table, a table's name passing to another table (DEC-1118.1) and a history that cannot be read keep the gate. A view has no identity, so a trigger on one is paired by the view's name. `Dialect::ungates_a_restated_trigger` is `false` by default: PostgreSQL and SQL Server plans are as they were.
- **Summary line.** A trigger's create is shown as `+ create trigger (runs on writes to its table or view from now on)` on **every engine**, PostgreSQL and SQL Server among them, since a new trigger acts unasked on all three.
- **Staged.** `--staged` refuses a plan that edits a trigger or drops and creates one of a name, by name: writes between the two commits would run without it. A renamed table gives its triggers other identities, so the check pairs by name and not by identity.
- **A name an undeclared trigger holds** is not compared when planning (#3062, PR 3). The rehearsal refuses the plan, since the create fails on the copy; with `--no-rehearse` the create fails at apply inside the plan's transaction and nothing is changed.

Rejected:

- Gating a restatement. A column rename would then ask for `--allow destructive` for a trigger nothing was lost of.
- Writing a restatement as one `AlterModule`. It runs after the table changes, and the old trigger has to be gone before them.

Pinned by `a_trigger_is_created_dropped_and_edited_on_the_engine_and_reads_back_as_declared`, `a_trigger_drop_is_destructive_and_a_restated_one_is_not`, `a_dialect_that_does_not_restate_triggers_keeps_a_remade_triggers_drop_destructive`, `a_created_triggers_line_says_it_runs_on_writes_and_no_other_line_does`, `a_staged_run_refuses_a_trigger_made_again_under_another_identity`, `a_trigger_is_edited_dropped_and_created_through_the_gate` and `a_trigger_name_nobody_declares_but_the_file_holds_is_refused_by_the_rehearsal_and_else_at_apply`.

*Amended by [DEC-3093.8](#dec-3093-8): the names check now compares a name an undeclared trigger holds, and the last test named here is replaced by `a_trigger_name_nobody_declares_but_the_file_holds_is_refused_before_a_plan_is_written`.*

<a id="dec-3093-5"></a>

**DEC-3093.5. A trigger is made again around a change where a measurement shows the engine drops it, rewrites it or refuses the change over its old text; only for a refusal is an unedited one naming what the plan drops for good left standing (#3093).** The differ's schema-bound teardown holds the rules, and the create that follows states the declared text. The order among the module classes is the one every engine has: a trigger is created after its table and after the views it is on or names, and dropped before them.

| Measured on the bundled 3.54.1 | The trigger that is made again |
|---|---|
| Dropping a view drops the triggers on it | every kept one on a view that is altered, dropped or torn down |
| **Rewrite:** a table rename rewrites each trigger naming the table; one that reaches it through a view is left alone | one that names the table |
| **Rewrite:** a column rename rewrites a trigger reaching the column; through a view the engine refuses the rename instead | one that reaches the table, directly or through views, and names the column |
| **Rewrite:** a column rename **and a column drop** rewrite a double-quoted string, in every trigger, to a single-quoted one; no other statement does | every one holding a double-quoted run, for either |
| **Refusal:** a column drop is refused for a trigger that reads the column, directly or through a view | one that reaches the table and names the column, but for the exception below |
| **Refusal:** while a trigger names a table or view that is not there, a table rename, a column rename and a column drop fail on every table; no other statement does | beside such a statement, one reading a view the plan takes down and makes again, but for the exception below |

- **An edited trigger** (its declared text differs from the base, as the differ compares them) comes down before every table rename, column rename and column drop, whatever it reads, and its new text is created after them. Its old text may fail such a statement or be rewritten by it, in ways a scan cannot see: it may have been broken before the plan. The user wrote the new text, so it is what counts.
- **An unedited trigger** comes down by the table above.
- **A rewrite is certain**, so an unedited trigger the engine rewrites is made again whatever it names, one naming a column the same plan drops for good among them: the rewrite is certain where the breakage is only a "may". If it does mean what goes, the rehearsal refuses the restated text, but for a bare double-quoted name (DEC-3093.6); without the rehearsal it applies with it.
- **The one exception** is among the refusals: an unedited trigger that nothing rewrites and that names a column, table or view the plan drops for good is not made again. The engine judges it, and refuses a statement that reads what goes, in the plan's transaction, but for the cases DEC-3093.6 lists. A table or view is given back by one of its name; a column by its table (dropped and added again), or, for a trigger that reaches the table only through views, by a view over it whose declared text names the column. Any mention counts, in a string or as a word of the syntax too, since the text is the one the engine holds. A rename drops nothing for good.
- **Around a rename** an unedited trigger whose declaration did not follow the new name is made again as declared. The rehearsal refuses the plan where the trigger no longer compiles; without it the plan applies with the stale text, and the next write that fires it fails (DEC-3093.6).
- The scan is lexical, so it also takes down a sound trigger that only spells a name the same, one that sets a column dropped and added again, and one holding a double-quoted name the engine leaves alone. Made again it is what it was, and in no gated class.
- A trigger on a view is made again whatever it names, since SQLite drops it with the view: left alone, it would be gone.
- The order check is told only of the triggers a view takes with it. The other rules depend on the whole plan, and the module classes already put every drop first.
- A declared trigger that only reads an edited view stands through its replacement, so the connected view-dependent check leaves it alone and takes the ones on the view; an undeclared one on or reading the view refuses the plan, since the plan can make neither again.

Rejected:

- Leaving a trigger the engine rewrites, by a rename or by a quoted string, also where a drop may break it. The rehearsal reads the rewrite as a spelling difference, so a plan is written that never applies: the apply refuses text the plan did not write, says another session changed the file, and records a failed ledger entry (measured).
- Leaving an edited trigger's old text standing where its new text names what goes. A trigger moved from `t.b` to `u.b` would then need a plan for the edit and another for the drop.
- Making an unedited trigger again around a drop for good. One that meant what goes is then applied broken, and with no rehearsal nothing says so.
- Making every trigger that reads a changed view or table again. Most stand, and each drop and create is a statement a reviewer reads.

Pinned by `catalog::tests::triggers` (the measurements), the trigger tests of `ordering`, `emit::tests::triggers` (among them `an_edited_trigger_comes_down_before_every_statement_its_old_text_may_break`, `a_kept_trigger_a_rename_may_rewrite_is_made_again_as_declared`, `a_trigger_reading_a_view_a_renamed_table_replaces_is_made_again`, `a_kept_trigger_that_may_mean_what_is_removed_is_left_for_the_engine_to_refuse` and `a_column_named_like_a_syntax_word_is_held_by_an_unedited_trigger_and_not_by_an_edited_one`), `a_trigger_left_with_a_column_the_plan_drops_is_refused_and_nothing_changes`, `a_trigger_a_column_drop_rewrites_is_made_again_though_it_names_the_column` and `a_rename_a_kept_trigger_did_not_follow_is_refused_by_the_rehearsal`.

<a id="dec-3093-6"></a>

**DEC-3093.6. A plan is refused when a trigger it keeps would name something it removes and nothing the trigger reaches still has the name (#3093).** SQLite accepts a drop of an `UPDATE OF` column (the trigger never fires for it again), and of a column or table that a body writes (the next write fails). One rule covers every kept declared trigger, edited or not. It is refused when its declared text names a removed column, table or view (for a column, the text names its table or the trigger is on it), and after the plan no table or view the text names, or the trigger is on, has that name. A view counts as having any name, as the model holds no view columns. Renames are removals of the old name, which is how a declaration that does not carry the new one is refused. The refusal is the differ's, so a plan made without a database has it.

- **How a text names it.** Never in a string, or a literal `'open'` would refuse the drop of a column `open`. A name that trigger syntax also writes (`BEGIN`, `END`, `FOR`, `EACH`, `ROW`, `OF`, `BEFORE`, `AFTER`, `INSTEAD`, `OLD`, `NEW`) counts only quoted or after a `.`: every trigger writes `END`, so no edit could get a drop of a column `end` through. A bare use of such a name is left to the engine and the rehearsal. So does every word SQLite reserves (`UPDATE`, `ON`, `INSERT`, `WHEN` and the rest of `keywords::RESERVED`), which loses nothing: a reserved word never stands bare as a name (measured there), and `t.update` is a syntax error too. Without this, a trigger's own `AFTER UPDATE ON` would refuse the drop of an unused column `"update"`, which SQLite applies. For a column, a name, bare or quoted, that a `(` or a `.` follows, or that comes right after `AS`, does not count either. It is a function's, a schema's, a table's, an alias or a type, never a column, so `length('x')`, `SELECT b.a FROM u AS b`, `SELECT 1 AS b` or `SELECT a AS "b"` would otherwise refuse a valid drop (measured: SQLite drops the column under such a trigger, and the trigger still runs).
- **Only a kept trigger is asked:** the same name on the same table, a renamed table's under its new name. A newly declared trigger, one moved to another table, and one the same change drops are created or gone, and the engine and the rehearsal judge them as any new one.
- **What the rule cannot judge** is a name something the trigger reaches still holds. The rehearsal compiles a write of every kind against every trigger (DEC-2950.16) and refuses a plan that leaves one failing to compile. With `--no-rehearse`, and in a plan made offline, what happens follows DEC-3093.5. A trigger the engine rewrites, around a rename or for a quoted string, is made again as declared, and applies with whatever stale name that text holds. An unedited one nothing rewrites, left standing beside a drop, makes the engine refuse the statement that reads what goes, at the apply, with nothing changed.
- **Two cases the engine lets by** (measured): a table dropped after every statement that checks the schema, which is where a plan's table drops come, and a column the trigger only writes (`UPDATE .. SET`, a column list of `INSERT`). Without the rehearsal they apply, and the next write fails.
- **One case nothing reports** (measured): a column the trigger reads only as a bare double-quoted name, `SELECT "b" FROM t`, while something it reaches still holds the name. Once the column is dropped or renamed, SQLite reads the quotes as a string, so the engine and the rehearsal both accept the trigger, and it writes the string where it wrote the column. A qualified one, `t."b"`, fails to compile and is refused as above.
- **The connected drop check** no longer reports a declared trigger. It refused every drop a trigger might read, so it refused the plans the rule above accepts. An undeclared trigger still refuses the drop it may read, a `*` counted.

Rejected:

- Refusing every declared trigger that names the removed name. One that rightly uses `u.b` could then never pass a drop of `t.b` in one plan.
- Treating an unchanged trigger more strictly than an edited one. A correct trigger would have to be edited for no reason.

Pinned by `dropping_a_column_a_kept_trigger_names_is_refused_naming_both`, `dropping_a_table_or_view_a_kept_trigger_names_is_refused`, `a_rename_whose_trigger_keeps_the_old_name_is_refused_naming_both`, `a_name_something_the_trigger_reaches_still_holds_is_left_to_the_rehearsal`, `a_removed_name_that_trigger_syntax_writes_counts_only_quoted_or_qualified`, `a_moved_trigger_a_call_and_an_alias_are_not_held_to_a_removed_column`, `a_called_word_and_an_alias_are_not_a_column`, `a_dropped_table_or_a_written_column_is_taken_by_the_engine_and_reported_by_the_rehearsal`, `a_stale_name_the_differ_cannot_judge_is_refused_by_the_rehearsal`, `a_double_quoted_name_that_goes_becomes_a_string_nothing_reports`, `a_rename_a_kept_trigger_did_not_follow_is_refused_by_the_rehearsal` and `a_column_drop_applies_beside_the_drop_of_the_trigger_that_reads_it`.

<a id="dec-3093-7"></a>

**DEC-3093.7. `validate` holds a trigger to what it is on (#3093, #3158).** SQLite takes `INSTEAD OF` only on a view and `BEFORE`, `AFTER` or no timing only on a table, and takes an `UPDATE OF` column the table does not have, with a trigger that never fires for it (all measured). Both need the whole schema, so a new `Dialect::validate_module_in_schema` reads the head of the definition and refuses each by name. The rowid's three names are columns of the list. A view's columns are not in the model, so a trigger on a view has its list unchecked. The completeness port now ends a `--` comment that runs to the end of the text in the state it follows, as `complete.c` does (#3159); no declaration is judged differently.

Pinned by `a_trigger_timing_that_its_target_kind_does_not_take_is_refused_by_name`, `an_update_of_column_the_table_does_not_have_is_refused_by_name`, `a_triggers_head_gives_its_timing_and_the_columns_of_update_of` and `a_line_comment_that_runs_to_the_end_keeps_the_state_it_follows`.

<a id="dec-3171-1"></a>

**DEC-3171.1. Whether a trigger a SQLite plan keeps would still name what the plan removes is asked of the bundled engine, on empty in-memory databases of the declarations (#3171).** This narrows [DEC-3093.6](#dec-3093-6). Which triggers are asked and why a plan is refused stand; how a text names what goes is no longer read by a scan. Each review of the scan found another spelling it could not tell from a name (an alias, a call, a keyword), and it let by a dropped table that a same-named column stood for (#3170) and a double-quoted name that turned into a string (#3166). `crates/pbps-sqlite/src/stale.rs`.

- **Two databases**, the base the plan starts from and the result it leaves (`Connection::open_in_memory`), opened only where there is both a removal and a kept trigger. Tables and views are created as the emitter writes them, with no row. A table loses its column defaults, identity and collation, its CHECKs and its foreign keys: a write compiles them beside the triggers, where a failure of one hides a trigger's own or reads as a removed table (measured: a foreign key to a table that is gone fails a write with `no such table: main.<it>`). Keys and indexes stay, since an upsert's target is one and a body's `SELECT` may write `INDEXED BY`. What the emitter or the engine refuses to create is left out, as is what the model does not hold.
- **Four questions**, of one trigger at a time inside a savepoint that is rolled back; the first that finds something answers:
  1. An `UPDATE OF` column that the target had and has no more, with the list read by the parser `validate` uses. SQLite takes such a list and never fires the trigger for it, so no compile says it. The columns are asked of the databases, so a view that takes its columns from a table is covered.
  2. One write of the trigger's event, compiled with `EXPLAIN` by the builder the rehearsal uses (DEC-2950.16). A trigger `UPDATE OF` a list is asked with an update of that list instead. The builder sets every column the table lists, and the rowid's names are not among them, so a trigger `UPDATE OF rowid` would never fire and its body would go unread.
  3. The same through `Connection::prepare_authorized`, which turns `DQS_DML` off for the compile. Measured: a trigger's body and a view's are resolved when the write is compiled, under the setting in force then; the setting at `CREATE` and `DQS_DDL` have no part in it.
  4. The check SQLite makes of every trigger before it renames a column, run by renaming a column of a probe table. Its name starts with `__pbps_rename_`, which `validate` refuses for any declaration. Measured: a compile ignores the `ORDER BY` of a `SELECT` in a body, so a rename applied with the trigger made again as declared, and every later rename and column drop then failed on it.
- **When a refusal counts.** Its whole message must be one of the engine's forms for a removal, ASCII case folded: for a column, `no such column: c`, the same behind any qualifier, the form for a double-quoted name, `table T has no column named c` and `cannot join using column c - column not present in both tables`; for a table or view `n`, `no such table: n` or `main.n`, and `no such column:` qualified by `n`. The engine's message is read, and the trigger's body is never scanned. Where several removals fit: the column of the table the reference names (`new` and `old` being the trigger's table), then a removed table that qualifies the reference, then a column matched by its name alone, the longest name first and then in the plan's order.
- **And it must be new.** The same question, of the base's trigger in the base, must not have got the same words. What failed so before the plan is not the plan's, so a double-quoted string and a trigger already broken refuse nothing.
- **One refusal for each trigger.** The engine reports one error.
- **A question that cannot be asked is an error.** Primary result code 1 is the engine's answer about a text. Any other failure, a database that does not open, or a schema check that answers with something other than a schema's error, is an `Err` of `Dialect::stale_names`, and the differ refuses the plan (`DiffError::StaleNamesUnanswered`).
- **The `Dialect` stays pure** (`docs/ARCHITECTURE.md`): these databases reach no target, file or network, and the answer depends only on the two schemas and the changes. A plan made without a database has the refusal, and a connected plan has it too.
- **What DEC-3093.6 left unjudged is refused**: a name another object the trigger reaches still holds, a table dropped after every checked statement, a column the trigger only writes, and a bare double-quoted name that goes. A kept trigger that reads a view the plan leaves broken is refused as well, naming the removed column although the view's text holds it.

Limits, each left to the rehearsal or the apply:

- An error that names no removal and comes first hides a later one. To hide it from the schema check as well takes an object the model does not hold, or a view the result cannot resolve together with such an error.
- A double-quoted string written before a double-quoted name that goes hides it: the compile with strings off stops at the string, before the plan and after.
- A plan that brings a double-quoted string spelt like a column it removes into a trigger is refused. Single quotes mend it.
- A bare name that two removed columns hold is laid to the plan's first.

Rejected:

- Narrowing the scan again. It rebuilds SQLite's name resolution word by word.
- The write compile alone. It lets by the `ORDER BY` case, which the scan refused.
- The schema check alone. It reaches no trigger past a broken view, says nothing of an `UPDATE OF` column, and runs with double-quoted strings on.
- Asking only the result. A string written in double quotes would then refuse every plan that removes a column of that name.
- A new switch on `Connection` for double-quoted strings. `prepare_authorized` already turns them off for the one compile.

Pinned by `a_kept_trigger_naming_what_the_result_lacks_is_refused_naming_both`, `a_drop_beside_a_kept_trigger_that_only_spells_the_name_applies`, `a_column_read_bare_and_dropped_is_refused_whatever_word_it_spells`, `a_trigger_reading_what_the_model_does_not_hold_is_not_refused_by_the_differ`, `a_refusal_that_names_nothing_removed_is_not_the_differs`, `only_a_kept_trigger_is_asked_about_what_a_plan_removes`, `a_refusal_the_trigger_had_before_the_plan_is_not_the_plans`, `an_update_of_column_the_target_loses_is_refused_though_the_engine_says_nothing`, `a_default_a_check_or_a_foreign_key_neither_hides_nor_fakes_a_stale_name`, `every_way_the_engine_names_what_is_gone_is_read`, `a_name_read_only_in_an_order_by_is_refused_by_the_schema_check`, `a_bare_stale_name_is_found_behind_a_quoted_string_beside_a_broken_view`, `a_kept_trigger_reading_a_view_the_plan_breaks_is_refused`, `what_one_answer_cannot_say_stays_as_recorded`, `a_refusal_names_a_removal_only_in_the_engines_own_words`, `a_refusal_is_laid_to_the_removal_it_qualifies`, `a_failure_that_is_not_about_the_text_is_an_error_and_not_nothing_stale`, `the_schema_check_says_what_it_found_of_the_trigger`, `a_dialect_that_cannot_answer_about_stale_names_refuses_the_plan`, `a_trigger_of_the_rowid_is_asked_with_an_update_that_fires_it` and `a_connected_plan_that_turns_a_triggers_quoted_name_into_a_string_is_refused`.

Some tests that DEC-3093.5 and DEC-3093.6 name are replaced:

| Named there | Now |
|---|---|
| `a_name_something_the_trigger_reaches_still_holds_is_left_to_the_rehearsal` | `a_kept_trigger_that_resolves_without_what_goes_is_accepted` and `only_a_kept_trigger_is_asked_about_what_a_plan_removes` |
| `a_removed_name_that_trigger_syntax_writes_counts_only_quoted_or_qualified` | `a_removed_name_that_trigger_syntax_writes_counts_where_the_engine_reads_it` |
| `a_called_word_and_an_alias_are_not_a_column` (gone with the scan) | `a_drop_beside_a_kept_trigger_that_only_spells_the_name_applies` |
| `a_dropped_table_or_a_written_column_is_taken_by_the_engine_and_reported_by_the_rehearsal` | `a_dropped_table_or_a_written_column_the_engine_would_take_is_refused_by_the_differ` |
| `a_stale_name_the_differ_cannot_judge_is_refused_by_the_rehearsal` | `a_trigger_the_differ_cannot_judge_is_refused_by_the_rehearsal` |
| `a_double_quoted_name_that_goes_becomes_a_string_nothing_reports` | `a_double_quoted_name_that_goes_is_refused_though_the_engine_reads_it_as_a_string` |
| `a_kept_trigger_that_may_mean_what_is_removed_is_left_for_the_engine_to_refuse` | `a_stale_name_behind_what_the_model_lacks_is_left_for_the_engine_to_refuse` |

<a id="dec-2993-13"></a>

**DEC-2993.13. Exact lifetimes and standing bindings are one effect family, and the final check is their only judge (#2993, #3227).** Many ordering facts the ranks still hold have one shape: a step installs, reads or retires an exact version of an object, and a consumer keeps holding an input until it is released. `pbps-model` states that shape once: `Version` (object, facet, incarnation), `Binding` (consumer, input), and `Lifetime` (`Starts`, `Ends`, `Needs`, `Binds`, `Unbinds`) carried on `Effects`. The differ indexes the facts once, derives install and release legs from the index, and replays live versions and bindings.

Only the checks that certify an order judge those facts: the final stage and the verification that finishes a rebuild. A backward order is repaired behind the route's fences, or refused naming the steps and the bound versions.

- **Legs are hints before the judge.** The graph keeps them apart from its edges. A schedule follows them only where that costs nothing: a hint in a circle is dropped, and a run the hints make fail is settled again without them. The proof a settlement publishes records only constraints, never a hint, so no later stage holds a draft's guess as a fence. A rebuild rule states its legs as guesses, and the expansion settles them as hints too. So no earlier pass (draft settlement, shadow, schedule, rebuild expansion) refuses or fails for a lifetime fact, and none reads the opening bindings.
- **The final check takes the legs as stated constraints** (DEC-2993.11), then replays. The replay does not read the graph, so it also catches a leg the graph forgot.
- **One read of one evidence.** A finishing run reads the opening bindings from the dialect hook at most once and judges every check by that answer. A caller may supply evidence it already holds. A plan with no lifetime facts never asks.

Without the read, whether an opening version, or a binding between two opening versions, stands stays unknown, which is not "no". With it, every opening question is answered from the evidence and fails closed. A binding the plan both releases and installs is ordered by it: release first where the binding stands at the opening snapshot, install first where it does not.

Unqueried, absent, observed-empty and failed are four answers, never one. The producer states how far a partial read reaches: `Incomplete` names the tables the consumer's inputs may lie on. Without that scope the consumer blocks the retirement of every opening version, because a foreign key or a view holds inputs far from its own table. With it, the consumer still blocks the retirement of an input on a named table or on no table. It also blocks its own end, and its own bind or unbind between two opening versions. The table a retired input lies on comes from its key, a permission's from the table name in the opening identity file; types, searches, roles, extensions, modules and permissions that name no table have none. What the plan itself makes is held by nothing at the opening snapshot, so no unread consumer blocks it. A version two reads disagree about proves no point read and no binding. Absence is judged per incarnation: "absent" for the version a plan makes is true even where the object's opening version stands. An observed binding whose input the baseline cannot place still stands: the read is complete, and only that input's existence is unknown. The replay treats such an input as not there, so a step that retires or needs it is refused as missing, and no other step depends on it. A plan with no lifetime facts skips the index and the replay too, and keeps its order, ids and bytes.

The by-id writer order stays mandatory. A lifetime leg against it is refused by name. Relaxing it is designed in #3250.

*Amended by [DEC-3250.1](#dec-3250-1): the final repair alone may relax that order and the lowest-id remover, under the final check's unchanged judgement.*

Three limits stand:

- A pass that copies only some of a schedule's constraints does not carry the hints, so the final check must repair that order or refuse it by name.
- A rebuild expansion has no repair stage, so an order only the evidence can give is refused by name there.
- A hinted run that fails drops every hint at once, not only the one at fault.

This entry lands the core alone. No shipped dialect emits a lifetime fact yet; the producers (PostgreSQL generated columns first, then SQL Server computed columns and CHECK and index readers) follow in their own pull requests, check their own routes against these limits, and the ranks stay until slice 4 retires them.

Rejected:

- A negative requirement only ("this old instance must be gone"). It cannot say which consumer still holds which input, or install a new binding on a replacement.
- Leg pairs computed by each dialect. Every producer would rebuild the lifetime logic.
- Judging in every pass, or in two modes with and without evidence. Each pass then needed its own rule for what it could not know, and each rule refused another valid plan.
- Legs as edges before the judge. A closure over the edges would pull steps into a stage for a guess.
- Reordering an object's writers by their typed legs in this change. #3250 designs it for the final stage.
- Scoping an unread consumer by the table its own key names. A foreign key's inputs lie on another table.

Pinned by `order::lifetime::tests` (legs as hints, no refusal before the replay, same-name replacement, producer scope, conflicting reads, absent versus empty, absence per incarnation, release and restore, duplicate boundaries, writer order against a leg), the `order::finish` tests of the observer, the single read, supplied evidence and repaired chains, `a_rebuild_reads_opening_bindings_before_certifying_a_retirement` and `final_stage_preserves_order_ids_and_bytes_without_lifetime_facts`.

<a id="dec-3250-1"></a>

**DEC-3250.1. Only the final repair relaxes a by-id order, and the unchanged final check judges the result (#3250).** A lifetime leg can need two writers of one object to run against their ids, or a requirement to be answered by another remover than the lowest. This amends DEC-2993.13's sentence "The by-id writer order stays mandatory. A lifetime leg against it is refused by name.": every pass still keeps that order, and so does the final stage unless it would refuse.

The search opens only on a lifetime refusal: the plan must state at least one lifetime leg (#3250 §2; a resolver order alone is #3294). When the repair then stops at a circle, whatever closed it, it may change two kinds of item, only on an object a lifetime fact names. The by-id order among such items carries no meaning of its own; it is a tie-break, so the final check alone decides which of them give way (#3303, maintainer decision 2026-12-04, option A). The items are:

- the order of two writers of one instance. Every other pair of writers stays, so the neighbours are bridged;
- which remover answers one requirement (`Absent`, `ReleaseGap`, `NotBoundTo`). It is replaced by one that states the incarnation the lowest-id remover states and passes the same target filter. It is never just dropped. The writer orders between one pair of steps give way together, and requirements of one step on one object with the same choices change together; each counts as one change, so subsets that differ in nothing the order can use do not spend the budget; the check still verifies each.

A release gap waits for the lowest-id remover that can open it, since one that restores the object at once answers nothing. The graph builder derives each candidate's requirement edges from the removers it chose, and the search copies none of its rules (#3308): hand-built copies kept missing a case. Where such an object's writers or removers change, what read it before the lowest-id remover reads it before every remover. Rows, row sets, column order, value writes and column resources never relax, and neither does a pair any other edge orders.

Each candidate is settled by the ordinary repair behind the same fences. What settles must run every edge of the candidate's graph forward, and must then pass the same final check, on the same single opening read. The first half is needed because the check takes ids from positions and cannot see two value writes that changed places. The search is breadth-first and deterministic, and settles at most 256 candidates. A refused candidate's children are every item one change away, not only those on its circle: the change a valid order needs can lie off the circle, on a fact the check sees and the circle does not (#3313). A candidate that settles and fails the check ends its branch, since a further change it needs is a child of the refused candidate that makes it alone. The queue keeps only as many candidates as the budget can still settle.

*Amended by [DEC-3293.1](#dec-3293-1): a candidate that settles and fails the check is expanded too, and the search state is built only on a refused cycle.*
 When none is left the first refusal stands unchanged; when the budget runs out the refusal says so. The proof holds the bridges and the chosen removers, never an order that was given up. A plan with no lifetime facts has no legs and reaches none of this.

The maintainer's four decisions (2026-12-03):

1. A plan with symbolic writer chains or membership boundaries is not relaxed, so its refusal stands. The chains are bound from the by-id order before the repair; rebinding them on a relaxed order is #3275.
2. The rebuild route is not relaxed. It has no repair stage; it is in #3275 too, to be measured first with the producer.
3. A relaxation never crosses a fence. A resolver fence that repeats a by-id writer pair keeps that order.
4. Among the orders the check accepts, the one with the fewest changes wins, and ties break in id order. The check cannot tell whose content should be left standing, so every producer must state a fact on each writer whose place matters.

Rejected:

- Soft writer edges or any-remover pins that every pass understands. #3181 tried this over several review rounds: each pass decided alone with partial knowledge, and the passes disagreed, once accepting a plan whose removers were all fenced out.
- Relaxing only between writers that both state facts. It refuses a valid order in which one writer states nothing.
- A second, weaker check for candidates. Nothing may be accepted that the judge did not replay.
- Children only from the refused circle. Review of #3292 found valid plans whose needed change, such as a release gap's remover, gives no edge on any circle (#3313).
- A rule beside the check for which items a leg justifies: first "the circle must hold a leg", then "only the simple cycle through the leg". Review of #3292 found a counterexample to each. The first relaxed or refused depending on which circle was reported first. The second refused a valid plan, because a pair can lie on a longer cycle through the leg than the shortest one (#3303). The exact criterion, a pair on some simple cycle through a leg, is a two-disjoint-paths question per pair, and still only approximates the check.

*Amended by [DEC-3316.1](#dec-3316-1): a candidate may also choose which instance an unordered `Exists` reads and where a release gap ends, and an in-place recreator follows no other remover on a reordered object.*

Pinned by `order::finish::relax::tests`, `a_lifetime_leg_reverses_object_writers_but_never_value_writers`, `a_release_and_install_read_reorder_object_writers_but_never_value_writers`, `a_rebuild_refuses_a_writer_order_against_its_ids` and `final_stage_preserves_order_ids_and_bytes_without_lifetime_facts`.

<a id="dec-3293-1"></a>

**DEC-3293.1. The relaxation search costs nothing until the repair refuses, and expands every candidate it settles (#3293).** Review of #3292 found three costs and one gap in DEC-3250.1's search.

- **Built on a refusal.** The final check moves what the search needs (the fixed schedule, the graph's edges, the operations, the effects and the baseline) into a seed. The search is built from the seed, borrowing it, only once the plain repair refuses a cycle; a fence crossed without a cycle is refused as it stands. A plan the repair settles builds no remover index and copies none of these. The fixed schedule alone is copied, once, when the plan can be searched: the repair consumes one copy and the seed keeps the other.
- **One graph a candidate.** Each settled candidate's graph is built once, and serves its schedule, its kept-edge assertion and its children.
- **A bounded expansion.** Children are described as changes first. A candidate is built only when it would land before the last place the budget can still reach, so one expansion holds at most that many candidates, however many removers or writer pairs it describes.
- **Every settled candidate is expanded.** DEC-3250.1 ended the branch of a candidate that settles and fails the check, on the reasoning that a further change it needs comes from a refused candidate. That reasoning fails when two changes each open the cycle and the check needs both: both singles settle, neither is refused, and the pair was never tried. Every settled candidate that fails the check now has children, inside the same 256 settlements.

Rejected:
- Expanding only refused candidates. It misses the pair above while budget is left.
- A queue trimmed after every child is built. Its peak memory grows with the number of described changes, not with the budget.

*Amended by [DEC-3327.1](#dec-3327-1): the descriptions are bounded too, not only the candidates.*

Pinned by `a_candidate_that_settles_and_fails_the_check_is_expanded`, `the_queue_keeps_only_the_candidates_the_budget_can_still_try` and the 1,000-writer case in `the_search_budget_names_itself`.

<a id="dec-3316-1"></a>

**DEC-3316.1. A candidate chooses which instance an unordered reader reads and where a release gap ends (#3316).** DEC-3250.1's candidates changed edges only where a rule's choice is a step: a writer pair or a remover. Two rules still answered by the by-id graph alone once a candidate reordered an object's writers, so the scheduler's tie-break, not the check, decided, and a valid order was refused:

- an `Exists` on an object that a step creates and another removes gets no edge, since the builder cannot tell which instance it reads;
- a release gap precedes every creator of the object, a creator that runs before the chosen remover included;
- the object's lowest-id remover precedes every creator, so a step that ends the object and makes it again in place could not run before it.

The first two become choices of the same kind as a remover (#3308), on an object a lifetime fact names. An unordered reader may follow one chosen creator, precede one chosen remover, or both; with no creator it reads the instance that stood before the plan, and the replay judges whether one did. A release gap with more than one other creator may end at one chosen creator; the others are left free. A choice the builder would not read is not offered: a reader that is itself the lowest-id remover is ordered without one until the object's removers are reordered, and one step that both makes and ends the object is never on both sides of a reader. That gap-end choice belongs to the gap's own requirement: requirements of one step on one object with the same removers still change their remover together, as DEC-3250.1 groups them. The graph builder derives the edges from these choices and the search copies none of its rules. With no choice made, each rule is as before. The third is not a choice: where a candidate reordered the object's writers, a step that ends the object and makes it again follows no other remover, since their order is the writer pair the candidate gave up, and the replay judges it.

Each choice is one change, inside the same 256 settlements, and the unchanged final check decides. A plan with no lifetime facts makes no choices and reaches none of this.

Rejected:

- Deriving these edges from the candidate's writer order (option 1 as the issue first wrote it). A candidate only drops by-id pairs and sets no new order, so there is no order to derive them from.
- Trying other topological orders of the same graph after the check fails (option 2). The edges stay wrong, and the number of orders has no budget of its own.

*Amended by [DEC-3331.1](#dec-3331-1): reader choices are offered only from a candidate that settled, and the step that opens a gap is never offered as its end.*

Pinned by `a_reader_the_builder_leaves_unordered_falls_between_a_chosen_creator_and_remover` (round 19 of #3292), `a_reader_follows_the_creator_that_remakes_what_a_leg_removed_first` (round 18) `a_release_gap_ends_at_a_creator_after_its_remover` (round 12), `an_unordered_reader_may_read_the_instance_that_stood_before` `an_absence_and_a_gap_on_one_object_change_their_remover_together`, `a_step_that_remakes_in_place_is_never_on_both_sides_of_a_reader` and `a_reader_that_removes_first_is_offered_no_choice_until_its_removers_reorder`.

<a id="dec-3327-1"></a>

**DEC-3327.1. An expansion holds no more descriptions than its room (#3327).** DEC-3293.1 bounded the candidates one expansion builds, but each change was still described into a list and sorted first. One pin group with many removers, or one reader with many creators and removers (DEC-3316.1), made that list grow with their product, however little room was left.

The changes are now handed to the queue one by one as they are described, and the writer edges of one pair of steps are grouped as they come, since edges are ordered by their steps. The queue ranks the changes before it builds any candidate, by (changes, the ids of the edge each changes, the order described). That is the order the sorted list gave, so the same candidates are kept and numbered as before. It ranks them against the candidates already waiting: a new child comes after every waiting one with as few changes or fewer, so a pass keeps only the changes that can still find a place, then builds those alone. When those waiting candidates already fill the room, no child can enter and nothing is described. A child already seen leaves its place empty. Another pass then takes the changes that rank after the last one built, with spare room that doubles each time, until no change ranked after the last one built can find a place. A pass stops building once the children kept fill every place their rank can have, so an expansion builds only the children it keeps and the seen ones ranked before them. A run of S seen siblings costs about log S passes and holds about 2S more descriptions, no more than the S candidates the queue already remembers. Describing is deterministic, so each pass sees the same changes. The parent's pairs of steps are computed once per expansion, not once per change.

Rejected:

- Bounding each kind of change separately. The queue ranks across kinds, so a per-kind bound either keeps too many or drops one the queue would keep.
- Building each change's candidate as it arrives and keeping the best. When the changes arrive in falling order, every one beats the worst kept and is built.

Pinned by `an_expansion_keeps_what_a_sorted_list_would_and_holds_no_more_than_its_room` (sorted, shuffled and descending offers, holding and building three), `a_child_already_seen_leaves_its_place_to_the_next_change`, `an_expansion_ranks_its_children_against_the_candidates_already_waiting`, `a_run_of_seen_siblings_costs_few_passes`, `an_expansion_stops_once_no_child_after_it_can_find_a_place`, `an_expansion_builds_only_what_it_keeps_and_the_seen_children_before_it`, `a_queue_full_of_candidates_ranked_ahead_describes_nothing` and `the_queue_keeps_only_the_candidates_the_budget_can_still_try`.

<a id="dec-3331-1"></a>

**DEC-3331.1. Reader choices wait for a settled candidate, and a gap's opener never ends it (#3331).** Review of #3330 found two ways in which DEC-3316.1's choices spent the budget without being able to help:

- **Reader choices from a refused candidate.** A reader choice only adds edges, so it cannot open the cycle of a candidate that did not settle. Many readers whose ids come before a writer pair filled the 256 settlements with candidates that still held the cycle. A reader choice is now offered only when a candidate that settled and failed the check is expanded. The root, which is the refused order, never offers one.
- **The opener as a gap's end.** When the remover that opens a gap also makes the object again, it was offered as the gap's end. The builder then dropped both of the gap's edges. The replay still refuses a step that runs while the object is present, so no wrong order was accepted, but a settlement was spent. The step that currently opens the gap is no longer offered as its end; once another remover opens it, that step may end it.

Pinned by `a_candidate_that_did_not_settle_is_offered_no_reader_choice` and `the_step_that_opens_a_gap_is_never_offered_as_its_end`.

<a id="dec-3093-8"></a>

**DEC-3093.8. Where trigger names are database-wide, a plan's name slots keep them in one namespace, and triggers nobody declares occupy it (#3093, #3062).** SQLite refuses `CREATE TRIGGER` for a name any trigger of the database holds, ASCII case ignored, while a table may take that name (measured). A name slot kept per table never contests a claim on another table, so an undeclared holder was found by the rehearsal in the engine's words, and with `--no-rehearse` by the apply.

- `Namespace::Triggers(schema)` is used only where `Dialect::trigger_names_are_database_wide` says so, which is SQLite alone. PostgreSQL keeps a trigger's name per table. On SQL Server a trigger is an object of its table's schema and takes that schema's relation slot (`Dialect::shares_namespace_with_tables`), so two triggers of one schema collide there already, whichever tables they are on.
- The model gives a trigger on a view no address, since it scopes a trigger by a table of the identity file. Where names are database-wide none is needed, so `pbps_dialect::slots` adds the claim, the release and the baseline name there, and only there. Without them a declared view trigger would claim nothing, and its own catalog row would stand against every other plan of its name. `pbps-model` is unchanged. It refuses a trigger's create or drop whose table the table history calls vacant at that step, for every engine (DEC-2993.2). That is how a view trigger looks when a table is about to take the view's name, or a view has taken a table's, and SQLite accepts such a plan. So where names are database-wide the dialect reads that one answer, and no other, as a step that names nothing yet, and the tableless name is added as for any view trigger.
- A catalog trigger is a declared one when the baseline declares a trigger of its name, whatever it is on. The differ skips an occupant whose slot the baseline holds, so a rule that also asked the table would not be kept to. A declared trigger moved to another table outside the tool is drift, which `plan` refuses before this check (measured). Which table such a row belongs to is #3168's question.
- A trigger made after the plan is still the apply's to refuse.

Rejected:

- Keeping triggers among tables, views and indexes. A table may take a trigger's name.
- A per-table slot with undeclared occupants. It never contests a claim on another table.

Pinned by `a_trigger_name_an_unmanaged_trigger_holds_is_refused_whatever_its_case_or_table`, `a_table_may_take_an_unmanaged_triggers_name`, `an_edit_of_a_managed_trigger_does_not_collide_with_its_own_row`, `a_managed_trigger_name_moves_between_tables_views_and_cases`, `a_trigger_on_a_view_takes_a_name_only_where_trigger_names_are_database_wide`, `a_trigger_on_a_view_a_table_replaces_is_released_and_claimed_by_its_name`, `a_trigger_made_on_a_view_that_replaced_a_table_claims_its_name`, `a_trigger_name_is_made_again_while_a_table_replaces_its_view` (the names check) and `a_plan_that_swaps_a_view_for_a_table_releases_its_triggers_name` (the CLI plan) and `a_trigger_name_nobody_declares_but_the_file_holds_is_refused_before_a_plan_is_written`.

<a id="dec-3093-10"></a>

**DEC-3093.10. A trigger `UPDATE OF` a name that what it is on does not have is a finding of the rehearsal (#3093, #3017).** SQLite keeps such a trigger, creates it without a word and never fires it for that name, so no compile of a write says it. `validate` refuses one of a declared trigger on a table (DEC-3093.7) but has no view's columns: a view edit that renamed a listed column applied, and the next update of the view failed.

- The resolution reads the list of each stored trigger with the parsers the reader and `validate` use, and asks the columns of its table or view. `rowid`, `_rowid_` and `oid` count as there on a table and on a view, and absent on a `WITHOUT ROWID` table unless a column takes the name. A view's rowid cannot be read (`SELECT rowid FROM v` fails) and can be written: `UPDATE v SET rowid = 1` fires `INSTEAD OF UPDATE OF rowid` (measured).
- The rehearsal's update sets the columns only, so the body of a trigger `UPDATE OF` a rowid name is still not compiled, and a view whose only update trigger lists one is still answered `cannot modify`. [#3347](https://github.com/pongbiphang/pbps/issues/3347) holds that with the comparison key it needs: one finding for a write hides, behind a trigger broken before the plan, another the plan breaks.
- A name listed in two cases is one name: the engine keeps the list as written and compares without case, so it is one finding, under the spelling first written. Each stored trigger is read once for all the checks of a resolution, and a plan's verdict classifies each answer once.
- As every finding of the resolution, only one new after the plan refuses it, under the names the plan renames. One that was there before is a note. A finding is known by its trigger, so one that was inert excuses no other.
- `trigger:` stays `partly held` on SQLite in the support table: the bodies of triggers `UPDATE OF` a rowid name are not rehearsed (#3017, #3347). The names undeclared triggers hold, the other gap that row named, are [DEC-3093.8](#dec-3093-8)'s.
- A head that cannot be read makes the trigger's list unknown, whole. A view that does not resolve makes unknown each name its triggers' lists hold, and no other: a name a plan adds while it mends the view is new. What is unknown is neither clean nor new once it can be read.
- The limit: with `--no-rehearse`, and in a plan made offline, no view's list is read this way. What DEC-3171.1 refuses of a kept trigger stands.

Rejected:

- Holding the check to views. The one loop answers for a table too, and a table trigger nobody declares is not `validate`'s.

Pinned by `a_view_trigger_left_watching_a_column_the_view_lost_is_a_finding`, `a_rowid_name_watched_on_a_without_rowid_table_is_a_finding`, `a_watched_name_that_is_there_and_a_trigger_with_no_list_are_not_findings`, `a_name_of_the_rowid_in_a_list_is_not_a_missing_column`, `a_trigger_inert_before_the_plan_is_not_charged_to_it`, `the_list_of_a_trigger_on_a_broken_view_is_not_read_as_clean`, `only_the_names_listed_while_the_view_was_broken_are_unknown`, `the_resolution_reports_a_trigger_made_again_with_a_stale_name`, `a_name_listed_in_two_cases_is_one_finding_under_its_first_spelling`, `a_triggers_head_is_read_once_for_all_the_checks_of_a_resolution`, `the_verdict_of_a_plan_keys_the_findings_from_before_it_once` and `a_view_edit_that_leaves_a_trigger_watching_a_lost_column_is_refused`.

*Amended by [DEC-3347.1](#dec-3347-1): the rehearsal's update now also writes each rowid name, so the body of a trigger `UPDATE OF` a rowid name is compiled, a view whose only update trigger lists one is no longer answered `cannot modify`, and `trigger:` is `managed` on SQLite. A finding is known by its trigger and its owner.*

<a id="dec-2993-14"></a>

**DEC-2993.14. PostgreSQL states exact lifetimes only for generated expressions it can prove, and leaves the rest to the existing reader (#2993 slice 3 PR 1b).** DEC-2993.13 landed the core with no producer. PostgreSQL's generated columns are the first: `engine_effects::expressions` states their lifetime facts, and the dialect's `opening_bindings` reads which inputs each opening expression holds.

An expression is proved only when it is plain arithmetic over names and integers: parentheses, `+ - * / %`, bare or quoted names of columns on its own table that have a recorded owner and are not generated themselves. Anything else (a call, a cast, a literal, a comment, a decimal, a qualified name, an unterminated quoted name, a partition child's inherited column) proves nothing.

- **Proved.** A step that installs the expression starts its definition and binds it to each input's shape, the opening shape when the input keeps its type and collation, else the new one. Outside a `CREATE TABLE` it also requires the input to hold its name. A step that changes or drops the expression ends the opening definition; a drop or a retype of a column ends its shape. The opening read observes each proved opening expression with its bindings.
- **A last expression that reads a column the plan retypes or drops.** PostgreSQL refuses to retype or drop a column a generated expression still reads. DEC-1391.1 refuses such a plan by name at `plan --db`, and the connected cycle check refuses the rest. Facts about the consumer would refuse the same plans at offline `plan` in other words: a binding to a retyped input's new shape is a cycle that names columns by key, and an opening binding held across the retype or drop is refused as held. Until one judge explains every refusal (#3350), the producer states nothing about a consumer whose last expression (the new one, or the opening one the plan keeps) reads such a column: no release, no binding, and no opening read. Both sides ask one function about the same two snapshots, and read the last expression by its final names; the opening read takes the desired snapshot too (`Dialect::opening_bindings`) so it can. Any disagreement refuses a valid plan, as a held binding no step releases or a binding to a shape no step changes, so neither side draws the decision from other evidence (the plan's steps, a step's own text): those differ from the declarations wherever the differ normalizes, as for a renamed domain or a rename in the same plan. A consumer whose last expression stops reading the column keeps its facts, so its release still orders the retype or drop after it. Once #3350 lands this abstention goes. #3351 tracks making such a plan run by dropping and re-adding the column. An expression the plan keeps (its declared text unchanged, as the differ decides it) reads its opening owners, since the engine binds it by column and not by name; only a replaced expression reads by its final names. So a kept `a + 1` whose `a` the plan drops is left even when another column takes the name `a`.
- **Names reach slot replay.** The shape of a renamed input stands before and after the rename, so only its name tells a step that installs `x + 1` before `a` becomes `x` from one after it. Edges and the final check order names from the dialect's slot description, not from engine effects, so the producer adds each proved operand of a text an expression or column-add step installs to that description (`Dialect::expression_reads`). A text inside its own `CREATE TABLE` reads names the statement makes and adds none.
- **A definition starts only where its bindings are stated.** The complete-table recipe's placeholder (`NULL::type`) is a cast and never proved, so a declared text equal to it does not start the definition at `CREATE TABLE` and again at the `SET EXPRESSION` that restates it.
- **Not proved.** No binding is stated, and the opening read leaves the consumer out. Absent there is not unread (DEC-2993.13): it blocks no retirement, and the ordering the ranks and the generated-input releases already give stands for it, as before this change.
- **Address-qualified owners** (the explicit intermediate inputs of DEC-2298.9) get no facts, so a rebuild expansion keeps its current ordering and never meets the core's "no repair stage" limit through this producer.
- **Evidence a caller supplies wins** over the baseline model, so a rehearsal or a recorded plan is judged by the read it was proved against.

To tell these forms apart, the shared code tokenizer now returns closing parentheses, integers and arithmetic operators as their own tokens, and returns an unterminated quoted name as `Other`. The other scans look only for names, dots and opening parentheses, so the first three change nothing for them; the last affects only text the engine would refuse to parse.

Rejected:

- Proving through calls and casts by resolving their signatures. It needs the function and cast catalog this producer does not read; those expressions keep the existing reader, which orders them already.
- Stating facts about a consumer whose last expression reads a column the plan retypes or drops. They move DEC-1391.1's named refusal and the connected cycle refusal from `plan --db` to offline `plan`, as a cycle or a held binding named by key; #3350 decides the refusal's place and words for every producer at once.
- Reading an unproved consumer as `Unqueried`. With no scope it would block the retirement of every opening version (DEC-2993.13), and refuse valid plans the existing ordering handles.
- Reading the opening bindings from the live catalog. The model holds the declared text, and the core reads one evidence per run; a catalog read stays a later producer's choice.

Pinned by `the_generated_placeholder_leaves_final_to_set_expression`, `a_new_expression_reading_an_input_the_plan_retypes_states_nothing_about_it`, `both_sides_read_a_renamed_input_of_a_new_expression_by_its_final_name`, `a_kept_expression_whose_input_the_plan_retypes_is_left_to_the_existing_reader`, `a_declared_text_equal_to_the_placeholder_starts_its_definition_at_most_once`, `an_expression_naming_a_renamed_column_waits_for_the_rename_in_replay`, `both_sides_agree_on_an_input_whose_declared_type_text_changes_without_a_retype`, `a_proved_expression_change_rebinds_its_input_and_the_opening_read_names_it`, `an_expression_the_producer_cannot_prove_states_no_binding_and_is_not_read`, `only_operands_of_complete_local_expressions_are_proved` and `a_partition_column_without_a_recorded_owner_cannot_supply_an_input`.

<a id="dec-3347-1"></a>

**DEC-3347.1. The SQLite rehearsal keeps two kinds of fact about a write and a trigger, each by its own key, and infers nothing from one to the other (#3347).** One statement compiled by the engine compiles every trigger it fires, stops at the first it cannot compile and names none (measured: no error text carries a trigger's name). Two rounds of review of a design that guessed which trigger a failure belonged to found two more defects each, mostly in what the previous round had added (a failure shown through a sibling, an old failure that excused a new one of another key): they are the evidence that the guess is the defect, and the design below does not make one.

- **(W) a write that does not compile** is a fact about a statement. It is keyed by the relation (a table, a view, a shadow table or a virtual table), the kind of write (insert, delete, update) and, for an update, the one name it sets, and it names no trigger. It has three states: compiles (no item), fails (an item with the engine's words) and refused by the kind of the relation (no item): as a view, or, for a shadow or virtual table, `table <the owner> may not be modified` (a module with no way to write, `fts5vocab`, refuses every write; a shadow table does on a defensive connection), decided from the kind and the whole text naming the owner, so that a trigger of another table writing one is a failure. **That state is a fact about the outer relation only, and is decided from what is known and not from the engine's words alone**: the owner is a view, no `INSTEAD OF` trigger of it is fired by the statement (an update trigger is fired by a name it lists, or by any name where it lists none, a name of the rowid included: measured on a table and on a view), and the engine's whole text is `cannot modify <the owner> because it is a view` (a view named like the end of that sentence is another view's refusal). The same words name another view where a trigger's body writes a read-only view (on a table, or in an `INSTEAD OF` trigger of a view), and that is a failure the plan can cause. A view with a trigger whose head is not read cannot be told: its writes of that words are unknown, which is neither a failure nor a pass. A fourth state, unknown, is also a relation whose columns cannot be read (a view that does not resolve has no `table_xinfo`, and a virtual table whose module is not there has none either, decided from its kind), whose writes are then neither clean nor new once they can be read. A new (W) says that the write compiled before the plan and does not now, in the engine's words. **Absent reads as clean only for a write that was asked**: the resolution records which tables and which names an update sets were asked, whatever the answer, under the plan's renames. A write that fails now, was not asked before, and is on a table that was (a column the plan adds, a name of the rowid a rebuild adds) is **the plan's when a write of the same kind on the same table worked before the plan**: no write of that kind on that table, under the plan's renames, failed or could not be asked (a refusal by the view rule or by an unwritable module is a state and not a failure). A name that did not exist can only fail for something that mentions it, and an old trigger without a list would have failed the other names too, so what is left is a new trigger of the name, a dormant trigger (`UPDATE OF` a column that was not there) that the column wakes, or a new cascade into a broken trigger. It is told as a refusal on the engine's words and names no trigger (the isolation silences an old sibling of the same relation, so it cannot). Where a write of that kind already failed, or the table could not be asked, there is no answer from before to compare and it is told as a note. On a table the plan makes, all of it is the plan's. **A line is a table, a kind of write and the engine's words**: the columns an update sets, and the names of the rowid it sets (`rowid`, `_rowid_`, `oid`), share one line only when the engine gave the same reason, and the lines come in the order their first column was asked (measured: two unique parent columns, each cascading into a child whose trigger writes another missing table, fail with two reasons; one line told both under the first).
- **(T) a trigger that fails when it is alone** is a fact about one trigger, keyed by its name and the table or view it is on. Where a table has a failing (W) on a connection that may write, the triggers none of whose writes compiled on the schema as it is are asked alone (**fact A**: one statement compiles every trigger it fires, so a trigger fired by a statement that compiled is proven to compile, and is never asked alone). For them a savepoint makes each of them a **silent twin**: the same name, timing, event and `UPDATE OF` list on the same relation, no `WHEN` and a body that does nothing (`BEGIN SELECT 1; END`), so it fires for what it fired for and cannot fail. With them all silent it asks each (W) statement of the table once (the base state), then for each trigger drops its twin, makes the trigger again from its stored text, asks one statement it fires, drops it and makes the twin again; the savepoint is rolled back. The statement is the first one the trigger fires that compiles in the base state, so that the verdict does not depend on the order of an `UPDATE OF` list (a column whose update fails for a reason of its own, such as a cascade into another table's broken trigger, is passed over); where none does, the trigger is unknown. **Siblings are silenced, never removed.** Removing a view's `INSTEAD OF` triggers also removes what they make possible, since a view takes exactly the writes its triggers serve, and the answer of the engine then cannot be told from the removal's: three rounds of review (rounds 3, 4 and 6) each found a case where the answer was charged to the wrong trigger, or not charged to the right one, and each fix was a narrower guess about which of the two it came from. A twin makes the same writes possible, so there is nothing to guess. **A trigger that a compiled write fires is proven** (fact A above), cannot fail and is left as it is, with what it makes possible: only the unproven are silenced, which also keeps the cost to the triggers asked. A trigger whose head is not read is not unproven (no write is known to fire it) and is left as it is too: if it fails, the base state fails and the trigger asked is unknown, the conservative answer. A failure that the base state does not show names the trigger. A trigger whose statement fails with **every asked trigger silent** cannot be judged: it is unknown, neither clean nor new (a child with a key to a parent that is not there refuses every write of it with enforcement on). A table whose (W) all compile asks no trigger alone, because a trigger that fails alone makes every statement it fires fail.
- **Nothing is filtered into clean** (rounds 5 and 7 of the review; #3347). Both were one defect: a universe was cut to a subset, and what fell outside it read as clean (round 5: a write that was not asked before; round 7: the triggers of a shadow table, because the owners visited were the kinds `table` and `view`). Each earlier fix would have added a name to a list. The rule is that the **universe is iterated and nothing leaves it without a record**: every relation `PRAGMA main.table_list` gives is asked the same statements from its columns, whatever its kind (a kind decides how an answer is read, as for a view's refusal, and never whether it is asked), bar the engine's own `sqlite_*` relations, which no plan can create or put a trigger on (measured: `cannot create trigger on system table`; a forged row makes the file refuse to open). A relation that cannot be asked is an unknown write and its triggers are unknown, each by its name. Every stored trigger ends in exactly one of: **proven** (a compiled write fires it), **asked alone**, **unfired** (no asked write fires it, and the engine never does: a name its owner has no column of, told by the check of the lists, #3017, or a generated column, measured), or **unknown by its name**; on a connection that may not write, the unproven triggers of a failing owner are unknown by name, and whatever the owners' table still holds after the loop is unknown by name. A write to a virtual table compiles none of the triggers of its shadow tables (measured: `INSERT INTO ft` compiles with a broken trigger on `ft_content` and fails only when run), so a shadow table is asked by a direct write to it. Pinned by `no_stored_trigger_is_dropped_without_a_record`, which puts a broken trigger on every kind of owner, for every event, on a connection that may and one that may not write, and asks for its name in the answer. What is **silently clean**, and why:

  | Not asked or not read | Reads as | Why |
  |---|---|---|
  | defaults of shadow and virtual tables | clean | the module's own columns; the model has no such object, so no plan changes one |
  | foreign keys of views, shadow and virtual tables | clean | they have none |
  | the `sqlite_*` relations | clean | the engine's own; no plan changes one and no trigger can be on one |
  | an update of a generated or hidden column; of a rowid name on a `WITHOUT ROWID` table | no write | the engine cannot set it; a trigger listing only those never fires (measured), and one listing a name the owner has no column of is told by the check of the lists |
  | a trigger no asked write fires | unfired | as above |
  | triggers in `temp` or an attached database | not read | not in the file; the catalog names such objects, and a rehearsal's connection is a copy of the file |
  | a healthy owner's triggers | proven | its writes compiled, and a trigger that fails makes every statement it fires fail |
- **No inference.** The old and the new are compared each by its own key. A broken old trigger shows nothing about another, and a (W) that failed before shows nothing about a trigger. A new (T) suppresses the (W) lines of the same table, kind **and words**, for brevity only (a write that fails for another reason keeps its line): the (T) line is itself a refusal, so the suppression never turns a refusal into a pass. A condition about which trigger caused a failure that another shows must not be written; it is what the two rounds produced.
- **The set of statements is made of the columns alone, never of the triggers.** For every table and view: an insert, a delete, an update setting each writable column (a name at a time), and an update of each name of the rowid the table has (`rowid`, `_rowid_` and `oid` fire a trigger that lists the name and one with no list, and no trigger that lists other names, measured on a table and on a view; a view's rowid cannot be read, so it is set to `NULL`). A name that a column takes is that column's: a generated column named `rowid` shadows it and cannot be set. A `WITHOUT ROWID` table has no rowid names; the engine's own `sqlite_*` tables take no write of a user's and are not asked. A single-column update is enough to fire a trigger (measured with composite keys, and with generated keys through their inputs); a trigger `UPDATE OF` a generated column never fires. A set that depended on the triggers would make a trigger the plan creates appear only after, and so look new whatever it did. A write that leaves its table through a foreign-key action is covered by the parent's own delete and update: `ON DELETE CASCADE` and `SET NULL` compile the child's delete and update triggers, `ON UPDATE CASCADE` those of an update that sets a key column, `NO ACTION` and `RESTRICT` compile nothing of the child's; a failure there is told as the parent's write.
- **A statement is compiled, not run, and its `EXPLAIN` is not read.** `Connection::prepares` (pbps-db) compiles one statement and does not step it; it is the SQLite-only method, in the one file that names the driver, and takes and returns no driver type (DEC-2950.17, ARCHITECTURE constraint 9). Measured: the engine's compile is cheap, and what grew with the width was the output of `EXPLAIN`, about one row of eight values for each column of a statement that rewrites the record, each turned into a `Record` with a text. Ask one column at a time and that is quadratic.

| Schema (one resolution; a plan asks twice) | `EXPLAIN`, debug / release (ms) | prepare only, debug / release (ms) | the resolution before this change, debug / release (ms) |
|---|---:|---:|---:|
| 50 tables × 20 columns | 25.7 / 12.4 | 3.3 / 1.7 | 1.3 / 0.6 |
| 500 × 30 | 430.8 / 178.0 | 45.7 / 26.0 | 15.0 / 6.8 |
| 1 table × 2,000 columns | 1,874.9 / 753.4 | 37.7 / 27.2 | 1.8 / 0.9 |

  A healthy database costs, for each table, 2 + the columns + the rowid names statements, whatever triggers it has, and no trigger is asked alone, and it does not look at which write fires which trigger (that is done only where a write fails and the connection may write). A failing table costs, besides, when u triggers are unproven: one savepoint, a drop and a twin for each, its (W) once more, and for each a drop, a make, a drop and a twin: **2 + 6u schema statements, however many triggers the table has** (the removal this replaced cost 2 + n + 2u). Measured (Python, statement cache off): one asked trigger among 1,000 is 9 statements and 1.7 ms against 1,005 and 18.7 ms; with all asked it is 1.6 times slower (200 triggers: 56 against 35 ms). Every relation is asked, so each FTS5 table adds its shadow tables: **38 compiles, and about 0.08 ms in release (0.15 ms in debug) for each FTS5 table of two columns** (measured: 50 of them take 4.3 ms against 0.2 in release), with no schema statement; no filter by ownership is applied, since it would be a filter on what is asked. Which write fires which trigger is a scan of the trigger's list for each write: on one failing table of 2,000 columns with a trigger listing 1,000 names it takes 14.8 of 76 ms in debug and 1.5 of 40 ms in release, bounded by the column limit, and is not indexed. What a plan asked before it is renamed to the plan's names only for a write that fails and has no answer from before, and then once: a healthy plan does nothing. Measured on 500 tables of 30 columns: with 0, 100 and 1,000 renamed columns a healthy plan took 5.5, 13.0 and 134.7 ms in debug (1.7, 2.6, 29.3 in release) and now takes 0; a plan with a new broken trigger still takes 5.2, 12.6 and 132.1 ms in debug (1.7, 2.7, 28.9 in release), the rename lists being searched linearly, and is refused anyway.
- **Which callers can isolate** (`PRAGMA query_only` is read for it): the plan's `before` and `compare` on the scratch copy (`plan_session/sqlite.rs`) are writable. The transaction a **rebuild** opens (`PlanTransaction::open` and `commit`) asks through `ForeignKeysOff::enforcing` with `query_only` on (DEC-2950.25), which refuses even a schema change that is put back, so it asks (W) only: a new broken trigger beside an old broken one of the same statement is hidden there, and each trigger of a failing owner that no compiled write proves is **unknown by its name** (the failing write is still told, in the engine's words, and no verdict changes: an unknown trigger is neither failing nor new). The differ does not yet plan a rebuild, so the command line reaches this path only with a saved plan made by hand. A connection that was writable before the plan and is not after (or the reverse) could make a trigger new that is not; no plan makes that mismatch, and it is accepted.
- The isolation changes the connection's schema inside a savepoint that is rolled back on every way out, an error included (a guard whose drop rolls back and releases; the rollback that can fail is reported). Measured: the schema, its version and an open transaction's own rows are as found.

**Limits, stated.**

| Limit | Also master's |
|---|---|
| A write that failed before the plan and fails through more after it is not told again (a parent whose own trigger is broken, plus a new cascade into another broken child) | yes |
| On a connection that may not write, (W) only, and the triggers of a failing owner unknown by name: a new broken trigger beside an old broken one of the same statement is hidden. The new broken trigger of a column the plan adds is refused as a write and not named (no trigger is asked alone). Master keyed by the owner and the kind and refused the second | yes, and the second is new |
| A name the plan adds (a column, a name of the rowid a rebuild adds) is refused only when a write of that kind on that table worked before. Where one already failed, on any name, the new name's failure is a note, **even when a trigger the plan makes routes it into the old break**: the write failed before and fails through one more path, which is not told again, as for an existing name. A new trigger of it is still caught by (T) on a writable connection. Master said nothing here either | no |
| A nested trigger is told with the trigger it writes into (a trigger on `t` whose body writes `u` is named with a broken trigger on `u`): its write is where the engine stops. Only the triggers of the owner asked are silenced, so another table's broken trigger that a body fires is still met | no |
| A trigger whose head is not read (the tokenizer cannot) is left as it is when the others are silenced: if it fails, every asked trigger of its owner is unknown | no: new |
| A trigger on a shadow table (an FTS5 or RTREE table's) is asked by a direct write to the shadow table, which compiles on a connection that is not defensive, as every connection of this product is. On a defensive connection (`SQLITE_DBCONFIG_DEFENSIVE`) the engine refuses the write, which is the kind's refusal above, and the triggers of that table are unknown by name; no test sets that configuration (`pbps-db` has no way to), so that row is pinned by the read-only module only | no: new |
| A virtual table whose module is not there is an unknown write and has no trigger to ask; its columns cannot be read | no: new |
| A `TEMP` trigger is in `sqlite_temp_schema`, which is not read, and fires for a main table (measured): it is neither silenced nor named. A rehearsal's connection is a copy of a file, which holds none; the catalog names such objects | no: new |
| An upsert (`INSERT ... ON CONFLICT DO UPDATE`) compiles the table's update triggers and is not asked; `INSERT OR REPLACE` compiles no delete trigger and needs none | yes |
| A cascade is compiled only with foreign-key enforcement on | yes |
| A cascade is told as the write (`a delete from p ... no such table: main.gone`), never naming the child's trigger | master told the same by accident, now by design |
| A new table's write that does not compile and its default finding are two lines. The only non-trigger failure of a write that was made is a default; a `CHECK`, a generated column or a partial index calling a missing function is refused by the `CREATE` itself (measured) | n/a |

Rejected:

- Naming the failing trigger from the engine's text. None carries it.
- Inferring the owner of a failure from which writes fail (the design of the two rounds: `Reach`, a recheck of each trigger's statement with the siblings it fires, a bare check).
- One update setting every column, as a cheaper (W). It shares a failure among columns whose triggers differ and cannot tell which `OF` list a plan broke.
- A cap on the columns asked. It would be an unasked baseline.
- Isolating under `query_only`, or on a copy made inside the transaction. The copy's cost grows with the database.
- Removing the siblings and reading the engine's refusal of the owner as the removal's (fact B, rounds 3, 4 and 6), narrowed each time: by which write asks the trigger, by which siblings the body needs, by whether any sibling was removed. The last ("a sibling was removed") passes a plan whose trigger needs a trigger that is not there beside an unrelated sibling, which is refused by `a_new_trigger_of_a_view_is_refused_beside_a_sibling_that_does_not_serve_its_body`.
- Silencing every sibling, proven ones included: the same answers (13,711 asked triggers, no difference) at 2 + 2n + 4u statements.

Pinned by `a_trigger_already_broken_hides_no_other_trigger_the_plan_breaks`, `a_trigger_broken_before_and_after_is_not_reported`, `a_trigger_the_plan_mends_is_not_reported`, `the_same_holds_for_instead_of_triggers_of_a_view`, `a_view_the_plan_mends_excuses_only_the_triggers_it_had`, `an_old_break_under_one_name_excuses_no_new_break_of_another_trigger`, `a_table_at_the_column_limit_takes_a_new_trigger_on_any_list`, `a_view_edit_that_removes_a_column_named_rowid_leaves_an_old_break_old`, `a_view_trigger_whose_only_list_is_a_rowid_name_is_not_refused_as_a_view`, `a_new_trigger_of_a_rowid_name_with_a_broken_body_is_reported`, `a_trigger_whose_body_writes_a_table_with_a_broken_trigger_is_blamed_with_it`, `a_database_with_no_broken_trigger_asks_each_write_once_and_no_trigger_alone`, `a_wide_table_asks_each_column_and_reads_no_explain_output`, `a_failing_owner_asks_each_trigger_once_with_every_asked_trigger_silent`, `a_write_to_a_view_with_no_trigger_is_refused_in_the_words_the_probe_reads`, `a_new_trigger_on_a_table_that_writes_a_read_only_view_is_the_plans_break`, `an_instead_of_trigger_that_writes_another_read_only_view_is_the_plans_break`, `a_view_is_refused_only_the_writes_no_trigger_of_it_fires`, `a_trigger_is_asked_by_the_first_write_it_fires_that_compiles_with_every_asked_trigger_silent`, `a_column_the_plan_adds_is_not_a_write_that_worked_before`, `the_rowid_names_a_rebuild_adds_are_not_writes_that_worked_before`, `on_a_connection_that_may_not_write_a_new_column_with_a_new_broken_trigger_is_refused_by_its_write`, `a_renamed_column_was_asked_under_its_old_name`, `a_view_named_like_the_end_of_the_refusal_is_not_the_owner`, `a_view_with_a_quote_a_space_and_capitals_is_refused_by_its_whole_name`, `a_name_of_the_rowid_fires_a_trigger_with_no_list_and_one_that_lists_it`, `a_new_trigger_with_no_list_is_asked_by_a_name_of_the_rowid_when_no_column_will_do`, `a_trigger_a_compiled_write_fires_is_not_asked_alone_and_loses_no_sibling`, `a_trigger_on_a_shadow_table_is_rehearsed_like_any_other`, `updates_that_fail_for_different_reasons_are_told_each_with_its_own`, `a_new_trigger_stands_in_only_for_the_write_failing_in_its_words`, `what_was_asked_is_named_after_a_plan_only_for_a_write_that_needs_it`, `a_new_column_whose_update_a_new_trigger_routes_into_an_old_break_is_the_plans`, `two_new_triggers_into_an_old_break_are_one_refusal_and_no_trigger_is_clean`, `a_dormant_trigger_the_new_column_wakes_is_the_plans`, `a_cascade_the_plan_adds_into_an_old_broken_trigger_is_the_plans`, `a_new_name_beside_a_kind_that_already_failed_is_a_note_and_a_stated_limit`, `a_kind_refused_as_a_view_worked_and_a_table_that_could_not_be_asked_did_not`, `the_kind_of_a_table_the_plan_renames_is_read_under_its_new_name`, `on_a_connection_that_may_not_write_a_new_column_routed_into_an_old_break_is_refused`, `no_stored_trigger_is_dropped_without_a_record`, `a_relation_whose_columns_cannot_be_read_is_recorded_unknown_by_its_name`, `a_read_only_virtual_table_refuses_by_its_kind_and_a_trigger_that_writes_it_fails`, `a_view_trigger_that_finds_the_sibling_it_needs_is_clean_beside_an_old_break`, `a_new_only_trigger_of_a_view_whose_body_needs_a_delete_trigger_is_the_plans_break`, `a_new_trigger_of_a_view_is_refused_beside_a_sibling_that_does_not_serve_its_body`, `a_silenced_sibling_serves_only_the_names_it_listed`, `a_failing_owner_isolates_only_the_triggers_no_compiled_write_proves`, `a_new_trigger_whose_body_fires_an_old_broken_sibling_is_told_as_the_write`, `a_new_trigger_stands_for_its_write_of_the_same_table_and_kind_and_only_that`, `a_write_that_failed_before_is_old_under_the_names_the_plan_gave`, `a_trigger_that_could_not_be_asked_before_is_not_compared_and_not_new`, `the_writes_of_a_view_that_does_not_resolve_are_unknown_and_not_new_once_it_does`, `a_connection_that_may_not_write_asks_the_writes_only_and_changes_nothing`, `a_read_only_connection_does_not_charge_a_healthy_trigger_for_an_old_break`, `a_read_only_connection_cannot_tell_a_second_broken_trigger_of_one_write`, `an_update_or_set_null_action_that_reaches_a_broken_child_trigger_is_reported`, `the_writes_make_no_refusal_of_their_own_for_any_kind_of_key`, `a_cascade_failure_blames_no_healthy_parent_trigger_and_a_broken_one_is_named`, `the_isolation_leaves_schema_version_rows_and_the_transaction_as_found`, `an_error_while_isolating_still_rolls_the_savepoint_back`, `a_cascade_that_reaches_a_broken_child_trigger_is_reported_on_a_parent_with_an_insert_trigger`, `a_cascade_that_reaches_a_broken_child_trigger_is_reported_on_a_parent_with_no_trigger`, `a_trigger_listing_a_generated_column_named_rowid_and_a_real_one_is_asked_by_the_real_one`, `a_new_trigger_whose_body_fires_an_old_broken_trigger_of_another_event_is_the_plans_break`, `a_shadowed_rowid_name_in_a_list_is_skipped_for_the_next_name`, `a_cascade_through_a_generated_parent_key_is_reported_by_the_update_of_its_input`, `a_healthy_trigger_is_not_blamed_for_a_failure_that_goes_through_an_old_sibling` and `a_write_that_never_compiled_is_not_new_because_a_trigger_made_it_asked` and, through the command, `a_broken_trigger_does_not_hide_the_one_a_plan_breaks`; `Connection::prepares` by `prepares_compiles_a_statement_runs_nothing_and_says_what_the_engine_says`.

*Amended by [DEC-3379.1](#dec-3379-1): a write the rehearsal asked has one answer, and the verdict on a failing write is one `match`; a refusal as the view's own beside an unread trigger head is no unknown item.*

*Amended by [DEC-3379.2](#dec-3379-2): a trigger the rehearsal asked has one answer, and the verdict on a trigger that fails after the plan is one `match`; a trigger's finding is no item of the list of what does not resolve.*

<a id="dec-3379-1"></a>

**DEC-3379.1. A write the rehearsal asked has one answer, and the verdict on a failing write is one `match` over two answers (#3379, step 1: the writes).** Before this, one fact about a write was recorded four ways (a failed item, an unknown item of two key lengths, a set of what was asked, and absence) and read by seven readers, each of which had to agree on what the other recordings meant; the review of #3347 found a defect in that agreement round after round, each time on a narrower input. Now every write the rehearsal asks has one `Written` answer (`Compiled`, `Failed(words)`, `RefusedAsView`, `RefusedUnattributed`, `RefusedUnwritable`, `RelationUnreadable`), kept in an ordered `Book` of relations and looked up for a write that fails after the plan as it was **before** it, which is a `Before` (`Was(Written)`, `NameNotAsked(KindWas)` for a name the old database never asked, where `KindWas` says whether the writes of that kind all worked or some failed, `Served(Still)` for a write of a view that compiled, where `Still` says whether a trigger that served it is still on the view after the plan (`There(names)`, `Gone` or `Unknown`), and `NoSuchRelation`). `verdict(before, after)` is one exhaustive `match` with no wildcard arm, and it gives one of five tellings: the old break (`O`, said nothing), the plan's (`P`, a refusal), not compared (`N`, a note), no longer served (`L`, a note) or silent (`S`). A write that does not fail after the plan is silent whatever it was before, with the one exception of M5 below: what it became is told by its own finding (a view that cannot be read, a trigger that fails) and not by a write.

The lookup goes backwards, for a failing write alone: a name that is the `to` of a rename of the plan reads as its `from`; a name that is the `from` of one was renamed away, so what now bears it is a new thing; any other name is itself. The renames are indexed once, on the first write that fails, so a failing plan pays the renames once and a map lookup for each write, and not a scan of the renames for each (measured with 500 tables of 30 columns all failing before and after and 1,000 renames: the scan cost 136 ms in debug and 29 ms in release over the same plan with no renames, the index 9 ms and 2 ms). Names are compared without ASCII case, as SQLite does, and where two renames end in one name the first wins. A plan that breaks nothing looks nothing up (round 8: forward mapping of everything asked cost 64 ms in debug for one broken table among 500 tables of 30 columns and 1,000 renames, 17,000 parts named; the backward lookup of that table's 33 writes took 0.47 ms). What a relation answered is kept as a list in the order it was asked (the order of its columns), with an index by kind and name for the lookup, and not as a map keyed by name, because that order is what a user reads. The set of names asked has no order and is only asked whether a name is in it; the order a line lists names in is that of the answers, which is all a line is made of (a write that compiled is never listed).

A write a view refuses as its own is no failure, so the loop over the failures never reaches it, and a second loop does (`Book::refusals`). It looks at a view only where the view has a trigger after the plan and its triggers are **not the ones it had before** (each trigger by its folded name and its head, the body not counted: a trigger that changes only its body serves what it served), so a plan that changes no trigger of a view looks up no write of it, however many writes the view refuses. Measured by counts and not by time, with 50 views of one trigger each and three refused writes and three names of the rowid each: a plan that changes no trigger of any of them looks up 0 writes and compares the 50 lists; a plan that changes one view's trigger looks up that view's 6 refused writes and not the other 294. A view with no trigger after the plan is not looked at at all: whatever served its writes is gone, which is a drop. The line a user reads is a note at `plan` only (below).

<!-- verdict-grid -->
```text
before/after              Failed Compiled RefusedAsView RefusedUnattributed RefusedUnwritable RelationUnreadable
Was(Failed)               O      S        S             S                   S                 S
Was(Compiled)             P      S        S             S                   S                 S
Was(RefusedAsView)        P      S        S             S                   S                 S
Was(RefusedUnattributed)  N      S        S             S                   S                 S
Was(RefusedUnwritable)    P      S        S             S                   S                 S
Was(RelationUnreadable)   N      S        S             S                   S                 S
Served(There)             P      S        L             S                   S                 S
Served(Gone)              P      S        S             S                   S                 S
Served(Unknown)           P      S        S             S                   S                 S
NameNotAsked(AllWorked)   P      S        S             S                   S                 S
NameNotAsked(SomeFailed)  N      S        S             S                   S                 S
NoSuchRelation            P      S        S             S                   S                 S
```

Read the table by row (what the write was) and column (what it does after the plan). The `Failed` column says what a failure is told as, and one cell of the `RefusedAsView` column, `Served(There)`, is `L`, a note; the `RefusedUnattributed` column is `S` in every row, and the row `Was(RefusedUnattributed)` is `N` under `Failed` and `S` elsewhere; every other cell is `S`. The test `the_verdict_is_the_table_of_the_decision_record` reads this block and refuses a table that differs from the `match`, in a row, a column or a cell.

**Five decisions the maintainer made on the plan**, four of them verdict cells (M1, M2, M4, M5) and one (M6) about what is in the book, each with what a user reads. The identifiers are the plan's and are kept: the plan's M3 (`NameNotAsked(SomeUnreadable)`, a cell for a name beside a write refused while a trigger head was unread) went away with M1, which removed that state, so there is no M3 here.

- **M1, a view write refused beside a trigger whose head is not read.** The rehearsal used to push an unknown item for such a write, so a write refused as the view's own before the plan, and failing after it, was a note (`not compared`). The first version of this decision made it `RefusedAsView` whatever the heads, the plan's on every connection. **Amended 2026-12-10 (maintainer): it is the answer `RefusedUnattributed`, and the failure after it is a note again** (`Was(RefusedUnattributed)` × `Failed` is `N`), on every connection, as it was before #3379. **Counterexample, measured on SQLite 3.46.1** (`EXPLAIN`): `t(a, b)`, `v AS SELECT a, b FROM t`, and `CREATE TRIGGER u INSTEAD OF UPDATE ON v BEGIN INSERT INTO v VALUES (1, 2); UPDATE gone2 SET x = 1; END`. `UPDATE v SET a = 1` says `cannot modify v because it is a view`, and that is the body's own refusal (it inserts into a view no trigger serves), not the view's; after `CREATE TRIGGER i INSTEAD OF INSERT ON v ...` the same update says `no such table: main.gone2`. With the head of `u` read, the write is known to fire `u` and is `Failed` before and after (the old break, `O`). With it unread (stored with `IF NOT EXISTS`, which the reader does not parse), nothing says `u` fires, and a plan that only adds the healthy insert trigger was charged with a break that was there. **The narrowed reason**: the engine says "because it is a view" where no trigger serves the write, **or** where a trigger that serves it has a body that is refused so; with every head read the second is known not to be the case (a read head that fires makes the write compile or fail, a `Failed` answer), and only where a head is not read is it not known. So `RefusedAsView` is made only for a view whose triggers are all read; where one is not, the same words are `RefusedUnattributed`: neither the view's own nor a failure, and a plan is not charged with what failed behind it. **Lines that change from the first version**, measured on `origin/master` and on the head (R1 above; the plan's A4: unread `INSTEAD OF DELETE` trigger `dg` on `v(a)` and a plan that adds a broken `INSTEAD OF UPDATE` trigger `g`; a view with a read trigger `r ... UPDATE OF a` and the unread `dg`, and a plan that adds a broken `INSTEAD OF UPDATE OF b` trigger): on a connection that may not write, the update line is `an update of \`v\` (setting ...) does not compile: no such table: ...` as a note, as on `origin/master`, and not `... does not compile after the plan, though it did not fail before it: ...` as a refusal; on a connection that may write the reviewer's case is the same note (it was a refusal), and A4's trigger line stands for the write's, as before. The plan's A5 (a new column and a trigger of it, beside an unread head) is the plan's on both, as on `origin/master`: the name is new, so no answer about the refusal beside the unread head is asked. **Not changed**: a view with no trigger or with every head read keeps the collapse (`RefusedAsView`), a plan that drops the unread trigger says nothing, and a plan that changes nothing says nothing. **How it fits with M5's note**: `Served(Unknown)` is the other side of the same unread head, a write that *compiled* and whose server cannot be named; it says nothing when it is refused after. `RefusedUnattributed` is a write that was *refused*, and it is silent after too, in every row: a note says that a trigger no longer serves a write and that the view now refuses it as its own, and with an unread head on the view the second half is not known. Neither covers the other (different answers before the plan), and both are one rule: **where a head is unread, nothing is told that rests on what it does**. The test that pinned the unknown item (`a_view_trigger_whose_head_is_not_read_asks_no_write_on_a_guess`) pins the answers.
- **M2, a write refused as unwritable before and failing after.** `Was(RefusedUnwritable)` × `Failed` is the plan's: the table that took the place of a read-only module's table is the plan's own, and what fails on it is the plan's. It was never silently old.
- **M4, a hidden or generated column made ordinary.** It was not asked before (nothing can be set on it), so it is `NameNotAsked`, a note beside a kind that failed and the plan's beside one that worked, as for any new name.
- **M5, a write that worked and is refused as the view's own after the plan.** *Amended 2026-12-10 (maintainer): the half about an edit is a note.* A plan that **drops** the trigger that served the write declares it, and the write stays silent (`Served(Gone)`). A plan that **changes** a trigger so that it no longer serves the write is told by a note (`Served(There)` × `RefusedAsView` is `L`): `INSTEAD OF UPDATE OF a, b` cut to `OF a` leaves the update of `b` compiled before and refused as the view's own after, and the trigger is still there. Measured on the engine in 16 cases, and `origin/master` says nothing of any of them. What a trigger is, for this: its folded name on the same view. One that moved to another view, or was made again under another name, is a drop and an add (a trigger's identity is its relation and its name, and a rename is a drop and an add), so it is a drop. The line, with every name through `Escaped` and no word of the engine's: `an update of \`v\` (setting \`b\`) is refused after the plan, though the view took it before it: the plan changed the trigger \`u\` so that it no longer fires for it`; one line for a view, a kind of write and a set of triggers. A trigger that still serves the write and is broken is the plan's. **Two stated limits, both silent**: a trigger dropped and made again under another name with a narrower list (the maintainer's N4) is a drop and an add and says nothing; and a write served by a trigger whose head the reader cannot parse (N7) says nothing, because a note must name the trigger and this one cannot be named (`Served(Unknown)`, which is neither there nor gone). **Told at `plan` only**: the rehearsal of a rebuild's transaction at apply computes the same lines and does not print them, because a plan the product makes carries no rebuild yet (the tests hand-write one, `HandRebuild` in `flow_sqlite`), so a note there could not be pinned by one.
- **M6**: an unreachable `sqlite_*` relation is `NoSuchRelation` and is not in the book.

**N12, a stated limit (#3427): a new name beside a kind whose answers were unattributed refusals is charged to the plan.** `KindWas` counts only a failed answer, so a kind whose answers were `RefusedUnattributed` is `AllWorked` for a name the plan adds, and a failure there is the plan's (`NameNotAsked(AllWorked)` × `Failed` is `P`), as on `origin/master`. Two measured cases (SQLite 3.46.1, the same lines on `origin/master` and on the head, on a connection that may write and one that may not). **Where it is right** (the plan's A5): a view with an unread `INSTEAD OF DELETE` trigger `dg`, a read `INSTEAD OF INSERT` trigger `ig` whose body writes a missing table, and a plan that adds a column `b` and an `INSTEAD OF UPDATE OF b` trigger of it that inserts into the view: `an update of \`v\` (setting \`b\`) does not compile after the plan, though it did not fail before it: no such table: main.gone`. The plan's own trigger is the route into the old break, and the refusal stands. **Where it is wrong** (the review of `5596caa16`): `v AS SELECT * FROM t` with an unread `INSTEAD OF UPDATE` trigger `u` (no list) whose body inserts into `v` and writes the missing `gone2`, and a plan that adds a column `c` and a healthy `INSTEAD OF INSERT` trigger. The update of `a` is a note (`... (setting \`a\`, \`rowid\`, ...) does not compile: no such table: main.gone2`), and the update of `c` is a refusal (`... (setting \`c\`) does not compile after the plan, though it did not fail before it: ...`), though `u` serves every update and the break is its own body, written before the plan; with the head read both are notes. The table cannot tell the two apart: both are `NameNotAsked(AllWorked)` × `Failed`, and what separates them (whether the failing chain goes through an unread head or through a trigger the plan adds) is not something `Written` knows. Treating such a kind as not all-worked would make the second a note and the first a note too, which loses the plan's own refusal (measured: the round 10 test fails and nothing else). It is one class with the other findings of an unread head, and its answer is the design of #3427, not a change here. Pinned as it is by `a_new_name_beside_an_unread_head_refusal_is_charged_to_the_plan_even_for_an_old_break`.

**What is not absorbed.** The stated limit of round 9 stays: a new name beside a kind that had some failure (`NameNotAsked(SomeFailed)`) is only a note, because what failed before may be the name's own reason. The trigger half of the rehearsal (what a trigger tells, the isolation of a trigger alone, the trigger items of the findings) was left unchanged by this step and is the subject of [DEC-3379.2](#dec-3379-2), the second step of #3379.

Pinned by `the_verdict_is_the_table_of_the_decision_record`, `a_table_that_differs_from_the_verdict_is_found`, one test for each answer (`a_write_that_compiled_is_answered_compiled`, `a_write_that_failed_is_answered_with_the_engines_words`, `a_view_write_no_trigger_serves_is_answered_refused_as_a_view`, `a_write_to_an_unwritable_module_is_answered_refused_as_unwritable`, `the_writes_of_a_relation_that_cannot_be_read_are_answered_unreadable`, `a_name_that_was_not_asked_carries_what_its_kind_did`), `an_unread_head_leaves_the_refusal_unattributed_and_the_serving_trigger_failing`, `a_view_write_refused_beside_an_unread_head_is_a_note_when_it_fails_after`, `a_break_that_an_unread_trigger_hid_behind_the_views_words_is_not_the_plans`, `a_healthy_unread_head_beside_a_refused_write_says_nothing`, `a_dropped_unread_trigger_is_declared_and_says_nothing`, `a_view_with_one_head_read_and_one_not_attributes_only_what_the_read_one_serves`, `a_view_with_every_head_read_keeps_the_refusal_as_the_views_own`, `a_new_name_beside_an_unread_head_refusal_is_charged_to_the_plan_even_for_an_old_break`, `the_round_10_case_is_refused_on_every_connection`, `a_table_that_replaces_an_unwritable_module_is_the_plans_own`, `a_generated_column_made_ordinary_is_a_new_name`, `a_name_renamed_away_and_taken_over_is_a_new_thing`, `a_write_that_does_not_fail_after_the_plan_says_nothing`, `a_view_trigger_the_plan_edits_so_it_no_longer_serves_a_write_is_told_by_a_note`, `a_dropped_trigger_leaves_the_writes_it_served_unsaid`, `of_two_triggers_that_served_a_write_the_note_names_the_one_that_stayed`, `a_trigger_changed_to_another_event_is_told_and_one_made_again_under_another_name_is_not`, `a_trigger_is_the_same_by_its_folded_name_on_the_same_view`, `a_view_made_again_is_told_only_where_a_trigger_is_made_again_narrower`, `a_write_served_by_a_head_that_is_not_read_is_not_told`, `the_writes_a_trigger_stops_serving_are_one_line_for_one_set_of_triggers`, `the_names_in_the_line_are_escaped`, `a_plan_that_changes_no_view_trigger_looks_up_no_write`, `a_view_trigger_the_plan_cuts_is_noted_and_one_it_drops_is_not` (in `flow_sqlite`), `the_lines_keep_the_order_things_were_asked_in` and `a_healthy_plan_looks_nothing_up_however_many_renames_it_has` and `the_renames_are_indexed_once_however_many_writes_fail`.

<a id="dec-3379-2"></a>

**DEC-3379.2. A trigger the rehearsal asked has one answer, and the verdict on a trigger that fails after the plan is one `match` (#3379, step 2: the triggers; #3422).** [DEC-3379.1](#dec-3379-1) gave the writes one answer and left the triggers as they were: a trigger's finding was an item of the list of what does not resolve, `Failed` for a trigger that fails alone and `Unknown` for one that could not be asked, and **everything else was absence**: a trigger a write that fires it proved, one that compiled alone, one no asked write fires (dormant), one of a healthy owner that was never asked. Absence was also what a trigger the plan makes, moves or takes the name of was. The readers (the exact key of the finding, the front match of the unknowns, the forward mapping of every part of every finding through the renames, the set of writes a trigger's line stands for) each agreed with the recording by luck of the same three states. Now every trigger the rehearsal asks has one `Triggered` answer: `Worked` (nothing asked of it failed: a write that fires it compiled, it compiled alone, or no asked write fires it), `Failed(words)` (it does not compile with its siblings silent) or `Unknown` (it could not be asked), kept in the `Book` of DEC-3379.1 in the relation that owns it, with the list of that relation's triggers, so that a trigger the relation did not have is `NoSuchTrigger` and not an absence read as "worked". A trigger that fails after the plan is looked up as it was **before** it, which is a `BeforeTrigger` (`Was(Triggered)` or `NoSuchTrigger`), by the backward lookup of DEC-3379.1 (the owner through the plan's renames, the trigger by its folded name); a trigger no relation of the listing owns (a hand-edited schema) is kept by its owner and name and answers `Unknown`. `verdict_of_trigger(before, after)` is one exhaustive `match` with no wildcard arm and gives the same letters as DEC-3379.1: **a trigger that does not fail after the plan is silent** whatever it was, because what cannot be asked after is said by its relation's own finding, and what works says nothing.

<!-- trigger-grid -->
```text
before/after   Failed Worked Unknown
Was(Worked)    P      S      S
Was(Failed)    O      S      S
Was(Unknown)   N      S      S
NoSuchTrigger  P      S      S
```

The test `the_trigger_verdict_is_the_table_of_the_decision_record` reads this block and refuses a table that differs from the `match`, in a row, a column, a cell or the width of a row. **No cell is new: every one is what the code told before this entry**, measured by running the new answer and the old finding side by side in the same run, until the old was deleted: over the whole suite of `pbps-sqlite` (609 comparisons of a trigger that fails after a plan, on both kinds of connection) and over 19 scenarios of renames, moves and unread heads, **there was no disagreement in a verdict, a line, the order of the lines or the set of writes a trigger's line stands for**. What changes is where it is recorded.

**What the maintainer decided (2026-12-10), each with what a user reads:**

- **Dormant reads as worked, and the plan that wakes it is charged.** A trigger no asked write fires (it lists a name its table has not) is `Worked`; a plan that adds the name and so wakes a trigger with a broken body is refused, as before (`a_dormant_trigger_the_new_column_wakes_is_the_plans`). On a healthy owner nothing is computed about which write fires which trigger, which is all a database with no broken trigger costs.
- **A trigger's identity is its relation and its name**, as for DEC-3379.1's M5: one moved to another table, or made again on a table that took the name of a renamed one, is a new trigger and the plan's, and a trigger broken before and after on the same relation under the same name is old whatever its words (#3016).
- **`Unknown` has no reason.** A head the reader does not parse, a relation that cannot be read, a connection that may not write, a relation that refuses writes by its kind, a trigger no write can judge and a trigger no relation owns are all one answer with one verdict (a note), because no cell depends on which. **The seam with #3427 is here and in `Written::RefusedUnattributed` / `NameNotAsked(AllWorked)`** (DEC-3379.1, N12): this entry adds no reason to either and changes no arm of either, and a rule #3427 chooses is a row of one of the two grids.
- **D1, the lines keep their place.** A trigger that fails alone is told between the lines of the views and defaults and those of the update lists and foreign keys, where its finding stood in the list; the writes follow. A plan that breaks a trigger and a trigger's update list says the trigger first, as before (`a_trigger_line_keeps_its_place_among_the_findings`).
- **D2, a stated limit (the class of #3427): the same break can be told twice, a note and a refusal.** A trigger whose head was not read before the plan and that fails after it (the plan makes it again, read) is `Was(Unknown)` × `Failed`, a note; a write of a column the plan adds, which it fires and which fails with the same words, is `NameNotAsked(AllWorked)` × `Failed`, a refusal. Both are told on a connection that may write (`t(a)`, an unread `AFTER UPDATE OF c` trigger with a broken body, a plan that adds `c` and makes the trigger again); where a trigger cannot be asked alone only the write is told. With the head read it is `Was(Worked)`, the trigger's line is the refusal and the write's is not told. The outcome is a refusal either way, and what the user reads twice is one break. Not changed here: it is the unread head, and #3427 answers it. Pinned as it is by `an_unread_head_beside_a_woken_trigger_tells_one_break_twice_and_a_read_one_once`.
- **#3422.** A view's triggers are compared by their folded name and their folded head (the event, the timing and the folded, sorted `UPDATE OF` names), as DEC-3379.1 says: a plan that makes a trigger again in another case, or respells its list, changes nothing a write is served by and looks up no write.

**What is not changed.** The statements of the isolation of a trigger alone, in the same order (`ISSUED` is pinned), which is the code a rule of #3427 that compiles with the unread triggers silenced would reuse; the update lists of triggers (`update list of trigger`), the views, the defaults and the foreign keys, which keep their items and their front match (#3352); the public surface (`resolution`, `compare`, `failing`, `is_empty`, `new_since`, `not_compared`, `unserved`).

**The cost rule holds for triggers:** a plan that breaks nothing looks no trigger up, however many renames it has (`a_healthy_plan_looks_no_trigger_up_however_many_renames_it_has`), and one that breaks a trigger looks up that trigger once, by the one index of the renames.

**What a line names, and what a table keeps of its triggers (#3458, review 1).** SQLite stores the spelling of a trigger's `ON` clause in `tbl_name` (`ON MYTABLE` against `CREATE TABLE MyTable` records `MYTABLE`). Measured on `origin/master`, every line told of a trigger that fails alone (the refusal, the line of what already fails, and the note) names the relation as the catalog spells it (`MyTable`), as the lines of its writes do; only the update-list finding names the trigger's spelling, and it is not told from the book. The book keeps the relation's own name, so the lines say what master said, and the folded name stays what a link and a lookup compare. **Only a view keeps `Trigger` values** (the head, cloned, folded and sorted, which say what served a write and which writes a plan stopped serving): a relation holds `Option<Vec<Trigger>>`, `None` for a table, so no head of a table's trigger is built, and none can be read as an unread head. Every relation keeps the folded names of its triggers, which is all `trigger_was` needs. Pinned by `a_trigger_line_names_its_relation_as_the_catalog_spells_it` and `a_table_trigger_is_kept_by_its_name_and_builds_no_head`, the second by a count of the `Trigger`s built.

Pinned by `the_trigger_verdict_is_the_table_of_the_decision_record`, `a_trigger_table_that_differs_from_the_verdict_is_found`, `a_trigger_that_worked_or_was_not_asked_is_answered_worked_and_one_that_fails_alone_failed`, `a_trigger_that_could_not_be_asked_is_answered_unknown_whatever_the_reason`, `a_trigger_no_relation_owns_is_answered_unknown_and_is_found_by_its_owner_and_name`, `a_trigger_is_looked_up_under_the_names_the_plan_gave`, `a_trigger_line_keeps_its_place_among_the_findings`, `an_unread_head_beside_a_woken_trigger_tells_one_break_twice_and_a_read_one_once`, `a_healthy_plan_looks_no_trigger_up_however_many_renames_it_has`, `a_view_trigger_made_again_in_another_case_or_respelled_is_no_change`, `a_trigger_line_names_its_relation_as_the_catalog_spells_it`, `a_table_trigger_is_kept_by_its_name_and_builds_no_head` and the tests of DEC-3347.1 that name a trigger (they read the answer and not the item), among them `a_trigger_broken_before_and_after_is_not_reported`, `a_trigger_that_could_not_be_asked_before_is_not_compared_and_not_new`, `a_trigger_the_plan_mends_is_not_reported`, `a_new_trigger_stands_for_its_write_of_the_same_table_and_kind_and_only_that`, `no_stored_trigger_is_dropped_without_a_record` (which also asserts the answer of each, `Worked` for the dormant trigger only) and `a_dormant_trigger_the_new_column_wakes_is_the_plans`.

<a id="dec-3438-1"></a>

**DEC-3438.1. `AlterModule` says how it reaches the object, and every decision about that change reads it there (#3438).** The plan carries `edit`: `Replace`, where the new declaration takes the old one's place and what is bound to the object stays, or `Rebuild`, where the object is dropped and created again. The differ sets it from `Dialect::module_edit` (PostgreSQL `Rebuild`; SQL Server, whose emit is `CREATE OR ALTER` for every module kind, and SQLite `Replace`), and ordering, the grant restatement of `diff_roles` and the `PUBLIC` decision of a routine read it from the change.

- **Why on the change.** `Dialect::rebuilds_modules` answered for a whole plan, so two edits of one plan could not be reached differently, and the answer was not in what the checksum covers. It is removed, with the plan-wide `ModuleEdits` argument the operation builders took; no behaviour changes, because every edit an engine's differ builds still carries that engine's one answer.
- **The scheduler still asks the dialect.** It picks the route of a whole deployment before it has a change to ask, so it asks `module_edit`. A change that differs from its engine's answer has to revisit that choice.
- **A saved plan's `edit` is checked, not believed.** An emitter performs one edit per engine whatever the change says, so admission refuses an `AlterModule` whose `edit` is not `module_edit`. Under another label a matching checksum would approve a PostgreSQL routine as replaced, owing no `PUBLIC` decision, while its SQL still dropped and created it. Since DEC-3438.2 the one other edit admitted is a `Replace` of a module the dialect can have proven, which `apply` checks again. Such a `Replace` must be the plan's only change of that module: the catalog checks of a rebuild leave out what is replaced by its identity, so a rebuild beside it would run unchecked.
- **SQLite stays `Replace`** although its emit drops and creates the view or trigger. `Replace` there is an ordering classification, the answer `false` of `rebuilds_modules`: both statements are one operation, and no grant, comment or dependent's identity is bound to either. It is not a promise that SQLite keeps what is attached: an `INSTEAD OF` trigger on a view is dropped with the view (measured in review). `view_dependents` (`pbps-sqlite/src/catalog/inventory.rs`) finds such a trigger at `plan --db`. A declared one is put back by the plan, and an undeclared one refuses the plan, so nothing attached is lost silently.

<a id="dec-3438-2"></a>

**DEC-3438.2. A PostgreSQL routine is replaced only on the proof of a scratch that holds the recorded state (#3438).** With a resolver entry selected and rehearsal on, `plan --db` lowers the recorded state on that entry, and for each edited function or procedure runs the emitter's own `CREATE OR REPLACE` under a savepoint. An accepted candidate stays, so the next is judged beside it. A refused one is rolled back and its reason goes into the plan's findings (`plan.module-rebuild-kept`). Accepted ones reach the differ as `Hints::replaceable`, which writes `edit: Replace`.

- **Why its own run.** The resolver's scratch is compiled from the desired declarations, where replacing the new text with itself proves nothing, and the resolver runs only when a binding question is open (DEC-1515.1). This costs one more scratch build per plan with a candidate.
- **Type review comes first.** Building the recorded state runs its SQL, a type's input routine included, so a plan whose type routines await review is proved nothing and keeps the rebuild (DEC-2181.2).
- **The limit that follows.** A new body that needs something the same plan creates or changes is refused on the recorded state and the routine is rebuilt. Applying the rest of the plan first would make the order depend on the edit and the edit on the order.
- **Acceptance alone is not a replace.** `CREATE OR REPLACE` takes the signature from the definition: a changed argument list adds a second routine, or rewrites a sibling overload with every OID left as it was. So the row version (`ctid` with `xmin`) of every routine under the name is read, on the scratch and again at `apply`, and only the replaced routine's may move. `xmin` alone does not move where the transaction had already written the row. A new body that uses what already depends on the routine is kept a rebuild too, and refused by `apply`: no environment built from nothing could create the pair.
- **One command, and everything that needs the routine.** The statement is sent by native command, on the scratch and at `apply`, so a declaration carrying a second statement, which `validate` lets through, is refused before it runs (DEC-2520.1). What "already depends on it" means is every reverse `pg_depend` edge followed to the end, a trigger's and a policy's apart, and not the walk that finds stored dependents: a domain's default stores nothing, and what uses the domain still needs the routine.
- **A rebuild still wins.** A routine that reads what the plan drops or rebuilds, a module rebuilt around an enum, and one rebuilt only to rebind are rebuilt whatever was proven. The first is found by the dependency read of the plan itself, repeated until no replaced routine holds a module that goes.
- **`apply` asks again, under the lock.** A hand-edited plan passes admission, so before the statement the stored dependents and the restated ties are read from the target, and after it that the routine alone was written and closed no cycle. Another session's write to a sibling's row in between refuses the apply too. A staged plan carries a replace in the step's own transaction. The reads are not serialized against another session (#3562): a dependent committed between the second read and `COMMIT` is not seen, and an extension tie committed between the first read and the statement is dropped with both reads agreeing with the plan.
- **No saved plan changes its meaning.** No earlier build writes or admits a PostgreSQL `Replace`, so every plan that exists keeps every check.

Pinned by `a_proven_edit_replaces_the_routine_in_place`, `an_edit_the_scratch_cannot_prove_keeps_the_rebuild`, `apply_refuses_a_replace_the_target_no_longer_allows`, `a_staged_replace_asks_the_target_again`, `apply_refuses_a_replaced_body_that_closes_a_cycle`, `a_pending_type_review_asks_no_scratch`, `a_staged_replace_refuses_a_body_that_closes_a_cycle`, `the_second_ask_follows_a_row_the_transaction_already_wrote`, `a_probe_leaves_the_scratch_catalog_as_it_was`, `a_proven_routine_is_replaced_and_every_other_one_keeps_the_dialects_edit`, `saved_admission_holds_postgres_to_the_edits_it_performs`, `saved_admission_refuses_a_second_change_of_a_replaced_module` and `saved_admission_refuses_a_restatement_no_statement_would_write`.

<a id="dec-3438-3"></a>

**DEC-3438.3. What holds a value computed by the old body keeps the rebuild, and so does anything the walk has no rule for (#3438).** The walk follows `pg_depend` backwards from the routine, through routines, aggregates and views. A CHECK of a table or domain, an index, an exclusion constraint, a stored generated column, a partition key and a materialized view are stored results. A column or domain default, a policy, a view, a trigger and a `BEGIN ATOMIC` caller are computed when used. Expression statistics only steer the planner, so the plan advises `ANALYZE` (`plan.module-replaced-analyze`) and replaces.

- **Why the default is to rebuild.** A catalog class the walk does not list keeps today's behaviour, which is correct if slower. Treating it as free would leave a stale value with no error.
- **Why not the walk of a rebuild.** That walk asks whether a dependent can be restored and stops at what it cannot. This one must continue through an aggregate to the routine and the CHECK behind it.
- **A CHECK added by the same plan is no dependent.** It goes on after the replace and judges the rows with the new body.
- **What has no edge is not seen.** A CHECK that reaches the routine through a PL/pgSQL or string body records nothing in `pg_depend`, as for every other decision that reads it.

Pinned by `the_replace_walk_classifies_every_dependent` and `a_check_added_with_the_edit_judges_with_the_new_body`.

<a id="dec-3438-4"></a>

**DEC-3438.4. A replace writes `DEPENDS ON EXTENSION` again, and what was not measured is rebuilt (#3438).** `CREATE OR REPLACE` keeps the owner, the ACL and the comment and drops the extension tie (measured on 16 and 18). The plan records the ties on the change (`restate`), the emitter writes them after the statement, and `apply` refuses when the target's differ. A routine with `SUPPORT` or a non-default `ROWS`, a member of an extension, and a procedure that is `VARIADIC` or `LEAKPROOF` or whose argument modes or `COST` change are rebuilt: a replace of each has not been measured. A procedure takes no `COST` of its own, so the cost the proof compares moves with its language (measured on 16 and 18).

Pinned by `a_proven_replace_drops_nothing_and_restates_the_extension_tie`.


<a id="dec-3427-1"></a>

**DEC-3427.1. The rehearsal reads the head of a trigger whose stored text has `IF NOT EXISTS`, `TEMP` stays unread, and the model reader's subset is unchanged (#3427, step 1).** DEC-3379.1 and .2 answer an unread head with `RefusedUnattributed`, `Served(Unknown)` and `Unknown`, and state three limits that follow from it (N7, N12 and D2). The question was whether an unread head has to exist. It does not for a catalog the engine wrote: the bundled library stores neither `IF NOT EXISTS`, `TEMP` nor a schema prefix (`the_schema_table_keeps_a_trigger_from_its_name_to_its_closing_end`), so an unread head exists only in a catalog edited with `PRAGMA writable_schema`, or whose `sql` is NULL.

- **What the engine loads from an edited row** (the bundled library, a view with the trigger edited and the file opened again; each row fired the trigger): `IF NOT EXISTS` in any case with comments or line comments between any two words, `TEMP`, `TEMPORARY`, `TEMP` with `IF NOT EXISTS`, a trigger named `temp`, `temporary`, `key`, `"if"`, `"select"`, `"a.b"` or `[a.b]`, `WHEN`, `FOR EACH ROW`, `UPDATE OF` with quoted names. It refuses the file at open for `main.u` and `IF NOT EXISTS main.u`, for the bare names `if`, `not` and `exists`, and for `UPDATE OF` with no column. No other shape the engine loads was found that the head reader gave up on.
- **What is read.** `stored_trigger_head`, and nothing else, skips an `IF NOT EXISTS` after `TRIGGER`: the three words in a row. Measured on the bundled library with the row's name set to the name the text reads: `IF NOT EXISTS if`, `IF NOT EXISTS "if"`, `"if"` and `IF NOT EXISTS AFTER ...` (a trigger named `AFTER`) load; a bare `if` is refused when the file is opened. So a run of the three words is never the name of a trigger the engine loads, and the texts that load read as names. Eight lines.
- **What is not read: `TEMP` and `TEMPORARY`.** The engine loads and fires such a text from the main catalog, but the isolation of a trigger replays stored text, and the replay of `CREATE TEMP TRIGGER ig ...` makes a temporary trigger that the isolation's own `DROP TRIGGER main."ig"` does not reach (measured on the bundled library: the rehearsal failed with `no such trigger: main.ig` once the head was read). So such a trigger stays unread and is answered as DEC-3379.1 and .2 say of an unread head, which the tests of those answers still reach.
- **The model reader keeps its subset** (`catalog/text.rs`: `IF NOT EXISTS`, `TEMP` and a schema prefix are not stored): a catalog with such a trigger still reports it as unread with its warning, pinned by `a_trigger_whose_text_disagrees_with_the_catalog_is_left_out_with_the_reason`.
- **What it changes, on a catalog edited with `IF NOT EXISTS` only** (the tests of #3427 in `rehearsal/tests.rs`, each compared with the same catalog as the engine wrote it): the issue's first case, an old break behind a trigger that serves every update, is a note and not the plan's, on a connection that may write and on one that may not; its second case, the plan's own new trigger as the route into the break, is still refused; a healthy head beside a write nothing else serves is the view's own refusal, so a plan that breaks that write is refused where it was a note; a plan that cuts a trigger so that it no longer serves a write is told where it was silent (N7); the break told twice (D2) is told once.
- **Cells of DEC-3379.1 and .2 and what they depend on.** The answer for an unread head is no longer reached by a catalog with `IF NOT EXISTS`. It is still reached by a `TEMP` text (the old tests of those answers edit a row to `CREATE TEMP TRIGGER`, which the isolation never replays: only a trigger with a read head is dropped or replayed) and by a stored `sql` that is NULL, so no cell, answer or limit is removed here: deleting them is a second step that waits for the maintainer.

Pinned by `a_hand_edited_triggers_head_is_read_with_its_if_not_exists`, `the_issues_first_case_is_not_the_plans_beside_a_head_the_catalog_was_edited_to_hide`, `the_issues_second_case_is_still_the_plans_beside_a_head_the_catalog_was_edited_to_hide`, `a_head_read_from_an_edited_catalog_answers_as_one_the_engine_wrote`, `one_break_beside_an_edited_head_is_told_once` and `a_temp_text_in_the_main_catalog_stays_unread_and_the_rehearsal_does_not_fail`.

<a id="dec-3557-2"></a>

**DEC-3557.2. The creation order reads each definition once per fold, and finds the names it holds by lookup (#3557).** `creation_order_with` asked `references_in` of every module about every other, and each ask read the whole definition again: N modules cost N² lexes of a definition (15.5 s at 3,000 views, offline). The rules are not restated. `references_in` still answers what a definition mentions, and `Mentions` (in `module.rs`) is that same answer read once into sets: the `schema.leaf` triples with no dot beside them (DECISIONS 239, #2436) and the bare names with no dot beside them, with whether any spelling was delimited (a reserved word counts only so, DECISIONS 316). A module is then looked up only among the modules whose name is a word its code holds, which cannot miss one (both forms need the leaf as a name token) and which the candidates' own checks then decide by the rules that were there: the overload sibling exclusion (DECISIONS 212), `bare_rank` and the nearest schema (DECISIONS 317), `depends_on:` and a trigger's target, and the three folds that re-ask only what a cycle left (DECISIONS 245). The ready rounds of the Kahn loop count the needs a module still waits for instead of testing every pending module's whole set each round; a round places the same modules in name order. A reader must not undo two things for tidiness: the index is of *words under the fold being asked* (a fold narrower than the first changes which words are equal), and the ready set is taken at the start of a round (a module released by a placement waits for the next round, which is the order the plan has always had).

Pinned by `the_indexed_edges_are_the_pairwise_edges_over_the_family` (3,000 generated sets of modules, three rule sets, all three folds, all modules pending and a subset, against the old pairwise function kept in the test module), `the_order_is_the_order_it_was_over_the_family_chains_and_cycles` (the whole order against the old rounds, with a chain and a ring) and `a_definition_is_lexed_once_per_module_and_not_once_per_pair` (the count of lexes: one per module, whatever each definition names). Measured offline on SQLite, release: 3,000 views 15.5 to 19.5 s before and 0.29 to 0.62 s after; 12,000 views 1.0 s. The plans are byte-identical.

<a id="dec-3187-1"></a>

**DEC-3187.1. The end-of-plan check also asks each view with double-quoted strings off, and tells only what is new after the plan (#3187).** Marks: [M] measured on the bundled engine, [C] read from code. A SQLite view keeps its text when a column it names is dropped. [M] A view `SELECT "b" FROM t` stayed `SELECT "b" FROM t` over `CREATE TABLE t (a integer)`, `SELECT * FROM v` returned the string `b`, and the plan, `apply`, `verify` and the next `plan` all passed. [M] The same view spelt `SELECT b` is refused by the end-of-plan check (DEC-3587.1) with `no such column: b`. [C] The check selects from each view of the database with the connection's own setting (`rehearsal::resolution_with`), under which a double-quoted word that names nothing is a string, so the quoted spelling resolved. This follows DEC-3171.1, which asks a kept trigger the same question through `prepare_authorized` ("a trigger's body and a view's are resolved when the write is compiled, under the setting in force then"), and DEC-3587.1, under which every SQLite plan transaction takes the end-of-plan check, with the rehearsal off as well. `crates/pbps-sqlite/src/rehearsal.rs`, `crates/pbps-db/src/sqlite.rs`. The choices below follow those decisions and are not new ones.

- **The question.** [C] A view that resolves under the connection's setting is asked once more with double-quoted strings off (`Connection::prepares_without_quoted_strings`: a compile and nothing stepped). A refusal there is a finding of its own kind, `view (quoted word)`, told with the words of a view that cannot be selected from, which are the engine's (facts, no route: DEC-3540.1). A view that fails the first question is told as before and is not asked the second.
- **Only a failure new after the plan refuses.** [C] `classified` keys a finding by kind and name, as it does the others, so a view that fails the strings-off compile before the plan and after it is not the plan's. [M] A view `SELECT "zz" AS k FROM t` with an `ADD COLUMN` planned beside it: the output of `plan --db`, `apply`, `verify` and the next plan is the same with and without the change, checksum aside.
- **Only a view that read every name before the plan.** [C] `Resolution` keeps the views that resolved with strings off; a finding of this kind about any other view (one the plan creates, or one broken before it) is not told. [M] Without this, a plan that created a view with `"label"` as a string was refused, which three existing tests showed.
- **No new note.** [C] The finding of this kind has no line in `Resolution::failing` and does not count against `Resolution::is_empty`, so a plan over a view that holds a string on purpose prints what it printed.
- **Where each kind of text stands.** [M] A dropped quoted name in a check, an index predicate or key and a generated column is refused by the engine's own `DROP COLUMN` (`should this be a string literal in single-quotes?`), so no string results there. [M] A column default cannot name a column. [M] A trigger is rewritten to `'b'` by the drop and keeps working as a string; that is DEC-3171.1's and DEC-3165.1's. A view alone is neither rewritten nor refused.
- **The engine's words.** [M] With strings off the message for the quoted case is `no such column: "b" - should this be a string literal in single-quotes?`, where the unquoted case says `no such column: b`; the refusal carries both as the engine says them.
- **The setting is put back.** [C] The method reads `DQS_DML`, turns it off for one `prepare`, and sets it back on every return path, the error of the compile included; it takes `&self`, since a resolution is asked of a shared borrow, and sets no authorizer. [M] The unit test reads the setting after a refusal, after a success and with it off from the start.
- **The apply.** [M] A plan made with `--no-rehearse` for the issue's case is written; `apply` is refused in its transaction, rolled back, with `Apply failure recorded as ledger entry #2`, as the unquoted case is. An offline `plan` (no `--db`) is a preview and `apply` refuses it as not applyable.

Not covered:

- A plan made offline is not refused when it is made: the check needs the database, and the plan is not applyable.
- A view that holds both a deliberate string and a quoted name the plan drops. [M] The engine's first message names the string, before and after (`no such column: "zz"`, then `"b"` once the string is gone), and the comparison is by kind and name, not by words, so it cannot tell them apart. A drop beside a view that holds a double-quoted string is refused by DEC-3165.1 in any case, since the drop rewrites the string.
- A plan that edits a view that read every name so that it holds a double-quoted string on purpose is refused as if the word were a dropped name: the engine's message and the comparison cannot say which it is. Single quotes mend it.

Rejected:

- A second question for views in `stale.rs`. It would refuse an offline plan earlier, and costs the base and result bookkeeping for kept views and a wording of its own.
- Asking only with strings off. A view that holds a string on purpose would be told on every plan.
- Reading the view's text for quoted words. DEC-3171.1 rejected the scan.

Pinned by `a_view_that_keeps_a_quoted_name_the_plan_drops_is_refused_and_not_turned_into_a_string`, `a_view_whose_quoted_word_was_always_a_string_is_planned_and_applied_without_a_note`, `a_quoted_name_a_plan_drops_from_under_a_kept_view_is_the_plans_break`, `a_quoted_word_that_was_always_a_string_is_no_finding_and_no_note` and `prepares_without_quoted_strings_refuses_a_quoted_name_that_is_nothing_and_restores_the_setting`.

<a id="dec-3341-1"></a>

**DEC-3341.1. A recording that leaves out what the database lacks records only the `depends_on:` edges its own objects bind, and an edge the binder finds anything wrong with is not recorded (#3341).** *Read from code:* `snapshot` and `baseline` each built a snapshot from the managed read-back with the missing tables, roles and types taken out of the schema and the identities, and then set `object_deps` to the whole declared annotation set (`Annotations::wire`); the next plan asks `Registry::validate` to bind the recorded set against the recorded schema and identities (DEC-2469.6, `Contract::of`), so an edge whose owner or target the snapshot lacks is refused there. *Measured on SQLite, a file with no engine, on the binary built from master:* a table with `depends_on: ["module::main.a"]` over a view, `baseline --db <empty file>` and then `plan --db` exited 1 with "unknown dependency owner: table::main.t", "unknown dependency target: module::main.a" and "1 change(s) cannot be expressed"; `snapshot --force` did the same; a view declared to depend on a view (module to module) was not refused on that route. *Measured:* with the table held and a declared check or index of it absent from the database, the annotation naming that part as owner or as target was recorded and the next plan was refused with "the dependency part is not declared: check::main.t.ck" (`MissingPart`), for `baseline` and `snapshot --force`; so a list of the kinds that mean "absent" was too narrow. *Measured:* neither command checks the declared annotations (`validate` does): a self-dependency, a part no declaration holds and a two-edge cycle were recorded as declared. *Measured, and the reason a defective edge is not kept:* after `baseline` recorded a self-dependency or an edge to a part no declaration holds, `plan --db` refused with "the declarations have 1 problem(s)..." from the declarations alone; the user then removed the `depends_on:` line, `validate` passed, and `plan --db` was still refused (exit 1, "the dependency owner lists itself: table::main.t", "1 change(s) cannot be expressed") because of the recorded edge, until a second `baseline` recorded 0 edges; master behaved identically. *Chosen, so:* `Annotations::wire_held(schema, ids)` asks the binder (`Registry::validate`, one edge alone, base spelling, the snapshot's schema and identities) once per edge and records the edge iff it finds nothing wrong, whatever the kind of finding and whatever the declarations say; no list of kinds and no second ask. *Read from code:* a duplicate owner is refused by `Annotations::wire`, from which it starts, and a finding between edges (a cycle) needs more than one edge, so an ask about one edge does not see it. *Measured, left as it is:* a two-edge cycle (table to view and view to table) is recorded with both edges on this binary and on master; `plan --db` then refuses for the declarations; after one edge is removed, `plan --db` is still refused because of the recorded cycle ("the dependency declarations close a cycle ...") until a second `baseline`, which records the one edge left. *Chosen:* the unit is the edge, as the binder judges each pair; *measured by `the_binder_names_only_the_unbound_target_of_a_partly_held_annotation`:* for one owner with two targets of which one is unknown, the binder names only that target and binds the held pair alone, so a partly held annotation keeps the pair it can bind. *Chosen:* the declared annotations stay in the files and the recording says what it left out, as `report_missing` says the tables, types and roles it leaves out: one warning naming the count and each `owner -> target`, true for every kind of finding, with no advice. *Read from code:* a recording with no annotation returns two empty sets before an identity or a registry is built (`PlanNames::of` begins with `IdsFile::validate`), pinned by `a_recording_with_no_annotation_builds_nothing`, which gives `wire_held` an identity file `validate` refuses; no time is claimed. *Measured:* an identity tree `validate` refuses (a table uid with a column's prefix) is refused by `baseline` and `snapshot` when the tree is read, before this point, so no user sees that early return. *Read from code:* `bootstrap` records after creating the whole declared schema into an empty database, `apply` records the plan's own edges after its steps ran, and the staged checkpoint already keeps only the edges `Registry::contains` finds in the schema it records (`dependency_hints_for_schema`); none of them records an edge beside a snapshot that left out a declared object, so none calls the helper. *Measured on SQLite:* `bootstrap` of the same project, then `plan --db`, printed "No changes." Pinned by `a_recording_leaves_out_an_edge_to_a_part_the_database_lacks` (owner and target side, check and index, both commands), `a_recording_does_not_keep_an_edge_defective_as_declared`, `a_recording_of_a_database_without_the_objects_records_no_edge_to_them` and `a_recording_of_a_partly_held_annotation_keeps_the_pair_it_can_bind` (the next plan creates what is declared and the plan after the apply is "No changes."), `a_recording_of_a_database_holding_both_objects_still_records_the_edge` (the negative), and the `recorded_edges3341` live cases on PostgreSQL 16 and 18, which are not run here.
