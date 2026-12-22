# Connections and drivers

The connection seam, the two drivers, TLS, and how database errors are reported.
Part of the [decision record](../DECISIONS.md), which says how to add an entry
here.

<a id="decision-21"></a>

21. **`pbps.yml` names the env var, never the connection string** (`url_env:`),
    and nothing prints one: `db::redact` reduces it to server/database and
    degrades to a placeholder rather than echoing what it could not parse.

<a id="decision-193"></a>

193. **`DbError` reports the server's error code as text.**
    `server_error_number() -> Option<u32>` was the one place `pbps-db` held a
    T-SQL shape under a neutral name: PostgreSQL's SQLSTATE is five characters
    that may be letters (`42P01`), so a `u32` could never carry the second
    engine's answer, and every caller comparing against it would have been
    written against the first engine's. It is `server_error_code() ->
    Option<String>` now, and the single caller compares against `"208"`. Owned
    rather than borrowed because this driver hands back a number and the error
    holds no string for a `&str` to borrow from (ADR-0014 §1). Landed ahead of
    the PostgreSQL crate, with 194 and 195, so that crate's diff carries only
    what is new.

<a id="decision-225"></a>

225. **`Conn` becomes an enum over two drivers — not a trait object, not a type
    parameter.** ADR-0014 ruled out deciding *how* while there was one real
    driver ("the useful abstraction is the one drawn from two implementations
    that both exist"); this is the second, so the deferral ends. Measured on
    `4abb917`, the enum leaves all 22 `pbps-mssql` functions that take
    `conn: &mut Conn` untouched. A trait object needs `async fn` in a
    dyn-compatible trait, which Rust has not got — so hand-rolled boxed futures
    or a new dependency, to abstract over exactly two implementations that both
    live in this workspace. Generics spread a type parameter across those 22
    functions and everything calling them, and the dialect is a runtime value
    out of `pbps.yml`, so the dispatch would only move to the CLI. The enum is
    also what `Param` chose in this same file, for this same reason, before
    there was a second driver.

    The cost is the `FromColumn` blanket impl: two of them, one per driver,
    overlap and coherence refuses them. The closed set that replaces it is
    `&str`, `i32`, `i64`, `i16`, `u8` and `bool` — **from the compiler, not
    from reading the source.** Counted by eye it looked like three, because
    `bool`, `i16` and `u8` reach the seam through `get(&row, "max_length")`
    with the type inferred from the struct field and never spelled at the call
    site. The set is not engine-neutral either: `u8` is SQL Server's `tinyint`,
    and PostgreSQL's arm refuses it rather than inventing a conversion.

    ADR-0007 decision 5's "exactly one file" becomes **one file per driver**:
    `pbps-db::mssql` names `tiberius`, `pbps-db::postgres` names
    `tokio_postgres`, and nothing else in the workspace names either.
    `DbError::Driver` stops carrying one driver's error type and carries text
    plus an optional code, so the seam's own error names no driver.

<a id="decision-228"></a>

228. **One rustls crypto provider in the tree, and the connector names it
    anyway.** Asking for `ring` while `tiberius-ng` resolves `rustls` with its
    own default compiled **both** providers in. rustls then cannot determine a
    process-level provider and **panics** — not errs — the first time a
    `ClientConfig::builder()` runs, which is inside a connection, where the
    seam has no way to report it. Nothing caught this: it builds, it lints, and
    `cargo deny` is green; the PostgreSQL live suite hit it on its first
    connection to a real server, which is the argument for that suite existing
    before there is a dialect to test.

    So the PostgreSQL TLS stack takes `aws-lc-rs`, the one already in the tree,
    and `pbps-db::postgres` builds its config with `builder_with_provider`
    rather than the process default — the same shape `tiberius` uses on the
    other side of the seam. One provider makes the ambiguity impossible; naming
    it makes a future second provider unable to change which one this connector
    uses, or to reintroduce the panic.
    uses, or to reintroduce the panic.

<a id="decision-229"></a>

229. **The connection seam dials one TCP endpoint, and refuses every string
    that means anything else.** `Conn::connect` opens the socket itself, which
    is what keeps `Connect` and `ConnectTimeout` two errors instead of one
    (ADR-0014 §3) — so it has to choose a host and a port, and libpq strings can
    name things that choice cannot honour: a Unix socket path, a `hostaddr` the
    driver would dial while `host` is what TLS checks, or several hosts to try
    in turn. Each of those is now a `BadConnectionString` that says which.

    It was a silent fallback to `localhost:5432`, with a comment claiming the
    connection would then "fail to connect saying so". It would not: a machine
    configured with a Unix socket is exactly the machine with a server on
    `localhost:5432`, so the fallback **succeeded**, against a different
    endpoint under a different authentication method. Supporting these properly
    is a feature and belongs to whoever needs it; guessing is not the smaller
    version of it.

<a id="decision-231"></a>

231. **`target_session_attrs` is reproduced at the seam, not refused and not
    dropped.** `Config::connect` runs a `SHOW transaction_read_only` probe
    *after* the handshake; this seam calls `connect_raw` — which is what keeps
    the three connection failures three (ADR-0014 §3) — and inherits none of
    it. Dropped silently, a string saying "never a writable primary" would have
    got one and run DDL on it.

    Reproduced rather than refused, unlike `hostaddr` and multiple hosts in 229,
    and the difference is which failure each choice risks: refusing
    `target_session_attrs=read-write` would refuse a string that works, and
    refusing a valid input is the one thing this project's review rules put
    first. The probe is fifteen lines and needs nothing new.

    It gets its own `DbError::WrongSession`, because it is the one connection
    failure that is not about *reaching* a server — `cannot reach {addr}` would
    be false, and the fix is a different server rather than an open port. That
    does not make ADR-0014's three into four: those three are how a socket can
    fail, and this is a server that answered.

    What the seam still drops is in issue #113: `keepalives`, `tcp_user_timeout`
    and `connect_timeout` are applied by the driver's own `connect_socket` and
    by nothing here. Left there rather than fixed with this one, because
    honouring them needs a new dependency and refusing them refuses strings that
    work — a choice, not a bug fix.
    work — a choice, not a bug fix.

<a id="decision-232"></a>

232. **Opening the socket is one function, shared by both drivers, and it gives
    every resolved address a chance inside one budget.** `TcpStream::connect(host)`
    resolves the name and tries the addresses **in turn**, returning the last
    error, so a timeout wrapped around it bounds the *whole loop*: one address
    that drops packets spends the entire budget and a healthy second address is
    never tried. A dual-stack endpoint whose IPv6 address is black-holed is the
    ordinary case of that, and reporting a server that is up as unreachable
    refuses work — the failure this project's review rules put first.

    `open_socket` resolves first and tries each address itself. The budget is
    divided as it is spent — each attempt gets what is left over how many
    addresses are left — so the total is still `CONNECT_TIMEOUT` however many
    there are, an address that refuses at once hands its share to the rest, and
    the last one gets the remainder. Fixed shares would make a slow-but-
    answering server fail behind a dead one, and a full budget each would make
    `CONNECT_TIMEOUT` mean *N* times what it says.

    A refusal from some address outranks the clock. `Connect` names something
    with a fix the reader can act on, and only when no address answered at all
    is this the dropped-packets case that `ConnectTimeout` describes.

    In `pbps-db` itself rather than in either driver, because "there is a
    network" is this crate's (ARCHITECTURE) — and because the defect was on both
    sides of the seam. `pbps-db::mssql` had the same line, and fixing only the
    engine under review is how a shape becomes a second finding.

    The tests build the black hole out of a listening socket whose accept queue
    is full, and take the address list and the budget as parameters: resolution
    order is the operating system's, and a test that depends on it passes or
    fails by luck. What is *not* pinned by a failing test is the resolution half
    on its own — a hostname resolving to two addresses this test controls is not
    portable (`localhost` is one address on some machines and two on others), so
    the loop is pinned and the resolving is read.

<a id="decision-234"></a>

234. **A TLS stack is built only when the connection may use one, and ALPN is
    offered only for direct SSL.** Two halves of the same mistake: doing TLS
    work that the connection string has already ruled out, and not doing the
    TLS work it asks for.

    Building the stack reads the host's certificate store, and `tls()` refuses
    when that cannot be read — deliberately, because a trust store that failed
    to load is not an empty one. Under `sslmode=disable` that refused a
    connection over certificates it was never going to look at, on exactly the
    minimal image SPEC §11.3's single static binary is for. `connect` now
    branches, and the disabled path hands the driver `NoTls`.

    The other half is ALPN. **Measured on PostgreSQL 18.6**: a direct SSL
    connection that offers no ALPN is refused — `received direct SSL connection
    request without ALPN protocol negotiation extension` in the server log —
    while the TLS handshake itself *completes*, so the failure lands after it
    and reads as the connection dropping rather than as a protocol requirement.
    Neither `tokio-postgres` nor `tokio-postgres-rustls` sets it, so
    `sslnegotiation=direct` could not connect at all. Offered only for `Direct`,
    because the `SSLRequest` negotiation the default uses asks for none and
    libpq offers none there either.

    Both are pinned by unit tests over the parsed config rather than by the live
    suite. The suite's server has TLS off, as CI's does, and giving it a
    certificate this client trusts is its own piece of work; what is measured
    here was measured with `openssl s_client` against the same image and is
    written down above rather than asserted.

<a id="decision-417"></a>

417. **The connected seam is a `match` on the connection's driver in
    `pbps-cli`, and the answers it routes are `pbps-db`'s types.** Step 10 of
    Phase 5 (#85) had to remove `dialect()`'s refusal of `postgres`, and the
    refusal was the least of it: `pbps-cli` named `pbps_mssql` at every
    connected call site — the ledger, the catalog, the rename impact, the
    edition, `doctor`'s permission read — 206 times, so the CLI *was* the SQL
    Server implementation with a `Dialect` bolted on for the pure half. Two
    shapes were weighed for the seam.

    A trait in `pbps-dialect` was the obvious one and is not possible:
    `pbps-db` already depends on `pbps-dialect` for `TransactionFraming`
    (ADR-0014 §2), so a trait method taking a `Conn` is a dependency cycle.
    And it would have bound the pure half — `validate`, offline `plan`, which
    take only `pbps-dialect` — to the connection crate, for the benefit of the
    other half. The engines therefore keep their connected work as free
    `async fn`s over `pbps_db::Conn`, as ARCHITECTURE already said, and the
    CLI's `engine` module routes to them: one function per question, an
    exhaustive `match` on `Conn::driver()` in each, native `async fn` with no
    `dyn` and no new dependency. A third engine is a compile error in every
    one of those functions until it has an answer for each, which is the same
    completeness a trait gives, in the place the engine's author would look.

    **The types moved to `pbps-db`, beside the ledger's, for the reason the
    ledger's are there** ("one definition each, filled by whichever engine").
    `Pulled`, `Unexpressible`, `Limitation`, `UnmanagedModule`, `Catalogued`,
    `Misspelt`, `Spellings`, `RowsError`, `RenameTarget`, `Referrer`,
    `ImpactReport`, `ImpactError`, `GrantTargets`, `DataDemand` and the
    `doctor::Ask` were each defined twice, and the pairs had drifted:

    ```text
    Pulled          mssql +unmanaged_modules       pg +limitations (both now)
    Catalogued      pg +key_collation
    RenameTarget    mssql +Module
    ImpactReport    pg +carried
    Spellings       mssql Vec<RowConflict>         pg Vec<String>
    Limitation      mssql IntrospectionLimitation  pg Limitation
    ```

    Each is one struct now, with the union of fields, and every field one
    engine never fills says so on the field — `unmanaged_modules` is empty
    from PostgreSQL because that pull *leaves out* what it cannot hold and says
    so in `warnings`, `carried` is empty from SQL Server because text carries
    nothing, `Module` is never built by PostgreSQL's target builder and is
    refused by name by its `rename_impact`. They could not have gone to
    `pbps-dialect`: `RowsError` and `ImpactError` wrap a `DbError`, and the
    same cycle applies. Each engine re-exports them under its old paths, so
    its own code and tests did not move.

    What stayed with the engine is what only the engine can spell: `Held`,
    `Gap` and `Securable` (a gap's securable is rendered in that engine's
    `GRANT` spelling, `OBJECT::[dbo].[t]` against `TABLE "app"."t"`, so the
    seam hands the CLI the rendered text), the rename-target policy (only
    SQL Server asks the drop side of a module rename through the impact query;
    PostgreSQL answers it in `modules`), `truncate_reason` (UTF-16 units on
    one, characters on the other), and PostgreSQL's `key_collations`, which
    its `misspelt` now reads itself rather than trusting a caller to have
    asked — the collation is the one input to the spelling check that is the
    catalog's, and a caller that forgot it got the database default without a
    word (DECISIONS 148).

    **An engine-only question is answered by name on the other engine, never
    with an empty answer.** `capabilities` on PostgreSQL is a fact —
    `edition: None` means one edition, `supports_online: true` because every
    release the emitter targets builds an index `CONCURRENTLY` — and a read
    that failed is the `Err`, so `doctor` cannot confuse the two.
    `edition_verdict` refuses nothing there for the same reason. The four role
    questions (`names_alike`, `principals_holding`, `role_members`,
    `role_owned_securables`) *refuse* on PostgreSQL, citing 211: each exists
    to clear a `CREATE ROLE`, `RENAME ROLE` or `DROP ROLE` that dialect never
    plans, so an answer would be one to a question nobody asked, and "none"
    would be the empty answer this tool refuses everywhere else. The schema
    spelling question (142) got a PostgreSQL implementation because it *can*
    be asked there honestly: a quoted identifier is compared byte for byte, so
    `App` and `app` are two schemas and never two spellings, and the query
    answers presence — measured, the present name comes back as itself, the
    upper-cased one as absent.

    What the seam taught, recorded here because the third engine will read
    this before any code (SPEC §12): the `pbps_mssql` rename-target builder
    never received 407's table-name mapping, so on that engine a column rename
    on a table the same plan renames is asked about under a name the catalog
    does not have yet, and `OBJECT_ID` answers NULL — an empty impact report
    for a rename that has referrers. That mapping landed separately in 416
    and is preserved in the engine's `rename_targets` function here.
    PostgreSQL's pull keeps no
    unmanaged-module inventory, so an object it leaves out is invisible to
    `unmanaged: error` as well as to the plan; PostgreSQL's `doctor` does not
    yet ask about the rights a `data:` block or a `role:` grant needs, and the
    seam hands them over so that the day it does no caller changes; and the
    PostgreSQL-only connected checks initially left unwired — `roles::missing_roles`,
    `rename_evidence`, `drop_blockers`, `unsupported_permissions`,
    `modules::before_a_rebuild` — were reached only by that crate's live suite.
    Follow-ups track them; the review fixes in 419–420 wire role-rename
    evidence and module rebuild checks into the CLI. The first thing the seam
    taught that *was* this step is 418: the first end-to-end `bootstrap` on
    PostgreSQL was refused by the engine's own pull, and the CLI now says
    where each catalog read runs.

<a id="decision-434"></a>

434. **The PostgreSQL seam honours the socket-tuning parameters 231 left open,
    rather than refusing them.** `keepalives`, `keepalives_idle`,
    `keepalives_interval`, `keepalives_retries`, `tcp_user_timeout`,
    `connect_timeout` and `load_balance_hosts` were each neither applied nor
    refused — the shape PITFALLS calls "a
    comment that describes a check the code does not make", one level down: no
    comment even claimed a check here. Refusing them, the other honest option
    231 named, was rejected because every one of them is a string that
    connects and works today; refusing a valid input is the failure this
    project's review rules put first (issue #113).

    `DbError::ConnectTimeout`'s message was `"...did not answer within {}s...",
    CONNECT_TIMEOUT.as_secs()` — the constant, interpolated at every call site,
    not a field. The moment a connection string can set its own budget that
    becomes a false statement: an operator who asked for `connect_timeout=10`
    and waited 10 seconds would be told the seam waited 30. So the variant
    gained an `after: Duration` field carried per instance — required to keep
    the message honest once `connect_timeout` is a real input, not a
    convenience added for its test. That field is new to this branch, and so
    was a bug in it: a first draft reported `connect_any`'s own reduced
    sub-budget (`budget` minus whatever `open_socket`'s DNS resolution had
    already spent) rather than the original request, which — because
    `Duration::as_secs()` truncates rather than rounds — read a whole second
    short of the true budget even for a numeric address resolving in
    microseconds. The live suite caught it on this branch's first run
    (`29.999979671s` reported where the string asked for `30s`); the fix
    reports `budget`, the total the caller actually asked for, rather than the
    remainder one sub-step of it was left holding.

    `socket2` and `rand` are new direct dependencies of `pbps-db`, and cost
    nothing `cargo deny` had not already priced: both are already resolved in
    the tree at the versions named here — `socket2` through `tokio`'s own
    `net` feature, `rand` through `tokio-postgres`'s `postgres-protocol` — so
    this adds an edge to an audited node rather than a new one. `cargo deny
    check` stayed clean before and after, with no new duplicate-version
    warning. `socket2::SockRef::from(&tcp)` sets keepalive, and
    `tcp_user_timeout` where the platform honours it, on the socket
    `pbps_db::open_socket` already opened, after `open_socket` returns and
    before `connect_raw` takes it — the same place `set_nodelay` already
    runs, for the same reason: these are socket properties, not session ones.
    `rand::seq::SliceRandom` shuffles the resolved address list before
    `connect_any` tries any of it.

    `keepalives` and `keepalives_idle` are applied unconditionally once
    keepalive is on, because `Config`'s accessors cannot tell "the string set
    this" from "nobody said" for either of them — applying whatever the
    accessor returns is correct in both cases, the same value `Config::connect`
    would have used. `keepalives_interval` and `keepalives_retries` are
    applied only when `Some`, under the identical `#[cfg]` platform exclusions
    `tokio-postgres`'s own `keepalive.rs` uses — copied rather than invented,
    because a platform set either wider or narrower than the driver's stops
    being parity with it. `tcp_user_timeout` is the one exception to "honour":
    `TCP_USER_TIMEOUT` does not exist outside Linux, so a request for it
    elsewhere is refused by name (mirroring `tokio-postgres`'s own
    `#[cfg(target_os = "linux")]` for the same option) rather than silently
    dropped — the one parameter of the seven where "honour here, refuse there"
    is coherent, because the missing thing is the OS feature, not pbps's
    support for it. That refusal runs in `Conn::connect_as` on the parsed
    `Config`, beside `endpoint`'s own `hostaddr`/multi-host/Unix-socket
    refusals and before `open_socket` is ever called — not inside
    `apply_socket_options`, where a first draft of this fix put it. A review
    of this PR caught the difference: on a platform that cannot honour
    `tcp_user_timeout`, a connection string naming it and pointed at an
    unreachable endpoint would have dialled first and reported the network
    failure — `Connect` or a `ConnectTimeout` that spent the whole budget —
    instead of the named configuration refusal this paragraph promises. A
    string this build will not accept is refused without a network round
    trip, the same rule `endpoint`'s own refusals already follow, not only
    when the parameter happens to be one `open_socket` never touches.

    `connect_timeout` is a **ceiling**, not a default: `CONNECT_TIMEOUT`'s own
    doc comment calls it "short enough that a pipeline blocked by a firewall
    reports it while someone is still watching" — an operational bound pbps
    enforces for itself, stated unconditionally, not "the default when the
    string doesn't say". A request at or below 30s is honoured exactly, fed
    into `open_socket`/`connect_any` as the shared total budget — 232's own
    rule, "the budget is divided as it is spent... so the total is still
    `CONNECT_TIMEOUT` however many [addresses] there are", applied unchanged
    to a value that now comes from the string instead of the constant. Not
    `tokio-postgres`'s own per-address-attempt application (its own doc
    comment: "this timeout will apply to each address of each host
    separately"), which would let a dual-stack name's `connect_timeout=10`
    run up to 20s and quietly contradict the number in the string — 232
    already ruled that shape out for the constant, and nothing about the
    value coming from a string instead changes the reason. A request above
    30s is refused by name, naming the ceiling,
    rather than silently capped — silent capping is the same "neither applied
    nor refused" shape this decision exists to remove, just relocated instead
    of fixed. `connect_timeout=0` and a negative value are `tokio_postgres`'s
    own way of saying "unset" (its string parser only calls the setter for a
    value greater than zero), so both fall back to the ceiling exactly like
    saying nothing.

    `load_balance_hosts=random` reorders the same resolved-address list
    `tokio-postgres`'s own `connect_host` shuffles, before either tries an
    address — not a socket option, and not refused: unlike `hostaddr` and
    multiple hosts (229), a string naming it connects and works today, it
    just distributes nothing without this fix.

    The SQL Server side has no matching gap: `tiberius-ng`'s `Client::connect`
    takes an already-open stream and never opens a socket itself, and its
    ADO.NET parser has no keepalive, timeout or load-balancing key to read —
    checked in the driver source, not assumed. `pbps_db::open_socket`'s
    `mssql` caller passes `CONNECT_TIMEOUT` and `shuffle: false` unconditionally
    for that reason.

    Pinned by unit tests in `crates/pbps-db/src/postgres.rs` for the budget
    ceiling, the zero/negative fallback, `load_balance_hosts`, keepalive
    on/off, and the `tcp_user_timeout` refusal as a pure function of platform
    (so the refusal is exercised on every CI runner, not only the ones the
    real `#[cfg]` excludes); a fifth,
    `keepalive_settings_land_on_the_real_socket_not_only_the_parsed_config`,
    asserts the OS's own `SO_KEEPALIVE` and `TCP_KEEPIDLE` state through
    `SockRef`, not the parsed `Config`. `order_addresses` is pinned directly
    in `crates/pbps-db/src/lib.rs` for both `Disable` and a seeded `Random`.
    The ordering fix has its own two:
    `a_tcp_user_timeout_the_platform_cannot_honour_is_refused_before_any_socket_opens`
    calls `Conn::connect_as` with `is_linux: false` against a host that is
    never resolved (RFC 2606 `.invalid`) and a generous `tcp_user_timeout`,
    and asserts both the refusal's message and that it returns in well under
    a second — a platform this test can pin without needing to run on
    Windows for real, the same reason `tcp_user_timeout_disposition` itself
    takes `is_linux` as a parameter rather than a bare `#[cfg]`; its negative
    case beside it, naming no `tcp_user_timeout`, still reaches `open_socket`
    and fails as an ordinary `Connect` against a bound-then-dropped local
    port, so the ordering fix has not swallowed a genuine network failure
    into a configuration refusal.
    The live suite adds a smaller-`connect_timeout` test
    (`a_smaller_connect_timeout_gives_up_sooner_than_the_ceiling`) beside the
    existing 30-second black-hole test in `crates/pbps-pg/tests/live.rs`.

<a id="decision-454"></a>

454. **`From<tokio_postgres::Error> for DbError` reads the server's own
     sentence off `as_db_error()`, not `Display`, and only `message()` plus the
     object identifiers — never `detail()`, `hint()` or `where_()`.** Measured:
     `tokio_postgres` keeps a server-side failure's message in the error's
     *source* (`DbError`, the driver's own type of that name) and renders
     `Kind::Db` as the literal five-character string `db error` on `Display` —
     `e.code()` still answered the right SQLSTATE, so the bug passed every test
     that only checked the code. `message()` alone closes issue #167; the
     object identifiers (`schema()`, `table()`, `column()`, `datatype()`,
     `constraint()`) are folded in beside it under an `OBJECT:` label, because
     several diagnostics this workspace builds today reconstruct by hand
     exactly what these carry, and each is a name PostgreSQL itself declared as
     an identifier, never a value — `message()`'s own quoting already treats
     them the same way.

     A first draft of this fix folded `detail()`, `hint()` and `where_()` in
     too, each under its own label (`DETAIL:`, `HINT:`, `CONTEXT:`), on the
     reasoning that they are diagnostic text the server already composed.
     Ready-phase review of PR #464 caught what that reasoning missed: these
     three are not the server's *sentence* — they are one of the ways the
     server hands back **data**, and this function's return value reaches
     stderr (`crates/pbps-cli/src/main.rs`, which CI logs) and the deployment
     ledger's `reason` column (`failed_apply_snapshot` in
     `crates/pbps-cli/src/deploy.rs`), durably, in the audited history this
     project exists to keep trustworthy. **Measured** on 18.6, each of the
     three can carry values a deployer declared nowhere: `detail()` is *for*
     data (`"Key (email)=(alice@example.com) already exists."`,
     `"Failing row contains (null)."`); `hint()` is free text a user's own
     PL/pgSQL can set to anything (`RAISE EXCEPTION '...' USING HINT =
     format('the offending value was %s', v)`), and nothing server-side stops
     a data trigger this tool's own guard exists to police
     (`crates/pbps-pg/src/data_triggers.rs`) from doing exactly that; and
     `where_()` — `CONTEXT:` in `psql`'s own vocabulary — is not only the
     safe-looking call stack of PL/pgSQL functions and internally generated
     queries active when the error was raised, but also, for a statement that
     fails *inside* a function, that statement's own text with its literals in
     it (`CONTEXT:  SQL statement "INSERT INTO t VALUES ('secret')"`), and this
     seam holds no SQL grammar to tell that line apart from a bare call-stack
     frame (constraint 9; the same reason `data_triggers.rs` parses no SQL
     either). A field this crate cannot classify is not one it can partially
     trust, so all three are dropped unconditionally rather than filtered by
     shape.

     (An intermediate draft of this same fix folded the object identifiers
     under a `WHERE:` label, mislabeling object metadata as execution context
     and dropping the actual traceback `where_()` carries — round-1 review of
     PR #464 caught it, before the ready-phase review above found the larger
     problem with keeping `where_()` at all.) The live suite pins the
     redaction directly: each of `detail()`, `hint()` and `where_()` (in both
     its safe-looking and its literal-bearing shape) gets its own fixture
     proving the field is *absent* from the rendered message while the
     server's sentence and the object identifiers survive — not a test that
     merely stopped asserting presence, which a regression could pass by doing
     nothing. The fallback to `e.to_string()` is unchanged for a failure
     `as_db_error()` answers `None` for: those never reached the server, and
     the driver's own text for them (`"connection closed"`, and so on) was
     never `db error` to begin with.

     `pbps-pg`'s `schema_changed_underneath` and `the_engine_broke_a_tie` each
     wrap this seam's `DbError::Driver` in a sentence of their own for a
     SQLSTATE it recognizes (`XX000`, `40P01`) — written when the wrapped
     message was unconditionally `db error` and the wrapping was reconstructing
     by SQLSTATE alone what the server had already said. Both stay: what they
     add is domain framing an `as_db_error()` fix cannot supply on its own —
     that a `REPEATABLE READ` snapshot cannot see a concurrent `DROP`, that a
     deadlock here is a tie the engine already broke — not a restatement of
     the server's sentence, which the wrapped `{e}` now carries for the first
     time instead of `db error`. Only the doc comments explaining *why* they
     existed needed correcting, not the wrapping itself.

     The SQL Server side does not have this defect: measured on 17.0.4075.5,
     `tiberius::error::Error::Server`'s `Display` is `TokenError`'s own, which
     interpolates its `message` field directly — there is no `Kind::Db`
     standing in for the server's sentence the way `tokio_postgres::Error` has
     one. `crates/pbps-db/src/mssql.rs` carries this measurement as a comment
     and `crates/pbps-db/tests/live_mssql.rs` pins it as a regression guard,
     not a fix.

     The new live tests live in `crates/pbps-db/tests/`, not in `pbps-pg`'s or
     `pbps-mssql`'s own live suites: the seam's `From` impls are what changed,
     and `pbps-db` had no live suite of its own to reach them, so
     `scripts/live-tests-pg.sh` and `scripts/live-tests.sh` each gained one
     line invoking it.

<a id="decision-455"></a>

455. **What the operator's own terminal sees and what `pbps` writes down are
     deliberately different, from PR #464's apply failure path onward.**
     DECISIONS 454 redacts `detail()`, `hint()` and `where_()` at the seam
     because those three are optional enrichment this crate can drop without
     losing anything issue #167 asked for. `message()` cannot be dropped the
     same way — it is the sentence #167 exists to surface — and ready-phase
     review of PR #464 measured that `message()` is not always safe either: a
     failed type conversion names the value it could not convert
     (`invalid input syntax for type integer: "…"` on 18.6,
     `Conversion failed when converting the varchar value '…' to data type
     int.` on SQL Server 2025 — **measured on both engines**, since
     `crates/pbps-db/src/mssql.rs`'s `From<tiberius::error::Error>` builds the
     same `DbError::Driver` the PostgreSQL side does), and
     `crates/pbps-pg/src/emit.rs`'s own comment on `Held::as_stored` already
     said a retyped column's read-back re-parses a reference-data row's
     recorded text through its old type before its new one, and "the engine's
     conversion error names the value" when that parse fails.

     A first reflex here would be to redact `message()` at the seam too,
     matching 454's answer for the other three fields. That would silence
     issue #167's own deliverable: an operator running `apply` against a
     database they already hold credentials for would be back to a message
     with nothing in it, for every failure, not only the rare one that names a
     value. The fix instead is **where** the message goes, not what it says:
     `crates/pbps-cli/src/main.rs`'s stderr print (`{e:#}`) is unaffected — an
     operator already holding credentials to the target sees everything, the
     server's sentence included, which is what issue #167 asked for and
     nothing this decision takes back. What changes is the two places a
     failure's text is written **durably or outward** rather than shown once
     to whoever is already looking: `failed_apply_snapshot` and
     `record_failed_bootstrap` in `crates/pbps-cli/src/deploy.rs`, which write
     into the ledger's `reason` column — SPEC's own audit trail, read later by
     people who were not necessarily the one running that `apply` — and the
     `on_apply_attempt` hook, whose own doc comment calls its payload "stable
     input" a `pbps.yml` author wires to an arbitrary shell command, which can
     relay it anywhere.

     `crates/pbps-cli/src/engine.rs::ledger_safe_reason` is the one function
     both sinks now go through, in place of `error.to_string()`. It walks the
     failing `anyhow::Error`'s `.chain()` and rewrites only a `DbError::Driver`
     frame — the one shape a driver's own server-supplied sentence can reach
     this chain through — to its code and a fixed marker; every other
     frame, `DbError` or not, is this tool's own composed text (a malformed
     connection string, an unreachable host, a catalog row the introspection
     SQL got wrong, or a `.context()` sentence naming the statement that
     failed) and passes through unchanged. Object identifiers stay redacted
     the way 454 already decided; the code is not a value either, and is kept
     because it is the one thing a reader of a *redacted* ledger row can still
     act on.

     This is why `execute_statements` and `apply_staged_under_lock`'s
     per-statement loop changed from `anyhow::anyhow!("...{e}")` to
     `anyhow::Error::new(e).context(...)` / `.context(...)`: the macro's string
     interpolation bakes a driver error's `Display` into a new, sourceless
     string before `ledger_safe_reason` ever runs, which is indistinguishable
     from this tool's own text once it happens — there is no error left inside
     to downcast. Every other call site already reached `anyhow::Error`
     through a bare `?`, which keeps the source intact without needing this
     change; these two were the only ones written the other way, and are now
     the shape every future statement-execution failure should copy.

     The plan's own emitted SQL is not the same category and is not touched:
     `stmt.sql` — embedded in `execute_statements`' `.context()` sentence — is
     this tool's own generated text, deterministic from the checksum-pinned
     plan and the declarations already in git, never a value the server
     computed or a row nobody declared. A reference-data literal a deployer
     wrote in YAML belongs in the ledger the same way it already belongs in
     the plan; a value PostgreSQL or SQL Server hands back from its own
     catalog or an existing row does not, and only the latter is what this
     decision withholds.

     `crates/pbps-cli/src/engine.rs`'s four unit tests pin `ledger_safe_reason`
     directly: a `DbError::Driver` frame with a code redacts to it and
     nothing else; one with none is redacted without inventing a code; a
     non-`Driver` `DbError` frame passes through unchanged; and a
     `.context()`-wrapped driver frame keeps the context and redacts only the
     source. `crates/pbps-cli/tests/flow_pg.rs`'s
     `a_triggers_own_exception_keeps_the_row_value_off_the_ledger_but_not_off_the_operator`
     pins the same property end to end: a data trigger this tool's own guard
     already treats as approved (`crates/pbps-pg/src/data_triggers.rs`) reads
     an undeclared value from a side table and names it in its own
     `RAISE EXCEPTION`, and the resulting apply's ledger `reason` carries the
     code and this tool's own framing but not the value, while the
     operator's stderr carries all of it. A first draft of that fixture put
     the secret in the *declared* row instead of a side table, and its
     failure was itself a useful measurement: pbps's own emitted `INSERT`
     necessarily restates what was declared, so a secret placed there also
     appeared in `execute_statements`' own `.context()` framing — correctly,
     since that framing is the plan's own checksummed text, not a value this
     decision has any business withholding.

     Column retype was tried first, matching the shape ready-phase review
     named literally ("an apply encounters a conversion error"), and
     **measured** not to be reachable through this tool's own emitted DDL:
     `ALTER COLUMN ... TYPE` without an explicit `USING` — which is all pbps
     ever emits, ADR-0012 §5 refusing any retype no automatic cast covers —
     fails a real out-of-range or over-length row with a *generic* message on
     18.6 (`integer out of range`, `value too long for type character varying
     (10)`, `numeric field overflow`), none of which named the value; only a
     bare `CAST('text' AS type)` from an untyped literal does that, which is
     what `Held::as_stored`'s read-back predicate builds from a reference-data
     row's *recorded* text, not what the retyping `ALTER` itself runs against
     existing data. The trigger-exception shape is the same finding's own
     second-named case and reaches the identical `DbError::Driver` this crate
     cannot tell apart from the first, so pinning it is pinning the fix, not a
     different one.

     SPEC has no section describing what a failed ledger entry's `reason`
     holds — `pbps-model`'s own `StateKind::Failed` doc comment says only
     "`reason` records the failure," which stays true; nothing there needed
     correcting.

     A second ready-phase round on PR #464 found two more defects in this same
     function, both from treating `DbError::Driver` as if every caller who
     built one meant "the server said this." **`DbError::Refused(String)`**
     (a new variant, `crates/pbps-db/src/lib.rs`) is the fix for the first:
     several `pbps-pg` guards — an unsafe data trigger
     (`crates/pbps-pg/src/data_triggers.rs`), a catalog read outside the
     transaction it needs (`crates/pbps-pg/src/catalog.rs`), others in
     `drop_impact.rs`, `modules.rs` and `state.rs` — were building their own
     refusal text as a `DbError::Driver` with no code, because that was the
     only variant here with a free-text message and no server type behind it.
     `ledger_safe_reason` could not tell that shape apart from a genuine driver
     frame and redacted it the same way, hiding the one thing an operator
     reading the ledger later needs: which trigger or rule to fix. Rather than
     add a flag or a heuristic to `ledger_safe_reason` to tell the two apart,
     the type itself now cannot hold the ambiguity: a tool-composed refusal is
     `DbError::Refused`, never `Driver`, so it is no longer representable as
     the one shape this function redacts, and falls to the unredacted arm like
     any other of this tool's own text. Every call site that wraps an existing
     `Driver`'s rendered text into a new message of its own — the SQLSTATE- and
     deadlock-recognizing wraps in `catalog.rs` and `modules.rs`, and both
     engines' `migration_error` — is unchanged, because what it carries really
     did originate at the driver. `crates/pbps-cli/src/engine.rs`'s
     `a_refused_frame_names_its_own_rule_and_is_never_redacted` pins the unit
     shape; `crates/pbps-cli/tests/flow_pg.rs`'s
     `an_unapproved_triggers_own_refusal_keeps_naming_it_on_the_ledger` pins it
     live: a trigger installed after a plan is computed against a clean
     baseline is caught by `apply`'s own re-check, and the ledger's `reason`
     still names the trigger.

     The second defect is this decision's and this function's own wording, not
     a caller's: every marker above called the code a SQLSTATE regardless of
     which engine produced it, and **measured** on 17.0.4075.5,
     `tiberius::Error::code()` returns SQL Server's own numeric message number
     (`208`, `2627`, an ad hoc `THROW`'s `50000`, …), which is not a SQLSTATE —
     that word names PostgreSQL's own five-character scheme and nothing on the
     SQL Server side. `ledger_safe_reason`'s marker text is now engine-neutral
     ("the driver reported code …"), true of both without needing to know
     which one is asking. `crates/pbps-cli/src/engine.rs`'s
     `a_mssql_driver_frame_is_redacted_without_being_called_a_sqlstate` pins
     the unit shape; `crates/pbps-cli/tests/flow.rs`'s
     `a_triggers_own_throw_is_redacted_without_being_called_a_sqlstate` pins it
     live against a real SQL Server, the same way the PostgreSQL trigger test
     above pins the first fix: a trigger's `THROW` names a value nobody
     declared to this tool, the operator's stderr still gets the full
     sentence, and the ledger keeps `50000` without calling it something SQL
     Server never sent.

     A third ready-phase round, on the pushed fix for the first two defects,
     found `ledger_safe_reason` itself composing the bounded `reason` column
     in the wrong priority order. It maps `error.chain()` outermost-first,
     which put `execute_statements`' own `.context()` sentence — carrying
     `stmt.sql`, unbounded — ahead of the redacted driver marker it wraps.
     `truncate_reason` (both engines: `pbps_pg::state::REASON_CHARS` and
     `pbps_mssql::state::REASON_UTF16_UNITS`, each 1000) keeps only the
     *first* N units of what it is handed, so a `CREATE VIEW` or a large
     reference-data block put enough SQL ahead of the marker to push it past
     the cut entirely — a `Failed` row left with a fragment of the emitted
     statement and neither the server's message nor its code, the one thing
     that identifies why the server refused. The fix orders by diagnostic
     value per character rather than build order: `.chain().rev()` puts the
     redacted marker first, because `stmt.sql` is this tool's own generated
     text — deterministic from the checksum-pinned plan and the declarations
     already in git — and a partial copy of it in the ledger tells a reader
     nothing they cannot read better from the plan itself, while the marker
     exists nowhere else once `message()` is gone. This is a priority order,
     not a truncation workaround the next author could reorder away without
     noticing what it was protecting.

     `record_failed_bootstrap` and the `on_apply_attempt` hook were checked
     alongside `failed_apply_snapshot`, since a fix that lands on one sink and
     not the other two is a shape this repo's review keeps catching: both
     already compose their message through this same function (the hook's
     unbounded, since its payload is not a fixed-width column), so the
     reordering covers all three without a separate change at either.

     `crates/pbps-cli/src/engine.rs`'s
     `a_context_frame_longer_than_the_column_does_not_crowd_out_the_code`
     pins the boundary directly: a context frame built to outgrow both
     engines' column widths, run through each engine's own `truncate_reason`,
     with the code still present in the result for both.

     A fourth ready-phase round, on the pushed reordering fix, found a
     wrapper whose own `Display` interpolates `{source}`: `RowsError::Read`
     (`crates/pbps-db/src/catalog.rs`), for an apply whose managed-row read
     hits a data-bearing server error, rendered the driver's full message as
     part of *its own* text — before `error.chain()` ever reached the
     `DbError` separately to redact it. Redacting that later frame changed
     nothing; the leak already happened one frame up. Fixed by dropping
     `{source}` from `Read`'s format string: `#[source]` alone is enough for
     `.chain()` to keep walking into it, so nothing downstream needed to
     change to keep seeing it.

     Fixing that surfaced a second, independent defect this crate's own
     review missed: `Read`'s `#[source]` is `Box<DbError>` (boxed so the
     error is not larger than every `Ok` it travels beside), and **measured**,
     a boxed `#[source]` field downcasts through `error.chain()` to
     `Box<DbError>`, never to `DbError` — `thiserror` stores the trait object
     over the `Box` itself, so `downcast_ref::<DbError>()` on that frame fails
     even though `Box`'s own `Display` still forwards to what it holds.
     `ledger_safe_reason`'s match on that frame therefore fell to its
     catch-all, which called `frame.to_string()` and got the driver's raw
     message back regardless of the format-string fix above — the two defects
     compounded, and fixing only the one review found would still have leaked
     the message through the other. `ledger_safe_reason` now tries
     `downcast_ref::<DbError>()` and, failing that,
     `downcast_ref::<Box<DbError>>().map(AsRef::as_ref)`, so a boxed source
     redacts the same as a bare one.

     `crates/pbps-cli/src/engine.rs`'s
     `a_wrapper_that_names_its_source_does_not_repeat_the_drivers_text` pins
     both: a `RowsError::Read` built directly around a `DbError::Driver`
     carrying a value nobody declared, checked against `ledger_safe_reason`
     for the value's absence, the code's presence, and the wrapper's own
     (now source-free) text surviving. Reverted and watched fail for each
     defect independently — the format string alone, then the downcast alone
     — before both were restored together.

     A fifth ready-phase round found a third shape of the same family:
     `LedgerError::Db` and `ImpactError::Query` (`crates/pbps-db/src/
     ledger.rs`, `crates/pbps-db/src/impact.rs`) are `#[error(transparent)]`
     — not a boxed `#[source]` either, but thiserror's instruction to forward
     `Display` to the wrapped `DbError` *and* forward `source()` to the
     wrapped value's own `source()`, skipping the wrapped value itself.
     **Measured**: `error.chain()` on such a value is one frame long, and
     that frame downcasts to the wrapper (`LedgerError`), never to what it
     wraps — the opposite failure from the boxed case above (there a real
     second link downcast to the wrong type; here `.chain()` never produces
     a second link to downcast at all) — and `frame.to_string()` still
     renders the driver's raw message regardless, since `Display` forwards
     independently of whether `source()` does. Reachable through
     `crate::engine::record`, `latest` and `lock`, which return
     `Result<_, LedgerError>`. `ledger_safe_reason` now also tries
     `downcast_ref::<LedgerError>()` and `downcast_ref::<ImpactError>()`,
     unwrapping their transparent `DbError` directly rather than depending on
     `.chain()` to have produced it as its own link.

     `crates/pbps-cli/src/engine.rs`'s
     `a_transparent_wrapper_does_not_repeat_the_drivers_text` pins both
     wrappers directly, the same way the boxed-source test above pins
     `RowsError::Read`. Reverted and watched fail for the expected reason
     (the driver's raw message, unredacted) before being restored.

<a id="decision-456"></a>

456. **Database error context is a separate frame, never part of the driver's
     message (issue #488).** `DbError::Context` holds tool-authored text and a
     boxed `DbError` source. Its `Display` renders only that text; its source
     remains in the error chain, and `server_error_code()` delegates to it.
     A second copy of a server sentence in a wrapper would evade the
     per-frame redaction of DECISIONS 455. Flattening both texts into `Driver`
     instead loses the tool's remediation along with the server sentence.
     `DbError::context` keeps both facts separately without guessing whether
     a particular server error can contain row data.

     The PostgreSQL data-trigger lock denial, catalog-change and module
     deadlock diagnoses, and both engines' timeline-migration diagnoses use
     this frame. Raw driver messages originate only at the driver seam;
     standalone tool refusals remain `Refused`. The operator's full error
     chain retains the original message. Durable reasons and outbound hook
     diagnostics retain the context and redact the driver frame, with the
     code first so a long statement cannot crowd it out of the ledger.

     Unit regressions cover the wrapping sites, code propagation, nested
     context, boxed sources, transparent ledger/impact wrappers, absent codes
     and both engines' truncation. The PostgreSQL CLI regression
     `a_cascade_lock_denial_keeps_its_remedy_on_the_failed_ledger` plans a
     reference-data update with the reached table's lock privilege, revokes
     it while retaining TRIGGER and SELECT, then applies. Both ordinary and
     staged failures must record `42501`, the reached table and the required
     privileges, omit the raw server sentence, and leave the row unchanged.
     Restoring UPDATE lets the same saved plan complete.

<a id="decision-495"></a>

495. **Peer-verified TLS is a connection primitive, not resolver admission.**
     #607 introduces a separate constructor that yields an opaque connection
     only after the driver's verified TLS handshake succeeds. PostgreSQL
     requires explicit `sslmode=require`; SQL Server requires encryption and
     refuses certificate-validation bypasses. Both use native trust roots, and
     SQL Server also retains its explicit CA-file support. The existing
     ordinary constructors keep their defaults; #311 is separate.

     The connection owns an opaque random identity minted after authentication.
     It exposes neither reconnect nor mutable access to its inner connection,
     so replacement cannot retain the old identity. It is not serializable
     plan evidence or a server/cluster identity. Engine SQL remains in the
     engine crates. SQL Server's driver does not expose effective trust getters;
     inspect only the security keys using the same `connection-string` parser
     as the driver, including escaping and duplicate-key precedence. Avoid a
     second connection-string grammar or trust flags supplied by callers.

     Real PostgreSQL and SQL Server TLS fixtures demonstrate verified queries,
     wrong-name/untrusted-root refusal, replacement identities and rejection of
     encrypted replies altered by a controlled relay. A successful TLS hop
     cannot prove the protection of a proxy's backend hop or actual instance
     separation. Consequently #608/#609 must qualify those premises with the
     actual runtime provider, including local private channels and run binding,
     before scratch DDL or evidence acceptance. No admission capability or
     binding path is enabled by this primitive alone (ADR-0016 decisions 4–5).

*Superseded by [DEC-1636.1](resolver.md#dec-1636-1): the peer-verified
connection type has been removed; the resolver uses whatever TLS each
connection string asks for.*

<a id="decision-500"></a>

500. **A still-starting engine's refused login is retried; everything else it
     says is reported once (issue #638).** The private session waits behind the
     bootstrap's engine-owned readiness greeting, and on PostgreSQL that
     greeting is exact: it waits for `postmaster.pid` to say `ready`, and for
     that engine accepting a connection and authenticating it are the same
     moment. On SQL Server they are not. **Measured** on the pinned image:

     ```text
     in-container 127.0.0.1:1433 accepts                  4170ms
     "SQL Server is now ready for client connections"     4170ms   <- the greeting
     sa can actually log in                               4766ms
     ```

     The greeting is driven by grepping for that very line, so it is early by
     the same ~600ms as the port is, and the resolver logged in inside a window
     where the engine answers TDS and refuses `sa`. That is the intermittent
     `18456` that had been failing the `resolver (mssql)` job.

     **The probe cannot live in the engine container.** For this engine the
     only honest readiness signal is a successful login; a login needs
     `connect`; and the workload's seccomp policy denies `connect` by design —
     only the trusted forwarder may initiate a connection, which
     `native_and_compat_network_and_process_bypasses_are_not_allowed` pins.
     Nor is there a later log line to wait for instead: at the instant the
     login first worked the errorlog tail was msdb upgrade steps, whose
     presence and number depend on whether this is a first start. A probe put
     there anyway does not fail — it *spins*, and the measured cost was the
     whole 90-second budget rather than an error naming the cause.

     **So the retry is where the login already is**, and it retries the whole
     attempt rather than the login: the forwarder opens exactly one TCP session
     to the engine and then pipes it, so a refused login spends the channel and
     the next attempt needs a control container of its own. Three properties
     make that affordable rather than merely possible. The attempt closes its
     own container before the loop builds the next, and an attempt whose
     cleanup could not be confirmed is *terminal* — retrying past it would
     carry a recovery name into a session tracking only the container the next
     attempt made. The loop shares the one 90-second budget a single attempt
     used to have, as a deadline under `timeout_at`, rechecked after the pause
     as well as before it, because `timeout_at` bounds the attempt and not the
     wait in front of it. And the handles for each attempt are minted from one
     held back for exactly that, which re-verifies the daemon peer the way
     every other additional connection here does.

     **Narrow on purpose.** Only `18456` is retried. Every other refusal is
     reported on the first attempt, because a credential this resolver
     generated for a container it started is not going to become correct by
     being asked again, and a retry loop that tolerates every error is a
     timeout wearing a disguise.

<a id="decision-543"></a>

543. **A PostgreSQL connection string that names no `sslmode` is connected
     with verified TLS, not the driver's `prefer`.** (#311.) `prefer` sends
     the SSL request and, when a server answers "N", carries on in
     cleartext; anything that can answer on the port can then ask for a
     cleartext password and receive the deployment credential. The security
     review of #298 reproduced exactly that through `pbps doctor`. With
     `require`, this crate's rustls connector verifies the chain against the
     host's trust store and the host name (`postgres::tls`), so the unwritten
     default is the authenticated one.

     A written `sslmode` is honoured, `disable` and `prefer` included. Those
     are an operator's decision about a network they know — a local
     container, a socket inside one host — and refusing them would push
     people to a different tool rather than to TLS. What changes is that the
     insecure choice has to be spelled out where a reviewer can see it; the
     error for a server that refuses TLS under the default says to add
     `sslmode=disable`, and only on that failure, not on a refused socket, a
     timeout or a certificate the host does not accept (DEC-829.1).

     "Names" is the driver's parser's answer, not a second parser here: the
     string is parsed again with `sslmode=disable` placed before its own
     keys, and the two agree exactly when the string names one. A scan
     written here would have to agree with the driver on quoting, escapes
     and the URL form, and every disagreement would be a silent `prefer`. A
     probe the driver cannot parse is read as unnamed, which falls on the
     verified side.

     The test and CI configurations name `sslmode=disable` for their
     TLS-less throwaway servers. `connect_verified` (the resolver's peer
     hop) is unchanged: it still refuses anything but an explicit `require`.

<a id="dec-861-1"></a>

**DEC-861.1. Keep SQL Server command waits unbounded when returning to
`tiberius` 0.13.0.** That release adds a 30-second per-response command timeout.
A long index build, table rewrite or deployment lock wait previously remained
with the server until it answered; silently imposing a new 30-second deadline
would turn a valid approved plan into an error while its statement might still
be running. Both direct and preverified-stream connections therefore set
`command_timeout(None)`. A live `WAITFOR` response beyond the new default pins
the choice. The separate TCP connect bound and the driver's 15-second prelogin,
TLS and login handshake bound remain in force.

The same migration keeps `rustls` with aws-lc-rs. `tiberius` falls back to
aws-lc-rs when no process provider was installed; this workspace installs none
and resolves no `ring`. PostgreSQL constructs its client with aws-lc-rs directly
(228). An omitted SQL Server `Encrypt` key already meant `Required` in the
preceding `tiberius-ng` release, so the upstream switch does not weaken or
change that default. The peer-verified path still sets `Required` explicitly.

<a id="dec-1629-1"></a>

**DEC-1629.1. The statement text pbps itself writes for PostgreSQL is ASCII,
so every server encoding holds it; the database's encoding is not narrowed to
UTF8.** The driver connects with `client_encoding=UTF8`, and the server
converts each statement into the database's encoding, SQL comments and
`RAISE` messages included. A character that encoding cannot hold fails the
whole statement.

Measured on 18, of the characters pbps used (`—`, `…`, `²`, `§`), only `UTF8`
and `WIN1252` hold all four. `LATIN1`, `LATIN2`, `LATIN9`, `WIN1250`,
`WIN1251`, `KOI8R`, `ISO_8859_5`, `EUC_JP`, `EUC_KR`, `EUC_CN`, `EUC_TW` and
`MULE_INTERNAL` each fail at least one. So `bootstrap` failed outright on a
`LATIN1` database (a SQL comment's `…`), and so did a deploy script writing
declared rows (its row check's `RAISE` text carries `—`).

Refusing every non-UTF8 database at connect would have been the smaller
change. But it would shut out exactly the older databases adoption is for,
for the sake of punctuation. So the text changes instead:
- every string and character literal in the non-test code of `pbps-pg` and
  `pbps-db`, the two crates that send statement text, is ASCII, enforced by
  `the_statement_text_pbps_writes_is_ascii`;
- the rule covers user-facing messages in those crates too, because a scan
  cannot tell which literal reaches the server;
- a `\u{...}` escape counts as the character it decodes to, so `"\u{2014}"`
  is refused like `"—"` (#1650). A `\x` escape in a `str` or `char` is ASCII
  by construction. A character built at runtime (`char::from_u32`,
  `concat!`) is beyond a scan of literals;
- a raw string (`r"…"`, `br"…"`, `cr"…"`) holds no escapes, so its
  `\u{...}` is the ASCII it spells and is not refused (#1697);
- comments are free.

What a user declares is sent as declared, and whether the database's encoding
holds it is the database's own error to report. SQL Server is not affected:
TDS carries UTF-16.

Pinned by `the_statement_text_pbps_writes_is_ascii` and
`the_ascii_scan_reads_literals_and_skips_comments_and_test_code`
(`crates/pbps-pg/tests/statement_text_is_ascii.rs`), and the live
`a_database_in_a_non_utf8_encoding_is_bootstrapped_and_deployed`
(`crates/pbps-cli/tests/flow_pg.rs`, `LATIN1` and `EUC_JP`).

<a id="dec-829-1"></a>

**DEC-829.1. A defaulted PostgreSQL TLS failure is classified from the
driver's typed cause chain, not its flattened text.** The driver renders a
server refusing TLS and a certificate this host does not accept with the same
"error performing TLS handshake" message, and the advice for the first --
`sslmode=disable` on a network you trust -- is the opposite of the fix for the
second, whose server does speak TLS. So the failure is read in
`postgres::tls_connect_error`, before `DbError::from` flattens it:
- a `rustls::Error::InvalidCertificate` anywhere in the chain is a
  certificate failure, and gets advice to keep TLS on and check the
  certificate's validity, issuer trust and host name. It is reached through
  `io::Error::get_ref`, because `io::Error::source` skips the error it wraps;
- the driver's own refusal, its fixed sentence as the first cause and not
  inside an `io::Error`, keeps the `sslmode=disable` hint;
- anything else gets no TLS advice.

The advice is fixed text in a `Context` over the driver's error, which stays
underneath unchanged. It is given only when the string named no `sslmode`,
since it is about a mode nobody wrote; a named `require` and
`connect_verified` are unchanged.

Accepted gap: the driver returns the same refusal for any reply other than `S`
to the SSL request, so a malformed reply also gets the `sslmode=disable` hint,
as it did before. Telling those apart would need an observer on the socket
beneath the driver -- one transparent to partial writes and reads -- for a
reply real servers do not send. That was weighed and not chosen.

Pinned by `certificate_causes_survive_io_wrappers_without_text_matching`
(`crates/pbps-db/src/postgres.rs`), the existing
`an_unnamed_sslmode_cannot_be_downgraded_to_a_cleartext_login` for the
refusal, and the live wrong-host case in
`verified_round_trips_reject_wrong_peers_and_corrupted_replies`
(`crates/pbps-db/tests/live_transport.rs`).

<a id="dec-1720-1"></a>

**DEC-1720.1. A target connection reaches one database cluster for its whole
life; a proxy that hands its transactions to different clusters is
unsupported (#1720).** pbps already depends on this. On one target connection
the planning read is several transactions:
- the catalog snapshot;
- the declared-rows read;
- the read-only name and permission checks.

An apply spans several transactions too. Its checks under the lock run
first. One transaction then runs the statements, the closing checks and the
ledger row together, so that part is atomic; a staged apply instead records
each statement as it completes. Each transaction assumes it reaches the
cluster the others reached, and nothing in between re-checks.

So a transaction-pooling proxy that hands one connection's successive
transactions to different clusters is unsupported, even when the clusters
have the same schema. Examples are a pooler with several backend hosts, or a
balancing proxy in transaction mode. A plan read through one could be read
from one cluster, judged against another and applied to a third. Providing a
target connection that does not do this is the operator's part, beside the
rest of what the connection string names. DECISIONS 229 already refuses a
string that names several hosts; one name in front of several clusters is not
visible in the string, so it is ruled out here instead.

This is the premise DEC-1685.1 builds on, not a change to it. DEC-1685.1 binds
the resolver's *new* target connection to the cluster the planning connection
reached, through `system_identifier`. This entry is the assumption that the
planning connection itself stays on that cluster.

Binding every planning transaction was rejected. It would read the identity
inside the catalog snapshot and again in each later planning transaction. It
would touch `Pulled` in both engines, and it would still leave the rows read
and the checks unbound unless each of them re-read the identity too.

This entry says nothing about transaction pooling in front of one cluster;
that was not measured, and this decision does not cover it.

<a id="dec-2151-1"></a>

**DEC-2151.1. PostgreSQL is supported from 16, the lowest release CI
qualifies, and an older server is refused by name where the connection opens
(#2151).** Until now pbps stated no minimum and checked none, so a command on
an older server failed partway through a read with an error that named a
query rather than the server. Measured on 2026-10-17:
- 10.21 failed on `unrecognized configuration parameter "jit"`, and past that
  on `syntax error at or near "MATERIALIZED"`;
- 14.24 failed on `column con.confdelsetcols does not exist` (measured on
  #1446);
- 15 had never been run.

The maintainer set the floor at 16 (2026-10-17). It is the lowest release
that CI's `compatibility` matrix and live suites qualify, and a release
nothing qualifies is not one pbps can claim. The rule is that the minimum is
the lowest release CI qualifies, so lowering it starts with that release's CI
cell. #2152 does that for 15.

The check runs once, in `pbps-db`'s PostgreSQL connect path, right after the
handshake and before anything else is asked of the session. Every command
and every resolver session opens its connection there, so each one refuses
before any read. It reads `SHOW server_version_num`, as `fresh_zone` reads
`TimeZone`. A value that is absent or not a number is an error, never a
release that passes.

The refusal is `DbError::UnsupportedServer`, a connection failure in the same
sense as `WrongSession`: the server answered, and pbps cannot work with it.
It is reported where that one is: `status` and `verify` give
`environment.unreachable`, and `doctor` gives an unreachable environment.
Each carries the message `PostgreSQL 15.19 is not supported; pbps needs
PostgreSQL 16 or later`. The version in the message is composed from the
number rather than taken from the server's `server_version` text, so the
message is this tool's own words, as a refusal has to be (DECISIONS 455).

Rejected:
- **A separate `environment.unsupported` finding.** Measured on 15.19 and
  10.21, the message already says what to fix. A new finding id would add a
  routing rule to every command that reports connection failures, for a case
  whose owner is the same: whoever runs the environment.
- **Guarding each newer catalog column** (#1448's `jit` guard, closed in
  favour of this). Each guard only moved the failure to the next column a
  release lacks; it did not make an old server supported.

Pinned by `a_release_older_than_the_minimum_is_refused_by_name`,
`an_unreadable_server_version_is_an_error_not_a_pass` and
`a_server_version_number_is_named_as_its_release` in
`crates/pbps-db/src/postgres.rs`. Measured by hand on 15.19 and 10.21 with
`pull`, `plan --db` and `doctor` (comment on #2151); no CI job has a pre-16
server.

<a id="dec-2271-1"></a>

**DEC-2271.1. The SQL Server driver admits exactly two connection shapes, a
host with SQL authentication and a local named pipe with the current Windows
user, and refuses every other combination by name (#2271).** Windows LocalDB
accepts only a named pipe and only integrated authentication, and the driver
opened TCP with a SQL login. The driver's own defaults would have hidden the
gap: it read `Server=np:\\.\pipe\x` as a host called `np:`, and without a
Windows backend it read `Integrated Security=SSPI` as a SQL login with an
empty name. Either would turn "this pipe, as this user" into a different
connection, so `Endpoint::admit` in `pbps-db/src/mssql.rs` decides the shape
before anything is opened:
- `Server=np:\\.\pipe\<name>` with `Integrated Security=SSPI` (or `true` or
  `yes`) is a pipe. The name is spelled out from letters, digits and
  `$#_-.@~` in non-empty segments, so a remote pipe or a `..` segment cannot
  be written.
- Everything else with SQL authentication is TCP, as before.
- Integrated authentication over TCP is refused, a pipe without it is
  refused, a pipe off Windows is refused, a `(localdb)` selector is refused
  (resolving one is discovery, not the driver's business), and so are SQL
  credentials beside integrated authentication, two spellings of the setting,
  an unreadable value, and `Trusted_Connection` (the driver does not read it).
- Admission reads the string with a port of the driver's own reader
  (`Options` in `pbps-db/src/mssql.rs`), and the driver is handed that
  reader's canonical spelling, never the caller's text. The driver exposes no
  accessor for what it parsed, and a second, different parser can accept the
  same string and disagree about it (`Description=x{;Integrated
  Security=SSPI;a=}`): the one that is wrong about it admits TCP while the
  driver sends the Windows identity. With one reader, and the driver reading
  only what that reader produced, a disagreement changes what a string means
  and can never change what was admitted. A string the reader rejects gets the
  driver's own error.
- No refusal retries as the other transport or the other authentication, and a
  failed pipe open is final apart from the bounded wait on a busy pipe.

Integrated authentication over TCP is refused because the design admits it
only for the LocalDB path; allowing it is a separate decision with its own
measurement. TLS follows the string as before (`Encrypt` defaults to
required, and certificate trust is never implied by the pipe); the pipe's host
name for certificate verification is `localhost` unless `HostNameInCertificate`
says otherwise.

`winauth` is enabled for the Windows target only. It adds `winauth` and its
older `rand`, `winapi`, `md5` and `base64` to the lockfile, which lists every
target.

Rejected:
- **Reading the pipe out of the driver's parsed `Config`.** The parse
  discards the path and keeps `np:` as the host.
- **Mapping `Trusted_Connection` to `Integrated Security`.** The canonical
  spelling now makes a rewrite safe, but the setting would then mean two
  things in one string; it stays refused.
- **A second, general-purpose parser plus a screen for words that matter.**
  That was this entry's first form. A word list cannot name what a parser
  hides from it, and refusing every quote or brace would reject the quoted
  passwords the driver's own error message recommends.

Pinned by the `admission_tests` module in `crates/pbps-db/src/mssql.rs`
(`a_quote_or_brace_inside_a_value_cannot_hide_a_setting_from_admission` and
`driver_and_port_read_the_same_options` pin the shared reader); each refusal
was watched to fail with its guard removed. The Windows transport
tests in `pipe_tests` compile only on Windows and were not run on the
machine that wrote this entry. SSPI authentication, the TLS handshake over a
pipe and a real LocalDB are unmeasured until the Windows qualification in the
second half of #2271.

<a id="dec-2798-1"></a>

**DEC-2798.1. The operations every engine must provide are a trait in
`pbps-db`; everything else stays a routed function until it has a class
(#2798).** DECISIONS 417 chose free `async fn`s routed by an exhaustive `match`
in `pbps-cli::engine`, because a trait in `pbps-dialect` taking a `Conn` is a
dependency cycle, and because a `match` per question gives the same
completeness. Both reasons still hold. What changed is the count: the module
now holds about 130 functions that choose by engine, and a third engine would
add an arm to each, including the 51 that exist only for one engine's object
kinds and answer `Ok(())` or empty on the other.

Measured on the tree after #2801, 16 of the 130 are operations no engine can
plan or apply without: the ledger and the lock, the catalog read, the row read
and staged execution. None has an engine crate's type in its signature; all
their types already live in `pbps-db`. Those are `pbps_db::engine::Engine`,
implemented by `pbps_pg::engine::PostgresEngine` and
`pbps_mssql::engine::MssqlEngine`, and chosen once by `pbps-cli::engine::of`.
The CLI's functions for them keep their names and delegate, so no caller
changed.

- **In `pbps-db`, not `pbps-dialect`.** `pbps-db` owns `Conn` and the result
  types and both engine crates already depend on it, so there is no cycle, and
  the pure half (`validate`, offline `plan`) still takes only `pbps-dialect`.
- **`dyn` with boxed futures.** The engine is chosen at run time from the
  connection. `futures-util`'s `BoxFuture` is already a dependency of
  `pbps-db`; no dependency was added. The futures are `Send` because both
  engines' are, and the trait is `Send + Sync` so the engines can be statics.
- **No default bodies.** Every method here is required, so an engine that
  lacks one does not compile: the completeness the `match` gave is kept.
- **`Read` moved to `pbps-db`.** It is a parameter of the catalog read. An
  engine with no difference between a snapshot read and a read inside the
  building transaction treats both alike, as SQL Server does.

The other functions are not moved by this entry. Capabilities an engine may
leave refused, and the steps that belong to one engine, get their own shape in
later steps of #2798; until then they stay routed functions with exhaustive
matches.

Rejected:
- **A method for each of the 130.** Every engine would carry the list of every
  other engine's object kinds.
- **A generic parameter in place of `dyn`.** The engine is not known until the
  connection is open, so every command would be generic over it or would
  `match` once and duplicate its body.

Pinned by `a_third_engine_implements_the_trait_through_a_trait_object` in
`crates/pbps-db/src/engine.rs` (an engine that uses only `pbps-db` and
`pbps-model` types), and `of_answers_with_the_engine_of_the_driver_asked_for`
and `the_two_engines_are_told_apart_by_name` in `crates/pbps-cli/src/engine.rs`.

<a id="dec-2798-2"></a>

**DEC-2798.2. `plan --db` reaches an engine's steps at named positions of a
trait on the concrete dialect, with defaults that refuse or report and never
pass silently; state that crosses positions is the engine's (#2798).** About
seventy steps of `plan_db_selected` were calls to `pbps-cli::engine` functions
that `match` on the driver, or to an engine crate directly. This entry moves
the ones before the resolver block (the cross-database dependencies, the
type prerequisites, the external role renames, the two spelling probes, the
collation and history-name checks, the cluster-role reconciliation, the staged
dialect, the diff hints and screen, the standing `NOT VALID` domain checks and
the ordinary plan's type review) onto `engine::plan_session::PlanSession`; the
positions from the resolver block on are further methods of the same trait
in later steps.

- **Positions, not phases.** Five generic phases (facts, rewrites, gates,
  rows) do not hold the steps, because they interleave: a rewrite is followed
  by a gate that reads the positions it set, a catalog fact can force a second
  diff that discards an earlier reorder, engine steps rewrite things other than
  the change set (the declared schema, the baseline, the dialect, the hints),
  and the schedule changes the change set's type. A position is where a
  cluster of steps sits today, called there. Two steps share one only when no
  neutral code between them refuses, prints, pushes a finding or mutates what
  either reads; a position is also the unit of a default, so steps with
  different defaults are different positions even when adjacent.
- **Static dispatch on the concrete dialect.** `with_plan_dialect!` already
  instantiates the pipeline once per engine, so the trait is implemented for
  `Postgres` and `Mssql` and bounded by `emission::Engine`, which seals it. One
  position returns a replaced dialect of its own type (the staged attach
  names), which a trait object cannot. Native `async fn` in the trait is
  used (the MSRV allows it); the futures are concrete, so there is no boxing and
  no `Send` bound, and the composed planning future stays far inside the
  256 KiB bound of `d2a1165_composed_service_futures_stay_below_256_kib`.
- **Defaults never lie.** A provided method returns the neutral value when the
  plan uses nothing the position is about; refuses, naming the engine
  (`Dialect::name()`) and the feature, when the plan asks for something the
  engine has no step for (declared dependencies, `trusted_roles`,
  `pin_type_routines`, a column collation, a system-versioned table, a domain,
  a type or an extension, an incoming cluster role, a role rename); and
  answers `not_applicable`, naming the engine, where the output is a
  `connected_checks` row. A position with no neutral value (the misspelling
  probe, the schema spellings, the computed-column screen) is required, so an
  engine that lacks it does not compile. Both existing engines override every
  provided position whose behaviour or wording differs, with their exact
  texts, so the generic wording is reachable only by an engine that does not
  exist yet.
- **State that crosses positions is the engine's.** `PlanSession::State` is
  created empty by the pipeline and passed back as an opaque value; the
  type-routine review flag that the PostgreSQL misspelling probe reads is in
  it. A fact neutral code reads too (the role renames, the dependencies, the
  review that gates the resolver) is a return value instead.

The `engine` functions that other commands still call (bootstrap, apply, the
pins) keep their names and delegate their arms to the same bodies, so each
body is written once; the ones only `plan --db` called are deleted.

Rejected:
- **A method for each step, with no positions.** It would not say where the
  pipeline may call it, and a reader could not tell a reordering from a move.
- **A boxed `dyn` session.** The staged position returns `Self`, and the
  lowering brand of `emission::Engine` would be erased.
- **Unsealing `emission::Engine` for a test stub.** Any type could then reach
  the lowering brand; the defaults are free functions of the engine's name
  instead, and are tested directly.

Pinned by the `plan_session::tests` module in
`crates/pbps-cli/src/engine/plan_session.rs` (the defaults, each with a
negative case) and by the existing connected-plan tests, which exercise the
positions of both engines unchanged.

<a id="dec-2798-3"></a>

**DEC-2798.3. The planning transaction's engine steps are seven more positions
of `PlanSession`; a position may hold several steps when nothing neutral sits
between them, and its default is the sequence of theirs (#2798).** DEC-2798.2
moved the steps before the resolver block. This entry moves the ones from the
module-name check before `conn.begin` through the final-order checks inside
the planning transaction: twenty-one steps (the name and rebuild gates, the
catalog name reads, the role and enum reads, the schedule, the catalog
reorders and the checks of the final order) became seven new methods, and the
second role-rename row is the position DEC-2798.2 already added, called again.

- **Positions.** `refuse_occupied_relation_names` and
  `require_transactional_rebuilds` (before the transaction opens),
  `check_names_against_catalog` (the name read, the unlogged-partition and
  publication checks), `read_before_schedule` (role members, the enum
  dependents), `schedule`, `order_by_catalog` (the generated-input release,
  the computed-column edges and collation screen, the `sys.objects` walk, the
  carried-move replay and the rebuild verifier) and `check_final_order` (the
  four rows and the data-write guard). Neutral code stays between them: the
  second role-rename row, the re-diff the enum dependents force, the debug
  observer.
- **Refinement of DEC-2798.2.** The unit of a position is no longer the unit of
  a default. Steps with different defaults share a position when no neutral
  code between them refuses, prints, pushes a finding or mutates what either
  reads; the position's default is the sequence of its steps' defaults, each a
  `defaults::` function tested alone, in the order the steps ran. No
  precedence between two refusals changed, so the allowance DEC-2798.2 made
  was not used.
- **Re-diff and typestate.** `schedule` takes the re-diff as a callback
  (`&dyn Fn`) and is generic over the route state, returning `S::Output`, so
  the change from `Continuing` to `Canonical` is in its signature and a
  re-diff stays the pipeline's: the differ, the resolver refusal and the enum
  dependents set remain neutral locals. The table-rebuild-or-dependents choice
  is the engine's.
- **State.** PostgreSQL's `PlanState` also holds the name facts (read in
  `check_names_against_catalog`, replayed in `order_by_catalog` because the
  schedule may plan afresh, #1767) and the rebuild verifier (set by
  `schedule`, run at the end of `order_by_catalog`). SQL Server's state stays
  empty: its computed-column precedence and object facts are produced and
  consumed inside `order_by_catalog`. What neutral code needs is returned: the
  role members and enum dependents (`ScheduleReads`), whether the order was
  verified and the facts the debug observer replays (`Ordered`), and the four
  rows (`FinalOrderChecks`). The pipeline hands the positions its sides in
  one `Frame` instead of a dozen locals.
- **Site admission.** The one admission rule (DEC-2563.2) is still created by
  the pipeline and shared by the sites after the transaction, so it is passed
  in, under the alias `SiteAdmission`; its type still lives in `pbps-pg` and
  moves when the positions that use it after the transaction do.
- **Defaults.** Each refuses naming the engine and what the plan asks, or, for
  the four rows of the final order and the schedule's row, answers
  `not_applicable` naming the engine. What a default refuses is selected by
  the functions the engines' own steps select with (the schedule's
  `dropped_modules`, `unlogged_partition` and `unlogged_table`,
  `created_relation_names`, `column_edit`, `object_reads`, `rebuilt_modules`,
  `rewrite_write`), or by a shared helper both the step and the default call
  (`computed_edge_objects`), so a default cannot be narrower than the step it
  stands in for. Where a selector needs the catalog's names, the default takes
  the narrowest plan-only superset. `order_by_catalog`'s default refuses a
  column retype or drop, the objects an expression edge could name, and the
  objects, parents and modules the name walk reads; `check_final_order`'s
  refuses a drop, a retype or a change of numbering, a partition beside a
  `DEFAULT`, a new numbered column, and a row write or table rewrite, because
  an engine without a step cannot tell their dependents.
- **Kept routed functions.** `require_transactional_rebuilds`,
  `check_module_rebuilds`, `check_drop_blockers`, `prepare_data_writes`,
  `refuse_unlogged_partition_referencers`, `refuse_published_unlogged`,
  `role_members`, `refuse_added_computed_calls`, `order_created_object_names`
  and `account_for_module_dependents` keep their callers (apply, the second
  rebuild check after the transaction, tests) and delegate to the same bodies.

Rejected:
- **One method for the whole transaction.** The re-diff between the reads and
  the schedule, and the debug observer between the reorders and the checks,
  are neutral code that must stay between positions.
- **Moving the site admission into the state now.** The sites after the
  transaction (vetting, probes, the pin seal) read it from neutral code; it
  moves with them.

Pinned by `plan_session::tests` (each default, with its negative case) and by
the live tests that already exercise the positions of both engines.

<a id="dec-2798-4"></a>

**DEC-2798.4. The steps after the planning transaction are ten more positions
of `PlanSession`, and the site admission is the engine state's (#2798).**
DEC-2798.3 moved the steps inside the transaction. This entry moves the ones
after its rollback to the seal: the vetting of the sites that run code as the
deployer, the plan-time probes, the support rows, the server's limits, the
cost, the pins, the declared domain code and types, the package seals and the
proofs at the end. Of the twenty-nine engine steps after the transaction,
twenty-three became ten new methods; the second rebuild check is PR 2's `require_transactional_rebuilds`
called again; and the role-name gate, the dropped-role ownership read, the
resolver's recheck, the rehearsal and the extension guard stay where they are.

- **Positions.** `vet_plan_sites` (a drop's requirement, a recorded
  conversion, the table expressions, with the note callback), `probe_stranded_rows`,
  `support_rows` (permission, generation, owned targets, unrevocable grants),
  `server_limits` (the edition verdict and the temporal tables), `operational_cost`,
  `seal_plan_facts` (the type and class prerequisites, the reviewed routines,
  the routine pins), `declared_domain_code`, `declared_types` (the declared
  type pins, the tightened-domain row and the deferred-domain-code row),
  `extension_seals` and `prove_plan_pins`, and the provided pair
  `site_admission` and `begin_site_review`, which are not positions. Neutral code stays between them:
  the key-alias gate, the policy gate, the consumption of the edition and
  temporal answers, the resolver's recheck and seal, the rehearsal and the
  extension guard.
- **The admission is state.** `PlanSession::State` is bounded by
  `AsRef<SiteAdmission> + AsMut<SiteAdmission>`, so neutral code reads and sets
  the one rule of every site that runs code the plan holds (DEC-2563.2)
  without naming an engine's type; each engine's state holds one, and SQL
  Server's never admits anything into it. The positions that vet read it from
  the state they are handed, which removes the parameter PR 2's `schedule` and
  `check_final_order` took. The alias `SiteAdmission` still names the `pbps-pg`
  type, because the shared functions apply and bootstrap call (`run_probes_observed`,
  the `vet_*` family) take it; it moves with them.
- **Typed answers, not a callback to the pipeline.** `declared_domain_code`
  returns a `DomainCode` (`NotAsked`, `Passed(row)`, `Refused(finding)`,
  `Unavailable{row, finding}`), because a refusal ends the plan with a finding
  after the scratch is confirmed gone, and a warning is written back into the
  plan: both are the pipeline's. The rows carry the engine's own label, so no
  engine's name is left in neutral code, and the deferred-domain-code row is
  returned by `declared_types`. `probe_stranded_rows` returns the probes'
  result as a value, so the pipeline records the notes the probes made before
  it raises the refusal, as it did.
- **The row order is the pipeline's.** `CONNECTED_CHECK_ORDER` lists the row
  names in the order `plan` prints and saves them (a test pins the first row
  on SQL Server), and `in_contract_order` restores it, stably, from whatever
  order the positions produced the rows in; a row the list does not name goes
  last. The table rebuild's row takes the schedule's slot.
- **Defaults select with the steps' own selectors.** Each refuses naming the
  engine and what the plan asks, by the functions or helpers the steps select
  with (`drop_guard`, `table_expressions::carries`, `enum_retype_strands_rows`,
  `column_edit`, `edition::online_requests`, `edition::rewrites_every_row_on_standard`,
  `temporal::needs_the_question`, `type_refs::external_references`,
  `class_pins::uses_providers`, `resolution::domain::needed`,
  `type_refs::declared::seal`, `tightens_a_domain`, `change_family!(extensions)`),
  extracted where a step had them inline, so a default cannot be narrower than
  its step. The cost's default is an unavailable report naming the engine, since
  a failure to measure is never a refusal (ADR-0012 §3). Where a selector is
  the step's first pass and the step then narrows by what the catalog says, the
  default takes the superset.
- **Left where they are.** The role-name gate (`names_alike`,
  `principals_holding`) and the dropped-role ownership read are called by apply,
  staged apply and bootstrap through the same routed functions, so they move
  with those commands; `engine` keeps its routed functions for apply, bootstrap
  and tests (`permission_support`, `generation_support`, `owned_targets`,
  `unrevocable_grants`, `edition_verdict`, `unsupported_temporal`,
  `check_domain_alterations`, and the `vet_*` family) and delegates each to the
  engine's body; the ones only `plan --db` called (`seal_plan_type_pins`,
  `table_expression_notes`) are deleted.

Rejected:
- **Two positions for the role-name gate.** They would be reachable only from
  `plan --db` while apply called the routed functions, so a third engine would
  answer twice.
- **Folding the cost into the seal.** It reads nothing the seal reads and
  never fails; its own method has its own default.

Pinned by `plan_session::tests` (each default with its negative case, and a
mutation of each selector fails one) and by the existing connected-plan tests,
which exercise the positions of both engines unchanged.

<a id="dec-2950-1"></a>

**DEC-2950.1. SQLite is linked through `rusqlite` with its bundled source,
behind `pbps-db`, and its crate is built before it is wired (#2950).** The
maintainer decided on 2026-11-19 that SQLite is a supported third engine and not
a stub for #2798. This entry records the library, where the connection lives and
the order of work; the first item of the plan is the code that follows it.

- **The library.** The C SQLite that applications run, through `rusqlite` with
  the `bundled` feature (SQLite 3.54.1 at the pinned `=0.43.0`), with default
  features off. The pin follows `tiberius`: the bundled SQLite version is part of
  the behaviour the design was measured against, and the study found 15 of 662
  steps differ between 3.46 and 3.54. Turning off the defaults drops a statement
  cache that is not used and a package for the browser target that would still
  enter the lock file. The C source is built by `cc`, which the release builds
  already run for the TLS provider.
- **The connection is `pbps_db::sqlite`.** It is the third driver module, the
  only file that names `rusqlite` (ARCHITECTURE constraint 9), and its types are
  its own: `Connection`, `Value`, `Record`, `Version`, with `DbError` for every
  failure. It is public and `Conn` is unchanged, so no existing `match` moves.
  The extended result code is the error's code, as decimal text.
- **It is synchronous.** The library's connection is `Send` and not `Sync`, and
  SQLite runs in the calling thread. The async `Conn` will move the connection
  into `spawn_blocking` and back, which needs only `Send`, and a transaction
  lives in the connection so it spans those calls. Nothing async is built now.
- **What a connection guarantees.** Foreign keys are set and read back at open
  and again before every transaction, because the pragma is per connection, off
  in a distribution build, on in the bundled one, and silently ignored inside a
  transaction. A path is a path: `""`, `":memory:"` and a name that starts with
  `file:` are refused, the last because the bundled build reads such a name as
  a URI whatever the open flags say. The schema is read once at open, so a file that is not a
  database is refused there, and a write-protected file is refused because the
  library would silently open it read-only. The busy timeout is 0, so a second
  deployer is refused at once and waiting for the apply lock stays a decision of
  the state layer.
- **The crate comes before the wiring.** A `Driver` variant today breaks about
  70 exhaustive matches in about 17 files that route steps 4 to 6 are rewriting;
  arms written now would be thrown away. `pbps-sqlite` has no such conflict, is
  tested on a real SQLite, and gives those steps the questions only this engine
  asks (no schema namespace, constraints without names, a rebuild as the ordinary
  path, type affinity, a per-connection `foreign_keys`) while they are cheap. The
  wiring is the acceptance of #2798.
- **Tests are ordinary tests.** SQLite is a library in the test process, so
  there is nothing for an `#[ignore]` fixture to start and no owner to register.
  They run in the `quick` and Windows jobs with the rest of the workspace.

Rejected:
- **`rusqlite` inside `pbps-sqlite`.** It breaks constraint 9 and puts the
  driver behind the engine crate instead of the transport crate, so the wiring
  would have to move it.
- **A Rust reimplementation of SQLite.** It is not at 1.0, reports an older
  SQLite, rewrites the stored `CREATE` text and the declared types, lacks
  `foreign_key_check`, and refuses files with generated columns by default.
  Revisit at its 1.0, behind the same boundary.
- **A system library.** Its version and its `foreign_keys` default differ per
  host, so no measurement would hold for another machine.
- **Keeping the library's 5 second busy default.** That is a policy about
  another deployer's lock, and it belongs to the state layer.

Pinned by `pbps_db::sqlite::tests` (each guarantee above with its negative case,
and a mutation of each fails one) and by `pbps-sqlite`'s own tests on in-memory
and file databases.

<a id="dec-2950-4"></a>

**DEC-2950.4. The SQLite version floor gates the text written into the file, not the statements only the bundled library runs (#2950).** The epic says "the
version floor gates what the emitter may write". This entry refines that
sentence, and does not repeal it: the floor is the oldest SQLite an
application opens the file with, so it gates what stays in the file, and an
`ALTER TABLE` form is a statement that pbps's own bundled library executes and
that leaves old syntax behind. Written as one function, `emit::allows_under`,
so the other reading is a one-line change.

- **What the floor gates.** Text the emitter writes verbatim and the file keeps:
  `DEFAULT TRUE` and `DEFAULT FALSE` need 3.23 (before it they are names, so the
  default would mean the text `TRUE`), and the later items' `STRICT` and
  generated columns. Below the floor such a column is answered `NotBuilt`, by
  name, and never written.
- **What it does not gate.** The in-place `ALTER` forms. Their arrival is kept in
  a table (`RENAME TO` 3.1.2, `ADD COLUMN` 3.2, `RENAME COLUMN` 3.25,
  `DROP COLUMN` 3.35, and `SET` and `DROP NOT NULL`, `ADD` and `DROP CONSTRAINT
  CHECK` and `DROP CONSTRAINT` of a foreign key 3.53.0, from SQLite's release
  notes read on 2026-11-20) and a test pins it, but nothing reads it while the
  gate is `Text`.
- **The measurement.** A file altered by the bundled 3.54.1 with each form was
  opened by 3.46.1, which reported `integrity_check` ok and enforced its
  constraints. For each form the stored `sqlite_schema.sql` after the `ALTER`
  was compared with what a rebuild by hand stores: it is the same text up to
  quotes, case and white space, and no token newer than 3.35 appears, `ADD
  CONSTRAINT .. CHECK` and the `NOT NULL` forms included. So no form leaves text
  an older release cannot parse, which is the case for not gating it.
- **What brings the gate back.** Executing the statements on a library other
  than the bundled one (a system library, or an application's own), because the
  statement itself is then run by a release that may not know the form. The
  change is `emit::GATE` set to `EveryForm`, the arrival table already in place;
  each form's test runs under both settings.
- **Within a plan, order is not a gate.** A rename rewrites the views, indexes
  and foreign keys that name the old name, and fails while any view is invalid;
  the shared scheduler already puts renames before the drops that leave a view
  dangling and a view's drop and create last, so a plain rename needs no input
  of its own. Pinned by plans run through the differ's own route.

Rejected:
- **Gating every form by its arrival (option A).** It refuses valid plans on a
  floor below 3.35 for statements the tool's own library runs and whose result
  every release since 3.35 reads. It stays one line away.
- **Gating nothing.** `DEFAULT TRUE` written for a file an older application
  opens would silently mean the text `TRUE`.

Pinned by the arrival table's test, `allows_under` under both gates, each form
that is built under both, the boolean default below and at its release, the
text of each form against a rebuild by hand, and the plan-order scenarios.

<a id="dec-2950-17"></a>

**DEC-2950.17. `Conn` reaches SQLite in the calling thread, without a row type, and only an explicit call creates the file (#2950).** `Driver` and `Conn` gain
a `Sqlite` variant. Five points in the connection type had to be decided
before the engine could be wired; this entry records each. Point 5 is the
maintainer's decision of 2026-11-23 (creating the file takes an explicit
`--create`); the other four were proposed on the issue and are recorded here as
built.

- **1. Blocking code is called in place.** `Conn`'s methods are `async` and
  borrow the connection; the module's earlier plan, to move the connection into
  `spawn_blocking` and back, does not compile for a borrow (`E0521`). SQLite runs
  in the calling thread and has no server to wait for, and the workspace builds
  tokio's current-thread runtime. So the call is made inside the `async fn`: the
  connection stays borrowed, and a dropped future cannot leave a statement
  running on another thread. The cost is that nothing else on the runtime runs
  while one call waits for another process's write lock.
- **2. The lock guard is parked on the connection.** SQLite's apply lock lasts
  as long as a guard value (DEC-2950.13), and a command carries only the
  connection between taking and releasing it. `sqlite::Connection` has one
  type-erased slot (`park`, `unpark`), because this crate cannot name the
  engine's guard. A second value is refused and handed back: replacing a guard
  would release the lock it holds. The slot is dropped after the database is
  closed.
- **3. Begin, commit and rollback are three calls with the closure's checks.**
  The apply awaits between begin and commit, so the closure form cannot hold
  it. `begin` sets and reads back foreign-key enforcement and refuses a nested
  transaction, as the closure did, because the pragma is ignored without an
  error inside a transaction. The closure form is written over the three, so
  there is one implementation. `Conn::begin`, `commit` and `rollback` call them
  for SQLite and run the framing's text for the server engines.
- **4. There is no `Row` for SQLite.** `Row` is read by column name and a
  SQLite record has positions only. `Conn::query`, `query_with`,
  `prepare_query` and `query_bounded` refuse on a SQLite connection, naming it,
  and the engine's code reads through `Conn::sqlite` and the module's typed
  functions. A neutral query that reaches one of them was written in another
  engine's SQL; the refusal is how it is found.
- **5. `connect` opens an existing file only.** The connection string is the
  file's path. A missing file is refused and nothing is created, so a mistyped
  path never becomes a new, empty database. `Conn::create` is the one entry
  that may create it, and refuses for a server engine.

Rejected:
- **Holding the connection as an `Option` and moving it through
  `spawn_blocking`.** It keeps the runtime free during a wait, and it makes a
  call abandoned half-way leave the slot empty, which every later call would
  have to tell apart from "no connection". It is the alternative if something
  on the runtime must fire during a SQLite wait.
- **A `Row::Sqlite` that looks columns up by name.** It would let another
  engine's SQL run against a SQLite file and fail at the server, or succeed
  with a different meaning.
- **`connect` creating a missing file, as the library does by default.** A typo
  in a deploy script would produce a new database with the whole schema applied
  and report success.

Not in this entry: no command can select SQLite yet (`DialectName` has no such
value), so the selections by driver that SQLite has no answer for are one named
unreachable arm until its engine and sessions exist. `Engine::lock`'s return
type, which must say when a stale lock was cleared, changes with the engine's
implementation, where it has a caller.

Pinned by `sqlite_conn_tests`: a missing file is refused and not created while
`create` makes it and server drivers refuse `create`; each row-returning call
refuses by name while statements run and bind; the three transaction calls
restore foreign keys, refuse to nest, roll back and commit; a parked value is
never replaced and is dropped with the connection.

<a id="dec-2950-18"></a>

**DEC-2950.18. SQLite answers the driver-level engine, and taking a lock reports the stale holder it cleared (#2950).** `pbps-sqlite` implements
`pbps_db::engine::Engine`, and the one selection of an engine by driver returns
it. No command can select SQLite yet; the sessions and the configuration value
come after.

- **`Engine::lock` returns `Option<LockInfo>`.** SQLite's lock clears the row of
  a holder it proves gone and takes the lock in the same call
  (DEC-2950.13), and SPEC promises the run prints whose row that was. The
  trait's `()` had no room for it, so the method returns the cleared row.
  PostgreSQL and SQL Server answer `None`: their lock is taken or refused and
  never clears anybody. The neutral caller prints one line from the row,
  `LockInfo::cleared_notice`, on standard error; no engine prints. Rejected: a
  second method that asks afterwards "did you clear someone", which would have
  to remember the answer on the connection between two calls.
- **`unlock` releases this run's lock when the connection holds its guard, and
  clears the row whoever holds it when it holds none.** The first is a command
  ending; it deletes only the row with its own token, so a run whose row was
  cleared by hand does not delete the next run's. The second is `pbps unlock`,
  whose connection never took the lock. A parked value that is not the engine's
  guard is put back and the call refuses.
- **A second lock on one connection is refused.** The slot holds one guard
  (DEC-2950.17), and replacing it would let go of the first lock.
- **Managed rows are refused by table.** Reference data is not read on SQLite
  yet. A read with no scope asks nothing and answers nothing; a scope is
  `RowsError::Unreadable` naming its table, since an empty answer would say the
  table has no such rows.
- **The provided questions.** `server_version` is the library's version,
  because the library in the process is what runs every statement.
  `partition_runway` answers an empty report: the engine has no partitions,
  and the default would say it had not declared whether it has. `capabilities`,
  `permissions`, `lock_read_gap`, `resolver_discovery` and
  `read_assertion_target` keep the trait's defaults in this entry; the first two
  are answered with the sessions, where `doctor` on a SQLite file first has a
  caller.

<a id="dec-2950-19"></a>

**DEC-2950.19. SQLite's sessions answer "does not exist here" with the true constant and refuse what nobody has written (#2950).** `pbps-cli` gains
SQLite's `PlanSession`, `ApplySession` and `Profile` row, and the last
unreachable arms of the selections by driver go. No command can select SQLite
yet.

- **Three kinds of answer, named on each method.** A feature the engine does
  not have (roles, routines, declared types, extensions, partitions, temporal
  tables, row security) answers the constant that is true for a SQLite plan,
  and refuses a plan that carries the feature, since such a plan was not built
  for SQLite. A question `pbps-sqlite` already answers calls that code in
  place. A question nobody has written the logic for refuses by name:
  `requirement`, `drop_blockers`, `rename_report` and
  `check_module_dependency_facts`. An empty answer there would read as
  "nothing blocks" or "nothing depends".
- **The role questions refuse.** `role_owned_securables`, `role_drop_facts`,
  `alike_role_names` and `principal_name_holders` are asked only to clear a
  role statement, which this dialect never plans; empty would read as "owns
  nothing" (DECISIONS 417).
- **`strategy: online` is refused by the apply's limits.** The emitter ignores
  the strategy, and the verdict type's empty list means "every one is
  honoured", which would be false.
- **`PlanSession`'s provided methods keep their refusing defaults** (the
  maintainer's decision of 2026-11-23). Read to the end, nine of them refuse
  plans SQLite can otherwise make: the two name checks, the schedule, the
  ordering by catalog, the final order, the site vetting, the support rows, the
  server limits and, when staged, the transactional rebuilds. Until they are
  overridden only a plan that creates, drops, renames and retypes nothing
  passes, which is why the configuration value comes after them.
- **Left as they are, and known not to fit.** `preflight_limits` returns
  SQL Server's verdict type, and its caller prints none of the notes SQLite's
  check produces. `Profile`'s lock wording presumes a database principal and a
  grant; SQLite's row says "process" and never offers a statement. The engine
  selected from a driver alone carries the default version floor, not the
  project's. Each is settled before a project can select SQLite.

Pinned by the tests of `plan_session::sqlite`, `apply_session::sqlite` and
`profile`: each call into real code runs on a real file, each refusal names
SQLite and what is not supported, and the lock remedy never contains a
statement.

<a id="dec-2950-21"></a>

**DEC-2950.21. `dialect: sqlite` is selectable, and the list of dialects is written once (#2950).** `DialectName::Sqlite` is the switch: the two
selections the compiler asks for (`db::driver_for`, `main::dialect_for`), and
nothing else compares a dialect by name.

- **One list.** `DialectName::ALL` is what `init --dialect` offers, what the
  published config schema lists and what the tests over every dialect loop on.
  `init` kept its own list of two names; a fourth engine would have been
  missing from it without a compile error.
- **`init --dialect sqlite` writes what the other engines' `init` writes**: the
  project file and an empty `schema/`, and never a database. A starter table
  would make `init` then `pull` refuse a directory that "already has
  declarations", and would be a branch on the engine in `init`. Creating the
  file stays with `bootstrap --create`.
- **What the plan wrote is compared with what is read back in the comparison
  form** (`lexis::layout`), not byte for byte. SQLite keeps a statement's text,
  which ends where the statement does, so a body declared with a closing line
  ending (`definition: |`, the usual way to write one) or with its `;` reads
  back without it, and exact equality rolled every such apply back as changed
  by another session. The comparison form is taken of what SQLite keeps
  (`lexis::kept`: up to the statement's `;`, measured on the library), for
  the differ too, so the next plan does not see a change either. Found by running the real binary, which is what the switch is for.
  Another body, and white space inside a string, still differ.
- **`explain --format json` names the library** that ran an in-process
  rehearsal (`library`, absent for a server rehearsal, so the server engines'
  output is unchanged). The published envelope schema gains the field and
  `sqlite` among the dialects; no format number moves (DEC-2412.3).
- **`--staged` needed nothing.** Measured through the binary: a one-change
  staged plan applies and records its checkpoint and closing entry, `--resume`
  with nothing to resume is refused naming the newest entry, and a view edit is
  refused because SQLite replaces a view by drop and create.

Pinned by `crates/pbps-cli/tests/flow_sqlite.rs`, which runs the binary on real
files with no container: each server-only command and flag refuses by name, a
mistyped path never creates a file, and
`a_view_declared_with_a_terminator_and_a_closing_line_ending_applies_and_verifies_clean`.


<a id="dec-2798-18"></a>

**DEC-2798.18. `DialectName::ALL` is the one list of engines: derive every
other list where possible, pin cross-crate enums by bijection test, name
intentional subsets, and check CI rather than generating it (#2798).** Wiring
SQLite showed that the Rust compiler catches exhaustive matches on an enum,
while hand-kept engine arrays, cross-crate mirror enums (`pbps_db::Driver`,
`pbps_dialect::support::Engine`), string matches with wildcards, doc tables,
and CI/runner registries drift silently without failing a build.

- **One authoritative list, derived wherever the crate can see it.**
  `pbps_config::DialectName::ALL` is already pinned against the JSON schema in
  `pbps-config`. Any list inside a crate that depends on `pbps-config` (such as
  `init --dialect`, `engine::validate_plan_analysis`, and all-engine test loops)
  derives from `DialectName::ALL` or matches exhaustively on `DialectName`
  rather than repeating engine literals.
- **Cross-crate enums stay separate and are pinned by bijection tests.**
  `pbps-db` and `pbps-dialect` intentionally do not depend on `pbps-config`.
  Each exposes its own `ALL` slice (`Driver::ALL`, `support::Engine::ALL`, with
  `support::declared_table()` derived from `Engine::ALL`), and `pbps-cli`—the
  crate that sees all three—verifies exact one-to-one bijection against
  `DialectName::ALL` through one shared helper, so adding or omitting an engine
  in any of them fails `cargo test`.
- **Intentional subsets are named and explain why.** A test loop over two
  engines because a feature does not apply to SQLite (network server
  connections, database roles, managed data, owned Docker scratch containers,
  multi-schema layouts) either derives from `DialectName::ALL` through a profile
  predicate (`engine::server_drivers()`, `engine::owned_test_drivers()`) or uses
  a named constant/comment stating the property, distinguishing "does not apply"
  from "forgotten when a new engine arrived".
- **CI is checked, not generated.** `.github/workflows/ci.yml` holds
  engine-specific operational detail (pinned digests, non-durable fixture
  reloads, shard splits, Windows LocalDB and native PostgreSQL installers,
  errorlog diagnostics) that cannot be templated cleanly across engines with
  different lifecycles, and generating workflows hides review diffs behind a
  code generator. Instead, `scripts/check-engine-lists.py` (standard library
  only, run in `lint`) parses `DialectName` directly from
  `crates/pbps-config/src/lib.rs` and verifies that every engine either has its
  live CI job, compatibility cell, live runner, shard entry, and ignored-test
  owner/rules or carries an explicit `in-process` marker with a reason in
  `scripts/engine-ci.json`, and appears in `docs/SPEC.md` §11.3 and
  `docs/ARCHITECTURE.md`. What no mechanical check can catch is documented in
  `docs/ADDING-AN-ENGINE.md`.

<a id="dec-2798-19"></a>

**DEC-2798.19. Optional connected engine features are associated types on
`engine::features::Features`, with a zero-sized `Absent` marker and thin
free-function entry points; `data_triggers` is the first (#2798).** Putting
engine-specific operations directly on `ApplySession` forced every engine that
lacks a mechanism to carry boilerplate stub methods and cross-engine state
wrappers (`DataWriteGuard` holding an `Option<pbps_pg::data_triggers::Guard>`
in `engine.rs`), while duplicating plan-time calls across `PlanSession`
implementations.

- **One associated type per feature on one trait.** `engine::features::Features`
  declares one associated type per optional capability (starting with
  `type DataTriggers: data_triggers::Feature<Self>`). Every engine implements
  `Features` in `crates/pbps-cli/src/engine/features.rs`, choosing either a real
  implementation (`data_triggers::Postgres`) or the module's `Absent` marker.
  Associated types have no defaults in stable Rust, so adding a feature or an
  engine stops the build until every engine makes an explicit, visible choice.
- **`Absent` is a type, not a default method.** An engine without a feature
  writes one line (`type DataTriggers = data_triggers::Absent;`) and zero method
  bodies, yet its choice stays visible in `impl Features` and exhaustive under
  the compiler.
- **The guard belongs to the feature.** Each `Feature<E>` defines its own
  associated `type Guard: Default`, projected as `data_triggers::Guard<E>` and
  carried inside generic `Transaction<E: Features>`. `Absent::Guard` is `()`, so
  engines without trigger authentication carry zero bytes and `engine.rs` no
  longer names `pbps_pg::data_triggers::Guard`.
- **Callers use the module's thin free functions.** `with_plan_dialect!` binds a
  concrete `dialect` value without introducing a type parameter `D` in scope, so
  callers cannot write `D::DataTriggers::prepare(...)` inside macro blocks.
  Module-level `data_triggers::{prepare, check, settle}` dispatch through `E`
  uniformly across `plan_db.rs`, `apply.rs`, `apply_session.rs` and tests
  without importing `Feature`. Parity tests use a small
  `const fn is_present<E: Features>() -> bool` helper to avoid `E0283` when an
  engine's associated type normalizes to generic `Absent`.
- **`Absent` refuses marked statements and never `Change::Row`.**
  `Absent::prepare` returns `Ok(())` even when a plan carries `Change::Row(_)`,
  because SQL Server applies managed reference-data rows without PostgreSQL's
  trigger authenticator. `Absent::settle` returns `Ok(false)`. `Absent::check`
  refuses any statement carrying `row_write` or `rewrites` annotations, naming
  the engine through `PlanningDialect::NAME` (`"SQL Server"`, `"SQLite"`).
- **SQLite's `Change::Row` refusal stays in `pbps-sqlite`, not in the session.**
  The session does not have to refuse a row change on SQLite, because none
  can be sealed or applied: `pbps_sqlite::validate` refuses a declared `data:`, so the
  differ is given none; `SqliteEngine::read_rows` refuses any row scope a
  recorded state carries; and `pbps_sqlite::emit::refused::row` refuses every
  `RowChange` variant when a plan is lowered to statements, which `plan` does
  before it seals and `apply` does before it connects. The session-level
  `Change::Row` check repeated the last of these and was removed, and the emitter's
  refusal is pinned in `pbps-sqlite`'s own refusal tests.

Rejected:

- **Default methods on the session trait**: an engine silently inherits "nothing
  to do" when a new capability or a new engine is added, hiding omitted support
  from the compiler.
- **A runtime capability flag**: a forgotten check becomes a silent skip at run
  time instead of a compile-time choice, and still forces every engine's
  transaction state to carry unused guard storage.
- **A macro that generates features**: one feature does not justify code
  generation, and hiding trait definitions behind a macro obscures signatures
  and compiler diagnostics.

<a id="dec-2798-20"></a>

**DEC-2798.20. Four SQL Server capabilities move onto `engine::features::Features`:
`column_collations`, `filegroups`, `cross_database` and `system_versioning`
(#2798).** Following DEC-2798.19, each of these SQL Server-only capabilities
leaves `PlanSession` and `ApplySession` for its own module under
`crates/pbps-cli/src/engine/features/`, with an associated type on `Features`.
`pbps_mssql::Mssql` names its real implementation; `pbps_pg::Postgres` and
`pbps_sqlite::dialect::Sqlite` both declare `Absent`.

- **`column_collations` (`type ColumnCollations`)**: moves
  `PlanSession::refuse_unknown_collations` (`refuse_unknown`) and
  `ApplySession::baseline_collation` (`database_default`). `Absent::refuse_unknown`
  returns `Ok(())` when no column declares a collation and refuses otherwise
  naming `E::NAME`; `Absent::database_default` returns `Ok(None)` (matching both
  PostgreSQL and SQLite, neither of which has a database-level default column
  collation).
- **`filegroups` (`type Filegroups`)**: moves
  `PlanSession::refuse_unknown_filegroups` (`refuse_unknown`).
  `Absent::refuse_unknown` returns `Ok(())`, because PostgreSQL's and SQLite's
  `validate` refuse the `filegroup` field outright. `declared_filegroups` and
  `filegroup_problems` stay in `plan_session::mssql` beside
  `engine::unchecked_filegroups`.
- **`cross_database` (`type CrossDatabase`)**: moves
  `PlanSession::compare_dependencies` (`compare`). `Absent::compare` returns an
  empty `PlannedDependencies` when no dependencies are declared and refuses
  otherwise with `"{} does not support cross-database dependencies"` using
  `E::NAME` (preserving PostgreSQL's exact wording).
- **`system_versioning` (`type SystemVersioning`)**: moves
  `PlanSession::refuse_history_references_alike`
  (`refuse_history_references_alike`),
  `ApplySession::refuse_unsupported_temporal` (`refuse_unsupported`), and
  `ApplySession::taken_history_names` (`taken_history_names`, with
  `TakenHistoryName`). `Absent` returns `Ok(())` when no table or plan uses
  system versioning (allowing ordinary cascading foreign keys) and
  `Ok(Vec::new())` when no history names are checked, and refuses
  system-versioned schemas, `CreateTable` changes carrying `system_time`, and
  non-empty history-name lists naming `E::NAME` identically for PostgreSQL and
  SQLite. Neither absent engine can reach those refusals through valid
  declarations because both dialects' `validate` refuse `system_time` outright.
- **Provided wrapper kept on `ApplySession`.** Every moved operation had
  neutral or identical `E::NAME`-parameterised behaviour across PostgreSQL and
  SQLite on all reachable plans, so all four capabilities moved completely onto
  `Features`. The provided helper `ApplySession::history_before_intent` stays on
  `ApplySession` (still calling `crate::deploy::refuse_taken_history_names` and
  then `features::system_versioning::refuse_unsupported`, in that order) to
  avoid unnecessary caller churn; `plan_session::mssql::unsupported_temporal`
  stays shared in `plan_session::mssql` because `PlanSession::server_limits`
  also calls it.

<a id="dec-2798-21"></a>

**DEC-2798.21. Move generated-column, row-security and module replacement
checks onto `engine::features::Features` (#2798).** Planning and apply call
the feature functions at their existing positions. `generation_support`,
`refuse_policy_dependents` and `check_module_rebuilds` leave the session traits.
The planning support and final-order positions still assemble multiple checks
in their existing order. `refuse_unsafe_definers` stays on `ApplySession` in
this change.

- **`generated_columns` (`type GeneratedColumns`)** has a `Postgres`
  implementation that reads the server and catalog for generated columns and
  partitioned exclusions. `Mssql` returns its existing `not_applicable` row
  about the model holding generated columns for PostgreSQL only. `Sqlite`
  returns its own `not_applicable` row and refuses generated-column and
  exclusion inputs. `Absent` supplies the shared default: a `not_applicable`
  row naming the engine when there is no generated expression edit or column
  drop or retype, and a refusal naming the engine otherwise.
- **`row_security` (`type RowSecurity`)** checks policy dependency releases
  at apply time. PostgreSQL reads the catalog. `Absent` accepts plans without
  policy changes and refuses policy changes naming the engine. SQL Server and
  SQLite both refuse policy changes during lowering, before this check, so
  the old difference on those inputs is unreachable. `check_module_dependents`
  calls the feature followed by `check_module_dependency_facts`. PostgreSQL
  planning shares the policy reader.
- **`module_replacement` (`type ModuleReplacement`)** checks catalog state
  before and after replacement on PostgreSQL. `Mssql` and `Sqlite` return
  distinct `not_applicable` rows about SQL Server's `CREATE OR ALTER` and
  SQLite's plain views. `Absent` returns the shared `not_applicable` row when
  the plan rebuilds no module and refuses otherwise, naming the engine.

In all three, `PRESENT` is true for PostgreSQL only. An implementation that
only says why its engine has nothing to check, or refuses the input, is that
engine's answer and not the check, so it declares `PRESENT = false` as `Absent`
does.

<a id="dec-2798-22"></a>

**DEC-2798.22. Definer safety answers through `engine::features::Features`
(#2798).** `ApplySession::refuse_unsafe_definers` leaves the session trait and
the three engines' implementations. The transactional close, the staged
statement close and bootstrap call `definer_safety::refuse_unsafe_definers`
where they called the method.

- `Postgres` reads each routine the plan wrote back inside the transaction
  that wrote it, with its text unchanged.
- SQL Server names `Absent`, which answers `Ok(())` for any list: the engine
  has stored routines and no `SECURITY DEFINER` form to check, which is what
  its method answered.
- `Sqlite` is its own implementation because its answer differs: it accepts an
  empty list and refuses a written routine with its existing message. It
  declares `PRESENT = false`, by the rule of DEC-2798.21.

It is apart from DEC-2798.21 only because the two together passed the size
limit of one change.

<a id="dec-2798-23"></a>

**DEC-2798.23. Table expressions and conversions answer through
`engine::features::Features` (#2798).** `ApplySession::table_sites`,
`ApplySession::vet_introduced` and `ApplySession::conversions` leave the session
trait and the engine implementations. Plan and apply call the feature functions
at their existing positions.

- `table_expressions` (`TableExpressions`) owns PostgreSQL's advisory notes,
  pre-flight vetting and statement-time checks. SQL Server and SQLite name
  `Absent`, which answers `false` for pre-flight and `Ok(())` before a statement.
  Its generic planning guard refuses new table expressions with the existing
  default wording. The SQL Server and SQLite planning overrides continue to
  omit table-expression vetting.
- `conversions` (`Conversions`) owns PostgreSQL's conversion binder. Its
  planning review defers binding errors to apply. SQL Server names `Absent`,
  which returns an empty set during apply and supplies the existing generic
  planning refusal. SQL Server's planning override continues to vet guarded
  drops alone. `Sqlite` keeps its own `USING` refusal at both positions and
  declares `PRESENT = false`. Only PostgreSQL declares `PRESENT = true` for
  either feature.

`vet_plan_sites`, `requirement` and `check_drop_requirement` stay on the session
traits because every engine vets guarded requirements. The generic planning
position checks the drop guard before the optional conversion and table
expression checks.

<a id="dec-2798-24"></a>

**DEC-2798.24. Extensions answer through `engine::features::Features`
(#2798).** `ApplySession::extension_prerequisites` and
`PlanSession::extension_seals` leave the session traits and their engine
implementations. Rehearsal and connected planning call the feature functions
at the same positions.

- `extensions` (`Extensions`) has a `Postgres` implementation because
  PostgreSQL reads, vets and seals packages. The package hint reads run in the
  same order, with create, update and move before the text search read, and
  drop after it. The opening checks and statement gates ask this
  implementation for the same provider reads.
- SQL Server and SQLite use `Absent`, which returns no prerequisite problems
  for an empty requirement and empty seals for a plan without package
  changes. It keeps both refusals naming the engine when the respective input
  names packages. Only PostgreSQL declares `PRESENT = true`.

`type_rebuild_hints` stays on `PlanSession` for declared types, including
SQLite's combined refusal for type and package changes. `prove_plan_pins`
stays with declared types and provider pins because it proves those pins
against package evidence after sealing.

<a id="dec-2798-25"></a>

**DEC-2798.25. Cluster roles answer through `engine::features::Features`
(#2798).** The presence and external rename questions leave `ApplySession`
and `PlanSession`. Both sessions use one rename evidence question at each
existing read position.

- `cluster_roles` (`ClusterRoles`) has a `Postgres` implementation that reads
  cluster roles and confirms external renames. Reconciliation uses the same
  catalog read that the baseline checksum used. A second read could accept a
  role absent from the pinned baseline.
- `Mssql` keeps the `not_applicable` rows explaining that the typed plan creates
  and renames database roles. `Sqlite` keeps its empty answers, its
  `not_applicable` rows and its refusals when an input needs cluster roles.
  Only PostgreSQL declares `PRESENT = true`.

The module has no `Absent`: no two engines give the same answer. The planning
defaults `external_role_renames` and `cluster_roles` had SQLite as their only
caller, so their text is SQLite's implementation now.

<a id="dec-2798-26"></a>

**DEC-2798.26. Database principals answer through
`engine::features::Features` (#2798).** The role membership, ownership and
principal-name questions leave `ApplySession` and `PlanSession`. Planning and
apply ask the feature at their existing positions.

- `database_principals` (`DatabasePrincipals`) has a `Mssql` implementation
  that reads the catalog for roles the plan can create, rename or drop. Apply
  reads membership before ownership. The name gate compares declared names
  before asking which principals hold them.
- `Postgres` and `Sqlite` keep their distinct refusals when asked about
  database-managed roles. Only SQL Server declares `PRESENT = true`.

`read_before_schedule` asks the feature for role memberships before the enum
step. The feature asks the engine only when the plan drops a role, so the
schedule still receives no membership facts for a plan that drops none.
`read_before_schedule` and `schedule` keep assembling their existing inputs.

<a id="dec-2798-27"></a>

**DEC-2798.27. Permission support answers through
`engine::features::Features` (#2798).** `ApplySession::permission_support`
leaves the session trait. Planning, apply and bootstrap call the same
feature at their existing positions.

- `permission_support` (`PermissionSupport`) has a `Postgres` implementation
  that checks standing row-security table owners, policy recipients, and
  permissions the server version supports, in that order.
- `Mssql` keeps its `not_applicable` row because its dialect validates
  permissions. `Sqlite` keeps its `not_applicable` row and refuses permission
  and policy inputs. Only PostgreSQL declares `PRESENT = true`. `Absent`
  holds the generic planning answer for engines that select it.

`connection_support` and `support_rows` stay on the session traits. Permission
support still runs before generated-column support, followed by the owner and
revoke checks where the engine has them. SQLite validates its connection
before asking for the rows.

Amended by DEC-3502.1 (#3502): PostgreSQL's permission support no longer checks who owns a row-security table; it keeps the refusal of an untracked table, the recipients and the version.

<a id="dec-2798-28"></a>

**DEC-2798.28. Grant safety answers through
`engine::features::Features` (#2798).** `ApplySession::baseline_grants`,
`owned_targets` and `unrevocable_grants` leave the session trait. The
transactional and staged baseline checks use the same scoped evidence as
before, and bootstrap asks the owner check by itself.

- `grant_safety` (`GrantSafety`) has a `Postgres` implementation that checks
  grants against the owners and grantors the read supplied. The stored
  table or sequence identity still determines which evidence applies across
  renames. A new target's owner still comes from the deployment role.
- `Mssql` retains its `not_applicable` rows for grants to owners and
  grantor-specific revokes. `Sqlite` keeps its refusals and neutral rows.
  Only PostgreSQL declares `PRESENT = true`. `Absent` carries the former
  generic owner row and revoke guard.

`support_rows` stays on `PlanSession`. It checks permissions, generation,
owners and revokes in the same order. SQLite still validates its connection
before any of the four checks.

<a id="dec-2798-29"></a>

**DEC-2798.29. Retained expressions answer through
`engine::features::Features` (#2798).** `ApplySession::retained_comparison`,
`ApplySession::hold_retained`, `ApplySession::verify_retained` and
`PlanSession::retained_expression_hints` leave the session traits. Connected
planning, apply and the movement checks call the feature functions at the same
positions.

- `retained_expressions` (`RetainedExpressions`) has a `Postgres`
  implementation that asks the resolver's scratch which spellings are the same
  expression, holds the retained ones before the statements, verifies them
  afterwards, and offers the verified comparison to the movement check. Only
  PostgreSQL declares `PRESENT = true`.
- The held and verified evidence is the feature's `Evidence` type. The apply
  attempt's `Transaction` carries it, as it carries the data trigger guard, so
  PostgreSQL's session state is the same `Transaction` as the other engines'.
- `Mssql` and `Sqlite` hold nothing. Each keeps its own refusal of a plan that
  carries a retained expression, and answers the comparison, the verification
  and the planning hints neutrally. The planning default
  `retained_expression_hints` is now stated in both.

The module has no `Absent`: no two engines give the same whole answer.

The transaction, statement and closing positions that hold and verify stay on
`ApplySession`.

<a id="dec-2798-30"></a>

**DEC-2798.30. Rehearsal replay answers through `engine::features::Features`
(#2798).** `ApplySession::check_rehearsed`, `ApplySession::hold_rehearsed` and
`ApplySession::confirm_rehearsed` leave the session trait. The transaction,
staged census and statement positions call the feature functions where they
called the methods.

- `rehearsal_replay` (`RehearsalReplay`) has a `Postgres` implementation that
  compares every recorded rehearsal before the first statement, locks and
  compares one record ahead of its statement, and confirms what the engine did
  after it. Only PostgreSQL declares `PRESENT = true`.
- SQL Server and SQLite shared the three trait defaults, so both select the
  module's `Absent`. It passes a plan that records no rehearsal and refuses, in
  the defaults' words, a plan that records one and a statement that runs under
  one.
- `confirm_rehearsed` (DEC-3083.1) moves with the other two: all three answer
  for the one record.

The positions, planning's `rehearsal_course` and `rehearse_connected`, and the
check that a pinned statement runs only from its saved plan stay where they are.

<a id="dec-2798-31"></a>

**DEC-2798.31. Staged attach answers through `engine::features::Features`
(#2798).** `PlanSession::staged_attach_dialect`,
`PlanSession::attach_rehearsal_hints`,
`ApplySession::recover_failed_validation`,
`ApplySession::standing_scan_checks` and `ApplySession::drop_scan_checks` leave
the session traits. Connected planning, staged apply and `baseline` call the
feature functions at the same positions.

- `staged_attach` (`StagedAttach`) has a `Postgres` implementation that reads
  the attaching tables' constraint names into the planning dialect, asks the
  resolver's scratch which indexes each attach takes, recovers a failed
  validation of the temporary `CHECK`, and finds and drops the checks left
  standing. Only PostgreSQL declares `PRESENT = true`.
- `Mssql` and `Sqlite` plan with the dialect unchanged, record no rehearsal,
  recover nothing and find nothing standing. SQLite's read of standing checks
  keeps its refusal of a connection that is not to a SQLite file, and each keeps
  its own refusal of a request to drop a check. The two planning defaults are
  now stated in both.
- `attach_rehearsal_hints` is here and not in `rehearsal_replay`: it is a
  planning question about an attach that only PostgreSQL asks, made through the
  resolver, while the replay module only holds a target to a record already in
  the plan.

The module has no `Absent`: no two engines give the same whole answer.

Neutral code keeps the decisions around these answers: when a plan is staged,
whether any check stands, the transaction `baseline` drops them in, and the
staged steps and checkpoints.

<a id="dec-2798-32"></a>

**DEC-2798.32. Declared type checks answer through
`engine::features::Features` (#2798).** `ApplySession::declared_type_replay`,
`ApplySession::capture_physical_defaults`,
`ApplySession::vet_declared_type` and `PlanSession::declared_types` leave the
session traits. The pin check, the transactional and staged apply paths, the
statement position and connected planning call the feature functions at the same
positions.

- `declared_types` (`DeclaredTypes`) has a `Postgres` implementation that seals
  the pins, requires one for every declared type and compares them with the
  database, reads the physical definitions before the statements, and compares
  what each declared-type statement left. Only PostgreSQL declares
  `PRESENT = true`.
- `Mssql` and `Sqlite` state the planning answer both inherited: a declared type
  that would be pinned and a tightened domain are refused, naming the engine. At
  apply SQL Server compares nothing, and SQLite keeps its refusals of
  declared-type pins and of a statement that leaves a type to vet. The module
  therefore has no `Absent`.
- The physical definitions leave `Transaction` for the feature's `Evidence`,
  which is zero-sized on the two engines that read none. Neutral code reads the
  map, because the movement check judges both apply paths against it, so the
  feature adds `physical_defaults` to hand it out. It is empty on those two
  engines.

This was the first of two changes to the module. Domain validation
(`ApplySession::check_domain_alterations`,
`PlanSession::standing_not_valid_domain_checks` and
`PlanSession::declared_domain_code`) has since moved into it
([DEC-2798.33](#dec-2798-33)).

Sealing and rechecking *external* type prerequisites is not part of this
capability: `seal_declared_type_pins`, despite its name, and
`seal_plan_type_review` stay for the module that owns those prerequisites. The
positions, and neutral code's use of the pins and rows a plan carries, stay where
they are.

<a id="dec-2798-33"></a>

**DEC-2798.33. Domain validation answers through the `declared_types` feature
(#2798).** `ApplySession::check_domain_alterations`,
`PlanSession::standing_not_valid_domain_checks` and
`PlanSession::declared_domain_code` leave the session traits for the module of
[DEC-2798.32](#dec-2798-32). The check as the apply's transaction opens, the
staged census of a run that is not a resume, the standing-check warnings of
connected planning and its vet before the plan is sealed call the feature
functions at the same positions.

- `Postgres` lists what each tightened domain validates, reads the standing
  `NOT VALID` checks, and vets declared domain code on the resolver's scratch.
  Planning and apply ask the scan of one answer.
- `Mssql` has no domain: no scan, no standing check and no code to vet.
- `Sqlite` refuses a tightened domain at apply. It states the two planning
  answers it inherited: the question about standing checks and declared domain
  code are refused, naming the engine.
- `StandingNotValid` and `DomainCode`, the results of those answers, and
  `tightens_a_domain` move with them. The scratch vet stays in
  `resolution::domain`, which owns the scratch's lifecycle.

Neutral code keeps the decisions around these answers: it asks for the standing
checks only when the recorded schema holds a domain, drops those of domains it
does not manage, and ends the plan on a refused vet after the scratch is
confirmed gone.

<a id="dec-2798-34"></a>

**DEC-2798.34. What a type rebuild asks of the target answers through
`engine::features::Features` (#2798).**
`ApplySession::check_enum_rebuild_census` and
`PlanSession::probe_stranded_rows` leave the session traits. The census as the
apply's transaction opens, the staged census and connected planning's probe of
stranded rows call the feature functions at the same positions.
`PlanSession::type_rebuild_hints` and `PlanSession::read_before_schedule` stay
as positions, and each engine's calls the feature for the types' part of it.

- `type_rebuilds` (`TypeRebuilds`) has a `Postgres` implementation that counts
  the enum dependents again at apply, reads the enum comments and the domains an
  array holds, finds the modules over a rebuilt enum before the schedule, and
  counts the rows an enum retype would strand. Only PostgreSQL declares
  `PRESENT = true`.
- `Mssql` rebuilds no type: nothing to count, no hint, no module and no stranded
  row.
- `Sqlite` keeps its refusal of an enum rebuild at apply. It states the two
  planning answers it inherited: reading what depends on a rebuilt enum, and
  counting the rows a retype strands, are refused, naming the engine. Its hint
  position keeps the guard that types share with extensions and then asks the
  feature, which refuses a base type in the same words. Only a caller of that
  answer alone reaches the second refusal.
- `enum_retype_strands_rows` moves with them. The probe takes the site admission
  in place of the plan's state, and its caller reads it from
  `PlanSession::site_admission`.

The module has no `Absent`: no two engines give the same whole answer.

In `type_rebuild_hints` the extension reads and the text search read stay at the
position and keep their order, the extension drop read after the search read.
`target_read` stays there too, because only the text search differ reads it. In
`read_before_schedule` the role question stays ahead of the enum question
([DEC-2798.26](#dec-2798-26)). Neutral code keeps the decisions around these
answers: it plans again around the modules found, and records the probes' notes
before it raises their refusal.

<a id="dec-2798-35"></a>

**DEC-2798.35. Sealing and proving type prerequisites answers through
`engine::features::Features` (#2798).** `ApplySession::seal_prerequisites`,
`PlanSession::seal_plan_type_review` and `PlanSession::prove_plan_pins` leave
the session traits. Bootstrap's sealing gate and connected planning's type
review and final proof call the feature functions at the same positions.
`PlanSession::seal_declared_type_pins` and `PlanSession::seal_plan_facts` stay
as positions, and each engine's calls the feature for the prerequisites' part of
it.

- `type_prerequisites` (`TypePrerequisites`) has a `Postgres` implementation
  that seals the type and provider pins a plan relies on, reads the roots of the
  routines their input paths run, and proves each planned pin against the
  package evidence. Only PostgreSQL declares `PRESENT = true`.
- `Mssql` has no such prerequisite: it refuses `trusted_roles` and then
  `pin_type_routines` in its own words, seals nothing otherwise, and refuses any
  evidence put to the proof.
- `Sqlite` states the planning answers it inherited: the two settings, a
  referenced type, a package's operator class and any evidence put to the proof
  are refused, naming the dialect. At bootstrap it keeps its refusals of the two
  settings, which name `SQLite`, and of a declared type.
- `SealedPrerequisites` moves with them and is now the answer of both the
  bootstrap seal and the saved plan's. The planning defaults for the settings,
  the saved plan's seal and the proof move with their only callers.

The module has no `Absent`: SQL Server and SQLite differ in words and in what
they refuse.

`seal_declared_type_pins` returns whether a routine still needs review, and the
position keeps it in the engine's state, because only the misspelling probe
reads it. `seal_plan_facts` asks for the prerequisites first and seals the
reviewed routines and then the routine pins where it did. Reading the routines a
type's input runs stays a reader the module shares with apply. Comparing a
target with sealed pins again (`recheck_prerequisites`, `external_catalog` and
`replay_type_pins`) and the routine pins stay on the session traits. This is the
module [DEC-2798.32](#dec-2798-32) left the sealing to, and
[DEC-2798.24](#dec-2798-24) the proof.

<a id="dec-3147-1"></a>

**DEC-3147.1. A typed SQLite COMMIT retries BUSY briefly while its transaction
remains open (#3147).** In a rollback journal, a waiting writer can hold SHARED
while trying for RESERVED. A bundled-library probe made COMMIT return code 5
in that window. The committing writer held PENDING, which bars new readers,
and the same COMMIT succeeded after the waiter released SHARED.

Retry COMMIT for up to 100 ms from the first attempt, with the connection's
busy timeout left as set. If COMMIT still fails, roll back as before. This
narrows DEC-2950.1 at transaction close. The connection still defaults to
zero wait for lock acquisition, and the ledger still selects its own timeout.

<a id="dec-2798-36"></a>

**DEC-2798.36. Replaying and rechecking type prerequisites answers through
`engine::features::Features` (#2798).** `ApplySession::external_catalog`,
`ApplySession::replay_type_pins` and `ApplySession::recheck_prerequisites`
leave the session trait. The check of an approved plan, and bootstrap before and
inside its transaction, call the feature functions at the same positions.

- `type_pin_replay` (`TypePinReplay`) has a `Postgres` implementation that
  replays a saved plan's trusted roles and its type and provider pins against
  the target, and rechecks the pins bootstrap sealed and the eligibility of
  their input paths. Only PostgreSQL declares `PRESENT = true`.
- `Mssql` has no such prerequisite: its replay refuses any pin or trusted role,
  and its recheck refuses a pin and passes the trusted roles.
- `Sqlite` has none either: its replay and its recheck each refuse any pin or
  trusted role, in their own words.
- `external_catalog` is a free function of the module and no engine's answer: it
  refuses changed `trusted_roles`, then a recorded external type without a pin,
  and then asks the engine to replay. The guard for that pin moves with it.

The module has no `Absent`: SQL Server and SQLite differ in words, and in what
their rechecks refuse.

Replay and recheck stay two answers: the recheck takes the pins bootstrap has
just sealed, with no declared type pin and no check that the trusted roles
exist. The reader of the routines a type's input runs and the routine reads on
the session traits stay where they are. `pins::seal_selected` keeps its own
PostgreSQL read, because only PostgreSQL gives it a root or a reviewed routine
to read. This is the module [DEC-2798.35](#dec-2798-35) left the comparing to.

<a id="dec-2798-37"></a>

**DEC-2798.37. The routine reads behind pinning answer through
`engine::features::Features` (#2798).** `ApplySession::selected_rows`,
`ApplySession::replaceable_rows`, `ApplySession::reviewed_input_roots` and
`PlanSession::pinned_routines` leave the session traits. The routine seal of a
plan and the routine check of an approved one call the feature functions at the
same four positions.

- `routine_pins` (`RoutinePins`) has a `Postgres` implementation that reads from
  `pg_proc` the routines a plan pins and the ones its review selected, and reads
  the roots that only a review admits on the input paths of a plan's types. Only
  PostgreSQL declares `PRESENT = true`.
- `Mssql` pins no routine: it answers that there is no pin set, refuses to read
  selected routines, and answers no input root, refusing a plan that opts in or
  holds a type pin.
- `Sqlite` has no stored routine: it answers that there is no pin set once the
  connection is its own, refuses to read selected routines, and answers no input
  root, refusing the opt-in and a type pin in its own words.
- The PostgreSQL and SQL Server readers of a type's input roots move with them.
  Type sealing and bootstrap's recheck call them there.

The module has no `Absent`: SQL Server and SQLite differ in words, and in
whether they check the connection.

`PlanSession::seal_plan_facts` is one provided body for every engine, because
the PostgreSQL and SQL Server overrides took the same steps as it. It asks for
the type prerequisites and then calls `pins::seal_selected` and `pins::seal`
itself: a function of the module for those two calls would have one caller and
no engine variation, and would go straight back into `pins.rs`, which is a
framework for a single case. `pins.rs` keeps the orchestration: the order of the
checks, the digests and the comparisons. This is the module
[DEC-2798.36](#dec-2798-36) left the routine reads to.

<a id="dec-2798-38"></a>

**DEC-2798.38. Table rebuilds answer through `engine::features::Features`, and
the staging gate stays one neutral position (#2798).**
`ApplySession::rebuild_mode`, `ApplySession::rebuild_window` and
`PlanSession::require_transactional_rebuilds` leave the session traits. The
apply transaction's opening, the three schedules and the staging gate call the
feature functions at the same positions.

- `table_rebuilds` (`TableRebuilds`) has a `Postgres` implementation that
  refuses a staged rebuild, expands a partitioned-table rebuild inside the
  planning transaction, and locks and recertifies its source as apply's
  transaction opens. Only PostgreSQL declares `PRESENT = true`.
- `Mssql` refuses a staged rebuild in the same words, refuses to expand one, and
  has no window to hold.
- `Sqlite` refuses a rebuild staged or not, refuses to expand one, and refuses
  one at the window, in its own words.
- `has_partition_rebuild` is the one predicate for the gate, the window and the
  three engines' schedules. Routing stays in each schedule, which asks for the
  expansion only for a plan that holds a rebuild. The default schedule keeps its
  own refusal.

The module has no `Absent`: SQL Server and SQLite differ in words and in what
they refuse. It keeps no evidence: the rebuild's verification stays in
PostgreSQL's planning state and in the neutral `Ordered` that finishes the plan.

The staging gate is one function for every engine,
`engine::require_transactional_rebuilds`, which apply calls over the saved plan
and planning calls twice. It was a trait method of each session, with one
function per engine behind both. It asks, in the order a plan met the refusals
in:

1. `table_rebuilds`, whether the plan's table rebuild may run as the plan will;
2. `module_replacement`, whether a replaced module may run staged;
3. then, in its own body, it refuses a staged revoke of a routine's `PUBLIC`
   execution, which would leave the routine open between two commits
   (DECISIONS 517).

It stays a neutral position because it holds three capabilities: the first two
differ by engine and belong to features, and the revoke refusal is the same for
every engine and no feature owns it yet.

`module_replacement` ([DEC-2798.21](#dec-2798-21)) gains the second answer.
PostgreSQL refuses a staged module rebuild, SQL Server passes it because
`CREATE OR ALTER` keeps the module's state, and SQLite refuses a staged trigger
replacement and then a staged view replacement. Its `Absent` refuses a staged
module rebuild in the words of the removed trait default, naming the engine by
`PlanningDialect::NAME`.

`PlanSession::refuse_occupied_relation_names` stays on its trait, for the module
that will read the target's names, because it asks whether a name the plan
creates is in use and nothing about a rebuild.

<a id="dec-2798-39"></a>

**DEC-2798.39. How a connected plan judges and orders computed columns answers
through `engine::features::Features` (#2798).**
`PlanSession::computed_column_screen` leaves the session trait, and SQL Server's
computed-column steps leave its session: the edge ordering
(`order_computed_by_edges`) and the refusal of an added call
(`refuse_added_computed_calls`), with the edge selection and the catalog
addressing they use. Planning and the catalog-order position call the feature
functions where they called these.

- `computed_column_order` (`ComputedColumnOrder`) answers two things: who judges
  a computed column that stands throughout the plan, and the order around
  computed columns, returned as which drop waits for which.
- `Mssql` screens by the catalog and orders by the edges, then refuses an added
  call. Only SQL Server declares `PRESENT = true`.
- `Absent` screens by text. Its order refuses a plan that touches what an edge
  could name or adds a computed column whose calls would be compared, and moves
  nothing: it is the provided default position's refusal, moved from it and
  naming the engine by `PlanningDialect::NAME`.

The screen is the feature's and not a `Profile` fact because it is half of a
pair: a catalog screen leaves the standing computed columns to the edges
(DEC-1460.1), so an engine that gave it and ordered by none would have nobody
judge them. One `impl` holds both answers, and a test requires `PRESENT` exactly
where the screen is the catalog's. Its one production caller holds the concrete
dialect, and nothing asks by driver.

PostgreSQL and SQLite name `Absent`: neither holds a computed column, and the
text screen is the one each answered. Their catalog-order positions have no
computed step and ask for no order, so a position that starts asking must give
its engine an answer of its own first, or `Absent` would refuse a valid plan.

`PlanSession::order_by_catalog` stays a position. The name walk, which also
places the drop precedence in the order it settles, the generated-input releases
and the carried name facts stay in the session, for the modules that will hold
them. The default position asks, in the order it refused in: the generated
inputs, the computed columns, then the names.

The module keeps no evidence: the drop precedence is made and used inside one
position ([DEC-2798.3](#dec-2798-3)).

<a id="dec-2798-40"></a>

**DEC-2798.40. The release order of generated inputs answers through
`generated_columns` (#2798).** PostgreSQL's reader of the live edges
(`release_generated_inputs`), the order it settles from them
(`order_after_releases`) and the orders a held release must not cross leave the
session and the connected seam for the module that already holds the
generated-column check ([DEC-2798.21](#dec-2798-21)). PostgreSQL's
catalog-order position and the provided default ask the feature where they ran
these.

- `Postgres` reads the live generated-column edges of every table the plan
  retypes or drops a column of, orders the retype or drop after the change that
  releases it (DEC-1316.1), and returns how many changes moved.
- `Mssql` and `Sqlite` move nothing and read nothing: no generated column exists
  in their models.
- `Absent` refuses a plan that retypes or drops a column, because the columns
  that read one are in the catalog, and moves nothing otherwise. It is the
  provided default position's refusal, moved from it and naming the engine by
  `PlanningDialect::NAME`.

SQL Server and SQLite answer for themselves instead of naming `Absent`, because
they already hold answers to the check with their own words, and `Absent`'s
release order would refuse a valid column drop. Their catalog-order positions
have no such step and ask for none, so an engine that gains a generated column
must write its release in its answer and call it from its position.

`PlanSession::order_by_catalog` stays a position. The carried name facts are
checked after the release order, as before, and stay in the session for the
module that will hold them. The default position asks, in the order it refused
in: the generated inputs, the computed columns, then the names.

The identity and expression helpers the check and the release order both stand
on (`changed_column`, `stored_column`, `release_of`, `reused` and `unreleased`)
stay beside the engine seam. Their production users are now all in the module;
they stay where they are until a later change has a reason to move them. One
`release_of` answers both, so the check and the order agree on what releases an
input.

The release order keeps no evidence: what it settles is the plan itself.

<a id="dec-2798-41"></a>

**DEC-2798.41. The two logical replication rows of the final order answer
through `engine::features::logical_replication` (#2798).** The `logical_slots`
row (the slots that will decode the rows a new partition takes from its
DEFAULT, [DEC-1788.1](diff.md#dec-1788-1)) and the `numbered_column_fills` row
(the publications and slots that will miss the numbers a new identity or
`serial` column gives the rows already there, [DEC-1890.1](diff.md#dec-1890-1))
leave the session, the connected seam and the planning defaults for one module.

The numbered-column fills are logical replication's too. The identity or serial
column only selects the plans the row is about. What the row then reads and says
is which publications and logical slots will not receive the numbers, so both
rows answer one question: what the plan's data changes do to logical
replication consumers. The publication refusals are not these rows and stay
where they are.

- `Postgres` reads its logical slots, and for the fills the publications over
  each table too. It reads nothing for a plan a row does not select, and lists
  what it finds without refusing.
- `Mssql` answers `not_applicable` to both, each in its own words.
- `Sqlite` answers `not_applicable` to both and refuses what its model does not
  hold. Its slots answer refuses a partition made beside a DEFAULT and every
  partition change, under the sentence about partitions and replication slots,
  because that is where SQLite refuses them today. Its fills answer refuses a
  new identity or sequence column. Neither answer reads the file, so neither
  checks the connection: SQLite's position does that first.
- `Absent` is the provided default position's two refusals, moved from it and
  naming the engine by `PlanningDialect::NAME`.

SQL Server and SQLite answer for themselves instead of naming `Absent`: their
words differ from it, and SQLite refuses more.

`PlanSession::check_final_order` stays a position, and each body asks the two
rows after its drop blockers, the slots first. The four bodies are not one:
each asks its own drop blockers, and SQLite also checks its connection and its
module kinds before them. One shared body waits until drop blockers answer
through a feature. The provided default asks the drop blockers, the slots and
then the fills, in the order it refused in. The helper that composed its rows
is gone: kept, it could only have asked `Absent` by name, past the engine's own
answer.

Neither answer keeps evidence: each makes one row of the plan.

<a id="dec-2798-42"></a>

**DEC-2798.42. The partition tool's inventory and the baseline's handover
catalog answer through `engine::features` (#2798).**
`PlanSession::maintained_partitions` leaves the planning session for
`partition_maintenance`, with its result `MaintainedParent`: the parents `pull`
and `init --from` declare with external partitions
([DEC-1533.1](pull.md#dec-1533-1)). `ApplySession::handover_catalog` leaves the
apply session for `handover_catalog`: the catalog evidence `baseline` judges a
held partition's handover by ([DEC-1852.1](pull.md#dec-1852-1)). Each method
was wholly its capability's, so neither stays on a session as a position, and
its caller asks the module's dispatch function.

- `Postgres` reads its catalog: pg_partman's where the extension is installed,
  with the same grant message when its `part_config` cannot be read, and the
  database's identity and relations for the handover.
- `Mssql` answers that no parent is maintained and that no evidence is
  recorded, without checking the connection.
- `Sqlite` answers the same two, after refusing a connection that is not to a
  SQLite file.

Neither module has an `Absent`. Both reads were required methods, because an
engine that was never asked must not read as one with nothing to report: an
`Absent` that answered an empty list or `None` would be exactly that, and SQL
Server's and SQLite's answers differ by the connection check. An associated type
has no default, so a new engine still does not compile until it names an answer.

`MaintainedParent` is the module's because only this read returns it. The
refusal of a handover stays with `baseline`, which keeps its parent-and-bound
refusal where the answer is `None`.

Nothing is kept for a later step: each answer goes back to the caller that
asked.

<a id="dec-2798-43"></a>

**DEC-2798.43. What the connected server says of running a plan answers through
`engine::features::server_verdict` (#2798).** The `EditionVerdict` that
`plan --db` reads and apply asks again leaves the two sessions and the planning
defaults for one module. It is not named `edition_limits`, as the census had it:
only SQL Server's answer is about an edition. The module answers two functions,
one per stage, so that SQLite's one preflight stays whole and its library's
stage stays inside its answers.

- `Postgres` answers that nothing is refused, without reading or checking the
  connection.
- `Mssql` reads the server's edition and judges the plan by it, at both stages.
- `Sqlite` refuses a connection that is not to a SQLite file, then any
  `strategy: online`. Then it checks the connection's settings, the library and
  the ledger, and notes the version floor. At apply it also probes that the file
  can be written.
- `Absent` is the provided planning position's first refusal and its neutral
  verdict, and gives the same answer at apply, so an apply neither refuses what
  the plan accepted nor accepts what it refused.

`PlanSession::server_limits` and `ApplySession::preflight_limits` stay
positions. The planning one also answers for system-versioned tables: SQL Server
reads them, SQLite refuses them, PostgreSQL asks nothing, and the provided
default refuses a plan that asks whether the server takes them. PostgreSQL's
apply position checks its unlogged relations first. So neither method has one
shared body. The default's temporal refusal stays beside its position
(`defaults::server_temporal`). `system_versioning`'s `Absent` is not its home:
that answer must accept an ordinary cascading foreign key, which this refusal
does not.

SQL Server's read of the temporal tables the server cannot take moves to
`system_versioning::Mssql::unsupported_temporal`, which the planning position
and that module's apply check both call. This supersedes the end of
[DEC-2798.20](#dec-2798-20)'s last sentence, which kept it in
`plan_session::mssql`; the wrapper the same sentence keeps on `ApplySession`
stays.

`Absent` answers spell the engine in two ways: `E::NAME`, which is
`PlanningDialect::NAME` (`SQLite`), and `Dialect::name()` (`sqlite`). The rule
here: where a shipped engine selects an `Absent`, the answer keeps the spelling
of the default it replaces, because a user reads it. No shipped engine selects
this one, and it keeps the replaced default's `Dialect::name()` all the same.

Nothing is kept for a later step: each answer goes back to the position that
asked.

<a id="dec-2798-44"></a>

**DEC-2798.44. How the engine reads declared values and what a plan costs
answer through `engine::features` (#2798).** The two modules take what the
planning session's `misspelt` and `operational_cost` answered.

`value_spellings` (`ValueSpellings`) answers how the engine reads every declared
value ([DECISIONS 101](data/declared.md#decision-101),
[106](data/declared.md#decision-106)). It is not named `row_spelling`, as the
census had it: partition bounds, partitions' own defaults and ambiguous literals
are in the same answer.

- `Postgres` asks its server, and is told whether a routine on a type's input
  path still awaits review, so that a probe that would run it is left unasked
  ([DEC-2181.2](apply-guard.md#dec-2181-2)).
- `Mssql` asks its server. It has no such review.
- `Sqlite` reads nothing: it refuses declared rows and partitions by table, and
  otherwise answers empty, without checking the connection.

`PlanSession::misspelt` stays a position. PostgreSQL's passes the flag its
session keeps from the type review, an earlier position of another capability;
SQL Server's and SQLite's pass `false`. The feature is handed a value and never
the session's state, and the three bodies stay three until that review's state
has a neutral reader. The module has no `Absent`: every engine reads back what
it stores, and there is no neutral answer to what that is.

`operational_cost` (`OperationalCost`) answers what the plan costs the target.
`PlanSession::operational_cost` was wholly this capability's, so it leaves the
session, and `plan --db` asks the module's dispatch function where it asked the
session.

- `Postgres` and `Mssql` estimate the changes each has measured from their
  catalogs, as they did. A failure to measure is an unavailable answer and never
  a refusal (ADR-0012 §3).
- `Absent` is the provided default's report that there is no measurement. SQLite
  names it, so its answer keeps the default's spelling of the engine,
  `Dialect::name()`, as [DEC-2798.43](#dec-2798-43) says: `plan --db` reports
  `sqlite`.

Neither module keeps anything for a later step: each answer goes back to the
caller that asked.

<a id="dec-2798-45"></a>

**DEC-2798.45. Which names a connected plan's target already holds answers
through `engine::features::target_names` (#2798).** The planning session's
`refuse_occupied_relation_names`, `key_name_holders` and `later_name_resolves`
were each wholly this capability's, so they leave the session, and their callers
ask the module's dispatch functions where they asked it. This fulfils the last
paragraph of [DEC-2798.38](#dec-2798-38), which kept the first of them for this
module.

- `Postgres` compares the names the plan creates with what the inventory left
  unmanaged or could not read, and reads the target for the two later-name
  questions bootstrap asks.
- `Mssql` and `Sqlite` refuse nothing at the first question, because each asks
  about the names later in its plan. Both refuse the later-name questions in
  `Absent`'s words.
- `Absent` is the removed provided methods: it refuses a plan that creates a
  name, and both later-name questions, so that an engine that was never asked
  does not read as one where nothing holds a name. It spells the engine with
  `Dialect::name()`, as the methods it replaces did: SQL Server and SQLite give
  the later-name words through their own answers, and what a user reads keeps
  its spelling ([DEC-2798.43](#dec-2798-43)).

`PlanSession::check_names_against_catalog` stays a position: PostgreSQL's also
checks unlogged relations, SQLite's walks the inventory its session caches for
the schedule too, SQL Server asks nothing there, and the provided default keeps
its refusal of a plan that names something. PostgreSQL's namespace read moves to
`Postgres::refuse_created_name_occupants`, a function of the marker and not an
answer of the trait, because only PostgreSQL's position has a read to make. What
it returns stays `engine::NameFacts`, which that session keeps for the
catalog-order position to replay (#1767), so the module keeps nothing for a
later step.

The later-name lookup moves with it to `Postgres::resolves_now`, which the
module's answer and PostgreSQL's schedule both call, and so does the conversion
of a key-name holder. The schedule's own read of the holders stays where it is:
its refusal is worded for that step.

No name walk moves. PostgreSQL's replay and SQL Server's collation walk at the
catalog-order position, and SQLite's inventory walk at both name positions, stay
where they are.

<a id="dec-2798-46"></a>

**DEC-2798.46. What a plan that leaves a relation unlogged asks, the dependency
facts and the text search hints answer through `engine::features` (#2798).**

`unlogged_relations` (`UnloggedRelations`) refuses what the target, or the
engine, cannot take of the tables and partitions a plan leaves `UNLOGGED`
([DEC-1489.1](diff.md#dec-1489-1),
[DEC-1595.1](diff.md#dec-1595-1)).

- `Postgres` reads the keys that reference an unlogged partition's parent, then
  the publications that list a table made unlogged. Planning and apply both ask
  it, because both ran the two checks in that order over the same arguments.
- `Sqlite` has no unlogged table and refuses from the plan alone. Its session's
  name walk calls the marker's function where the check stood, so both positions
  that walk still ask it after the inventory read.
- `Absent` is the provided catalog-name position's second refusal, moved from it
  and naming the engine by `Dialect::name()`, as it did. SQL Server selects it:
  its dialect refuses to declare an unlogged table, and neither of its positions
  asks. A position that starts asking must choose its answer first, as
  [DEC-2798.39](#dec-2798-39) says of its `Absent`.

`PlanSession::check_names_against_catalog` and
`ApplySession::preflight_limits` stay positions. SQL Server's and SQLite's
pre-flights are the same call, but one body for all three would ask
`unlogged_relations` for them too: SQL Server's selection would then refuse what
its pre-flight accepts, and SQLite's apply would gain a refusal. The provided
catalog-name position keeps its refusal of a plan that names something, then
asks the engine's selection.

`dependency_facts` (`DependencyFacts`) reads the catalog facts of
[DEC-2987.1](resolver.md#dec-2987-1). It is not named `resolver_facts`, as the
census had it: the narrowing of rebuild candidates reads it with no resolver
selected ([DEC-2987.5](resolver.md#dec-2987-5)).
`PlanSession::dependency_facts` was wholly this capability's, so it leaves the
session, and both callers ask the module. `Postgres` reads its catalog.
`Absent`, which SQL Server and SQLite select, answers `None` as the provided
method did: no facts, which keeps the plan-level answer and every candidate
rebuild.

`text_search_hints` (`TextSearchHints`) records what stands on each text search
object a plan would alter in place ([DEC-2728.4](pull.md#dec-2728-4)).
PostgreSQL's type-rebuild hints position asks it between its two extension
reads, where the read stood, and stays a position. `Postgres` reads the
dependents. `Absent`, which SQL Server and SQLite select, adds nothing and
replaces no default: the differ refuses an in-place alteration whose object has
no entry or whose target was not read, so an absent entry never reads as an
object nothing stands on.

None of the three modules keeps anything for a later step.

<a id="dec-2798-47"></a>

**DEC-2798.47. The proof a recording asks before it takes missing objects out of
a state answers through `engine::features::recording_visibility` (#2798).**
`bootstrap`, `baseline` and a forced `snapshot` record the uids of what the
database holds, not every uid the ids file names
([DEC-1600.1](identity.md#dec-1600-1), [DEC-1606.1](identity.md#dec-1606-1)). A
table or role the catalog read did not return leaves the state only once the
engine proves it is absent and not hidden from the login.

`ApplySession::recording_absence` was wholly this capability's, so it leaves the
session whole and the three recordings ask the module where they asked the
session, at the same line and with the same `?`. Each engine's body moved as it
was:

- `Postgres` answers that nothing is hidden, without reading or checking the
  connection: a role reads every row of `pg_class`, and a missing role is the
  cluster's.
- `Mssql` proves the tables visible (DEC-1192.1), then the roles absent
  (DEC-1606.1), and reads nothing for an empty list. `absent_roles` and
  `prove_tables_absent` are its private functions, and so is the refusal's
  wording that `engine.rs` held, with its test.
- `Sqlite` checks the connection first, even with nothing missing, then
  compares the catalog, in a transaction or not, and refuses roles.

The tables come before the roles in each body, so a refusal about a table is the
one an operator reads when both are hidden.

The module has no `Absent`. The method was required and had no default, and an
answer from an engine nobody asked would read as "proven absent": a hidden table
would be recorded as one that is gone. `PRESENT` says that the engine proves
absence by a catalog read, so `Postgres` being false does not say PostgreSQL
cannot record. The module has no evidence type: the roles it returns are what
the recordings already hand to `without_roles`.

The census put "the database-principal residue" here once. It is SQL Server's
`absent_roles`, the role half of this one proof, and it is not
`database_principals`': that module's `Postgres` refuses every question about a
role a plan manages, where a recording asks every engine and PostgreSQL must
answer.

No position stays, and nothing is kept for a later step.

<a id="dec-2798-48"></a>

**DEC-2798.48. A pure predicate over a plan lives in a neutral crate, and neutral
code names no engine crate (#2798).** A neutral default decides "does this plan
ask for X" by the selector its engine's step uses. When that selector was written
for the first engine that needed it, the default called that engine's crate, and
an engine author reading "none" found something PostgreSQL- or SQL Server-shaped
in it. The maintainer decided on 2026-12-02 (#2798 comment 7333594241, item 2)
that a pure predicate over a plan lives in a neutral crate, not in the crate of
the first engine that needed it. The engines' steps keep selecting with the same
function, so [DEC-2798.4](#dec-2798-4)'s rule that a default cannot be narrower
than its step still holds.

What moved, with each new path stated in model terms (a finite retention, a
cascading key) and not in an engine's:

| Was | Is |
|---|---|
| `pbps_mssql::temporal::needs_the_question`, `cascades` | `pbps_model::temporal::{needs_the_question, cascades}` |
| `pbps_mssql::edition::rewrites_every_row_on_standard` | `pbps_model::column_adds::not_null_with_default` |
| `pbps_pg::table_expressions::carries`, with `judged`, `domain_code`, `has_value`, `exclusion_holds_expression` and `emit::over_the_replacement` | `pbps_model::table_expressions` (`has_value` and `exclusion_holds_expression` stay private to it) |
| `pbps_pg::type_refs::declared::seal` | `pbps_diff::identity::type_refs::declared_type_pins` |

`carries` cannot move alone: it asks the five helpers, which are pure over model
types, so they move as one module. The two renames say the plan fact: "standard"
is a SQL Server edition, and `pbps_diff::order::seal` is another function. No
engine crate keeps a re-export, so no `pbps_pg::` or `pbps_mssql::` path remains
for the next author to reach for. `pbps-model`'s crate doc and the crate table in
`docs/ARCHITECTURE.md` now say that such questions are the one thing that looks
like engine knowledge there.

[DEC-2798.43](#dec-2798-43) stands: `defaults::server_temporal` keeps its position
and its answer, and calls the model function.

**`online_requests` does not move.** It asks the T-SQL emitter whether a change's
statements carry `WITH (ONLINE = ON)` (`pbps_mssql::emit::takes_online` emits the
change twice and compares), so it is the engine's answer and not a predicate over
a plan, and copying the rule would be the second list that function's comment
forbids. It stays in `pbps-mssql` for SQL Server's own step. So
`server_verdict::Absent::check` no longer calls it: it refuses any change whose
`strategy.online` is set, with its message unchanged, and a NOT NULL column with a
default through the model function. The maintainer chose this on 2026-12-02,
from an option that gave these reasons: a "none" for a check refuses only an input that exists solely for that
check ([#2798 comment 7223205007](https://github.com/pongbiphang/pbps/issues/2798#issuecomment-7223205007)),
the online hint is such an input, SQLite's own step already refuses every online
hint, and no shipped engine selects this `Absent`. Two expectations changed with
it: an online hint on a persistence change is refused (it was accepted), in
`absent_refuses_nothing_without_an_online_hint_or_a_rewrite_and_names_the_dialect`
(renamed, and its case moved to the refusal test) and in the `plan_session.rs`
test `an_online_hint_a_defaulted_required_column_or_a_temporal_table_is_refused_by_the_server_default`.

**`apply_session::selected` is selection, not a capability.** It turned a driver
into a dialect with three arms that repeated `dialect_for`'s. It is now
`dialect_for(db::dialect_of(driver))`, where `db::dialect_of` is the exhaustive
inverse of `db::driver_for`, so a new engine is a compile error in each.
[DEC-2798.2](#dec-2798-2) stands: the apply service never selects again, and
`selected` is the preserved adapters' one line. The test helper
`driver_to_dialect` in `engine.rs` gave way to the production function, and
`dialect_of_inverts_driver_for_over_every_driver_and_dialect` keeps the explicit
pairs so the two production functions are not only checked against each other.

**A test keeps it so.** `resolver/server/structure_tests.rs` reads
`engine/plan_session.rs`, `engine/apply_session.rs` and every
`engine/features/*.rs` and requires that their neutral parts name none of
`pbps_pg`, `pbps_mssql` and `pbps_sqlite`. What is neutral is read from the file,
not listed: an `impl` whose header names an engine crate is that engine's, and so
is every other item that only such blocks of one crate use (`PostgresEvidence`,
`order_after_releases`, `vet_table_expressions`). A helper that two engines share,
or that a neutral item such as an `Absent` calls, is neutral, and so is any
`use` that names an engine crate, so a helper cannot be hidden by moving it
behind an engine's marker type. The rule reads production code only and matches
names as words. It does not read `features.rs`, `engine.rs` or `profile.rs`,
which name the engines to choose or route to them.

No engine's answer, message or order changes. `Absent` of `server_verdict` is
the one answer that changed, and no shipped engine selects it.

<a id="dec-2950-22"></a>

**DEC-2950.22. A SQLite transaction with foreign keys off is held by a guard
that restores both switches and reads them back (#2950).** A table rebuild
drops the old table. With enforcement on, that drop deletes a `CASCADE` child's
rows, rewrites a `SET NULL` child's and is refused for a child with no action.
`Conn::begin_without_foreign_keys` turns enforcement off before `BEGIN
IMMEDIATE`, because inside a transaction the pragma succeeds and changes
nothing, and returns `ForeignKeysOff`, which borrows the connection until the
transaction ends. The rebuild also turns `legacy_alter_table` on for its
rename.

Measured on the bundled library: neither `COMMIT` nor `ROLLBACK`, a rollback to
a savepoint or an automatic rollback resets either pragma. Left on,
`legacy_alter_table` makes a later in-place rename leave child keys and views
naming the old table. So every way out of the guard, drop and unwinding
included, sets `legacy_alter_table` off and `foreign_keys` on and reads both
back. The read-back is not ceremony: where a rollback has failed, setting
`foreign_keys` succeeds and is ignored.

- **A restore that cannot be confirmed closes the connection.** No later call
  can run with foreign keys off, and closing rolls back what is open. The
  connection is an `Option` behind one accessor, so a new call site cannot miss
  the state. A flag beside it would have cost about as many lines and would have
  left the failed transaction open.
- **Committed and closed is not an error.** The changes are in the database, and
  an error would be reported as "nothing was applied".
- **While the guard holds the transaction, `commit` and `begin` on the
  connection refuse.** Otherwise a caller that committed around the guard would
  be told by it that the commit failed.
- **SQL on a held connection may neither control the transaction nor set a
  pragma.** The same `COMMIT` or `ROLLBACK` written as SQL, and a pragma that
  outlives the guard (`query_only`, measured), came back in one review round
  after another. SQLite's authorizer is asked while a statement is prepared, so
  a denial leaves nothing in effect and stops a batch there. It denies `BEGIN`,
  `COMMIT`, `END`, `ROLLBACK` and every pragma given a value, except those whose
  value names what to read in the catalog. Denying every pragma was rejected:
  the catalog is asked through them inside the transaction, and full-text and
  R-tree tables stop working (measured). A pragma with no value changed no
  setting (measured over `pragma_list`). **Savepoints are allowed:** none ends a
  transaction that `BEGIN` opened (measured), and the ledger is written under
  one. The connection's own statements pass by a flag, and `prepare_authorized`,
  which needs the one authorizer a connection has, applies the rule under its
  own and puts it back. `ATTACH` is not denied.
- **Once that transaction has ended, nothing runs until the guard is gone.** A
  rollback on the connection, or a statement that rolls the whole of it back,
  leaves the connection committing each statement by itself with foreign keys
  still off. The refusal is in the one accessor above; a statement that ends the
  transaction fails, which stops its batch. Leaving this to the caller, to stop
  at the first failed statement, was rejected: one forgetful caller writes
  orphans that stay.
- The guard borrows `Conn` and not the SQLite connection inside it, because
  apply and the rehearsal run statements and session checks on `Conn`.

<a id="dec-2950-23"></a>

**DEC-2950.23. Foreign keys around a rebuild are asked table by table, by the
rehearsal's `resolution`, before and after (#2950).** Measured on the bundled
library: `PRAGMA foreign_key_check` of a parent returns nothing while a child's
rows are orphaned, because it checks the keys of the table named and not the
keys that name it. The unqualified pragma raises "foreign key mismatch" on one
key whose parent columns are not a key, and answers for no table at all.
`resolution` already asks every table that has a key, one at a time, and
records a mismatch as that table's finding. `rehearsal::compare` holds the
rehearsal's sequence around it: only what failed after and not before is the
plan's. **That is a verdict taken with enforcement on.**

Taken with enforcement off, as it is around a rebuild, it is not reliable.
Measured on the bundled library, a statement compiled so carries no foreign key
check and no foreign key action: a parent gone from under a child with no rows,
and a write that reaches such a child through a trigger, go unsaid. And with
either setting `new_since` compares a table's findings, not each key's, so a key
broken beside one that had already failed goes unsaid; with enforcement on a
parent already gone is such a failure, with it off it is none. Asking the
catalog for a missing parent beside the compiled write was tried and taken out:
it made that same failure with enforcement off and hid the next key. Where the
verdict for a rebuild is taken is #3265.

A verdict over only the rebuilt tables and those whose keys name them was
rejected: it would be a second implementation of the same question, and
`resolution` covers its tables.

A limit of `new_since`: orphaned rows are compared by their count for each key,
not by which rows they are.

<a id="dec-2950-24"></a>

**DEC-2950.24. A SQLite table rebuild is one change that writes every statement, followed by the changes it performs, which write none (#2950).**
`TableChange::RebuildTable` carries the table as it stands and as it is declared,
under its own risk class `table-rebuild`. The column, constraint and index
changes it performs stay changes: they are its parts, the changes of that table
a rebuild can perform that follow it with nothing between. Membership is
positional, with no marker on the wire. Policy, reports, probes, declared forms,
the read-back guard, plan names and drop requirements keep matching them, and
their own risk classes stand. A change of a rebuilt table a rebuild can perform
that stands anywhere else is refused by the emitter, as is a table rebuilt twice
in one plan; the rebuild reads the plan for both, so no other change does. A
rename is no part: it runs before, and the copy finds the values under the new
name. A table is the same table here as to SQLite, ASCII case ignored: a change
under another spelling is a part where it follows its rebuild, and is refused
where it stands apart, as is a second rebuild.

Folding the changes into the rebuild's own payload was rejected. Every consumer
that matches a change would stop seeing them, and one that misses does so
silently; a miss here is a refusal.

The parts must make the whole difference: applied to `before` they must give
`after`, descriptions aside, or the emitter refuses. Otherwise the statements
could do what no risk class named. One function says both whether a change is a
part and what it does to the table, so the two cannot disagree. A part that asks
for what a rebuild does not write fits no table: external partitions, a
conversion, a clustered unique or index, a nonclustered primary key, a parent's
rehearsal. Each foldable variant names every field there, so a new one has to be
decided.

A declared `CHECK` that qualifies a column by its table's own name is refused by
name: the table is created under another one, where SQLite answers `no such
column`. An index is created after the rename, so a filter may qualify.

The statements are: create under the intermediate name, copy, drop, rename,
create the declared indexes (no copy in the one case of DEC-2950.28). `legacy_alter_table` is on around the rename:
without it SQLite reads the schema's views and triggers again at the rename, and
one that names the dropped table fails it. A part counts no statement and its
rebuild counts them all, and the parts' drop requirements are checked before the
rebuild's first statement. The count and the lowering are one function, so a
review counts no statement that could not be emitted. A rebuild is refused on a
staged plan and in a standalone SQL export.

The statements need a transaction with foreign keys off: with them on, the
`DROP TABLE` deletes the rows that cascade from the table. The first statement is
marked for that, with what the database has to be asked beforehand. Apply and the
connected rehearsal open that transaction from the mark (DEC-2950.25) and ask the
database before the statement (DEC-2950.27); a rehearsal that opens no
transaction refuses it. The differ makes no such change yet. The mark does not
hold all that is asked: the precheck also refuses a table that has a trigger, or
anything `rebuild::unrestatable` names, since the statements restore only the
declared indexes.

Since #3291 the change also carries the order the database holds the table's
parts in and whether it has statistics (DEC-3291.1, DEC-3291.4): the statements
write the first and end with `ANALYZE` for the second.

<a id="dec-2950-28"></a>

**DEC-2950.28. A rebuilt table keeps its columns in the database's order, and a row its rowid unless a column becomes the key that is the rowid (#2950).**
The columns that stay are written in the order the database holds them, and the
added ones follow in the declaration's, whatever order the declaration gives the
rest (maintainer decision 1 of 2026-12-03, #2950 comment 7371551282): column
order is no part of the model's equality, so a rebuild does not move what no one
asked to move.

Each row keeps its rowid where the table has no rowid-alias key (an `integer`
primary key of one column) before or after, or keeps the same one. The copy lists
the alias column, which carries the rowid, since naming both would give one value
twice. With no alias key it lists the first of `rowid`, `_rowid_` and `oid` that
no column of either table takes, written bare, and is refused where all three are
taken: the rows would be numbered anew without a word.

Where a column that stands becomes the alias key, the declaration says that
column is the rowid from now on, so each row's rowid becomes its value: measured
on the bundled library, a row of rowid 17 and `id` 42 has rowid 42 afterwards.
Requiring the two to be equal beforehand was rejected: it would refuse nearly
every such change. Also measured: a duplicate value fails the copy (`UNIQUE
constraint failed`), as does one that is no integer (`datatype mismatch`; text
that reads as an integer is converted), but NULL is given a number without a
word, even where the column is declared `NOT NULL`. So the mark requires that the
column hold no NULL.

Where every column gives way and an added `integer` key is the rowid, there is
nothing to list and no copy is written: the mark says the table must hold no row.

<a id="dec-2950-25"></a>

**DEC-2950.25. A rebuild's verdict is taken inside its transaction, with foreign key enforcement switched on by the library's own setting (#2950, #3265).**
One function, `PlanTransaction::open`, picks the transaction from the statements:
the guard of DEC-2950.22 where one is marked, the dialect's own otherwise. Apply
and the rehearsal both use it. Committing a guarded one takes the verdict first
and rolls back on a finding, so there is no commit of a rebuild without it:
`rehearsal::compare`, which holds the foreign key check and `resolution`, with
the state before taken as the transaction opens. Only what failed after and not
before is the plan's (maintainer decision of 2026-12-03, #2950). What could not
be asked before is reported and not refused.

DEC-2950.23 found the verdict unreliable with enforcement off, which the whole
transaction is. SQLite's documentation says `PRAGMA foreign_keys` has no effect
inside a transaction, and measured it changes nothing there.
`sqlite3_db_config(SQLITE_DBCONFIG_ENABLE_FKEY)` is not bound by that: measured on
the bundled library, switched on inside `BEGIN IMMEDIATE` it enforces (an orphan
insert is refused) and reports what only a compiled key shows; switched off again
nothing has cascaded, the rows stand and the transaction commits. The
documentation of the pragma promises nothing about this, so one test pins the
behaviour: a bundled library that changes it fails that test and not an apply.

`ForeignKeysOff::enforcing` holds the switch. While it is on, only questions run:
the connection is `query_only`, which its SQL cannot set back, since with
enforcement on a write would cascade in a transaction whose statements were
reviewed with it off. The question is handed the connection itself, which every
catalog question takes, so the engine refuses a write where the type cannot.
Both settings are restored on every exit, unwinding included, and read back; a
connection on which that cannot be confirmed is closed.

Apply and the rehearsal ask no schema test (a rename of a column to its own name,
which reads the whole schema again): maintainer decision 2 of 2026-12-03, #2950
comment 7371551282. It reports breakage that predates the plan, and misses a
trigger on another table that writes into the changed one (measured).

The verdict does not stand in for the drop blockers. A column or an index that a
rebuild leaves out is asked about as one dropped in place, since a `SELECT *`
view loses the column and still resolves. What a part is not refused for is only
that SQLite has no statement for it (a retype, a primary key replaced, a unique
constraint dropped), which the rebuild writes. The checks read the catalog as it
is, so they still refuse a key column dropped with its key, and a unique index a
foreign key needs replaced in the same rebuild; narrowing that is for the change
that first plans a rebuild.

Rejected: leaving the verdict to the rehearsal, which `--no-rehearse` turns off,
and committing first, which cannot be undone. Not covered, and left to #3265:
`new_since` compares a table's findings and not each key's.

<a id="dec-2950-26"></a>

**DEC-2950.26. SQL on a held connection may set `legacy_alter_table`, and no other pragma (#2950).**
This narrows DEC-2950.22, which denied every pragma given a value. A rebuild's
statements switch `legacy_alter_table` on around its rename and off after it, and
they are the plan's own reviewed statements, so they run as written rather than
through a method of the guard that the executor would have to know to call. The
setting touches no row, and every exit from the guard sets it off and reads it
back. The guard's method that set it is gone.

<a id="dec-2950-27"></a>

**DEC-2950.27. Before a rebuild's first statement the database is asked what the statements would otherwise lose or change in silence (#2950).**
The mark of DEC-2950.24 carries what the plan assumed. Asked inside the rebuild's
transaction by apply and by the rehearsal, each answer that is not the expected
one, or cannot be read, refuses by name with nothing written:

- `foreign_keys` reads 0, so the statement is not running on a plain transaction;
- the table is there, and `rebuild::unrestatable` names nothing of it;
- the table has no trigger. One an earlier statement of the plan dropped is gone
  and passes;
- every index made by `CREATE INDEX` is one the mark lists, so none is lost with
  the old table;
- the physical column names, in order, are the mark's: schema equality ignores
  order, so drift cannot see a reorder, and the copy lists columns;
- where the primary key changes, no foreign key references the table without
  naming a column, which would move with the key;
- a column that becomes the rowid holds no NULL, and where an added column does,
  the table holds no row (DEC-2950.28).

Changed by DEC-2950.44: the third bullet is gone. The table holds the triggers
the plan writes again from stored text, and no others, each with the plan's
text. The fourth stands: an index no declaration holds still refuses.

Apply also asks its baseline question again inside a rebuild's transaction,
before the first statement, and refuses a database whose drift checksum is no
longer the plan's. SPEC §7.6 promises that a change another session makes between
the baseline read and the read-back is detected. The read-back does that by
comparing what the plan does not touch, which a rebuild breaks: it writes the
table again from the plan, so an index replaced under its name in that time is
overwritten and reads back as expected. The transaction holds the write lock from
`BEGIN IMMEDIATE`, so nothing moves after the answer. Rejected: carrying the
definitions in the mark for the precheck to compare, a second statement of what
the checksum already covers. A transaction that rebuilds nothing asks once.

Changed by #3291: a rebuild now writes back the stored order (DEC-3291.1,
DEC-3291.2), so of the two refusals below, the one about one child's keys and
the one about uniqueness rules are gone, and the one about two child tables asks
about the end of the transaction (DEC-3291.3). The measurements stand.

The precheck also refuses a rebuild that would change the order SQLite acts on
two foreign keys to one parent in, where that order can decide a delete or an
update. Measured on the bundled library: it takes the child tables of a parent
last made first, and one child's keys in the order of its text. A rebuild writes
the keys in the model's order, by name, and its table becomes the newest. Both
keys still resolve and read back the same.

- Of one child, whatever sees the state between two actions can show their
  order: the child's own `CHECK` or partial unique index, a table that follows
  it, a key of the child to itself. It did so for two keys that act differently,
  and for the same action twice: `SET NULL`, `SET DEFAULT`, and `CASCADE`, whose
  two `ON DELETE` need only a second row and a `RESTRICT` key to the table.
- Of two children, a delete's outcome changed with their order where a key linked
  them, where a third table followed both, even under two `CASCADE`, and where a
  trigger carried one's change to the other. With nothing between them it did
  not.
- A key with `NO ACTION`, two `RESTRICT`, two keys of one definition, and keys
  to different parents showed no difference.

So a pair is refused where both act on one event and not both `RESTRICT`, and,
of two children, following keys or a trigger connect them. For one child what can
see between the two is not enumerated, though a `NOT NULL` showed nothing. A
`CHECK`, `UNIQUE` or `NOT NULL` of either of two unconnected children showed no
order. This is wider than what was measured: it does not ask which action or
column the connection runs through. A key the plan changes or adds has no
standing order and is not asked about. Not done: keeping the order, which for one
child means writing the keys in the stored order, which the model does not hold,
and for two means restoring which table is newer.

It refuses likewise a rebuild that would change the order SQLite checks two
standing uniqueness rules in: unique indexes, partial ones too, unique
constraints, and a primary key that is not the rowid. Measured: a rule made
later is checked first, which is the order of `PRAGMA index_list`, across all
three, and after `VACUUM` and reopening; an `INSERT ... ON CONFLICT DO UPDATE`
with no target updates the row of the rule checked first. A repeated constraint
over the same columns takes no second index. A rebuild makes the primary key,
then the unique constraints by name, then the indexes by name. So renaming keeps
the order among indexes or among unique constraints, and nothing keeps it where
a unique constraint was made before the primary key. A rule the plan adds,
changes or drops is not asked about, nor is an index that is not unique, which
only the planner chooses by. Writing back the stored order is #3291.

A standing key or rule is told to be the same one first by its name and
definition together, then by definition alone (a rename, or one the file holds
no name for, as no constraint's index has). Both passes start from the one made
last, which SQLite takes first, so of several of one definition the place that
shows is the one kept; two of one definition are not compared with each other.
A rule the plan drops takes its place with it, as dropping it in place would.

<a id="dec-3291-1"></a>

**DEC-3291.1. A rebuild carries the order the database holds the table's parts in, and the precheck reads it again (#3291).**
SQLite acts on the order a table's text declares keys, checks and foreign keys
in, and on the order its indexes were made: which rule an untargeted upsert
takes, which check `OR IGNORE` skips a row at, which of two keys acts on a delete
first (DEC-2950.27). The model keeps all four in maps sorted by name, so a
rebuild wrote them in that order.

`RebuildTable` carries a `StoredLayout`: names only, in four lists. The primary
key and the unique constraints are one list, since SQLite numbers and checks them
together. `rebuild::baseline` reads it from the database: constraints in the
order of the stored text, the column-level ones by column and then the
table-level ones, and `CREATE INDEX` indexes in the order of
`PRAGMA index_list`, oldest first. A table that is there and is not read has no
order to give, which is an error and not an empty one. The order moves the plan's
checksum, and a plan with none is not read. No format number moves (DEC-2412.2).

The precheck reads it again and refuses a database whose order is not the
plan's. Neither the drift checksum nor the schema's equality sees an order, so
nothing else would see one that moved.

Rejected: making the order part of the model. It would make column-order-like
differences drift on every engine, for a property only a rebuild needs.

<a id="dec-3291-2"></a>

**DEC-3291.2. A rebuild writes what the plan leaves alone in the stored order, and what it adds after that (#3291).**
A part that stays keeps its place: the same name and definition, or the same
definition under another name, since SQLite acts on the definition. A part
changed under its name takes the place of the one it replaces. A dropped part
leaves no place, and added ones follow in the order of their names. A constraint
the file holds no name for goes by its definition.
A foreign key's definition is what SQLite holds: its parent, its column pairs in
any order and both actions, compared as DEC-3291.3 compares them.
Of several parts of one definition, the one that stays takes the place of the
copy SQLite acts by: the first declared for a check and for the index keys share,
the last for an index and a foreign key (measured).

Keys over one list of columns share one index, made at the first of them. So
where such a list stood, one of the keys written over it takes the earliest
stored place of those columns: with `u1(a)`, `u2(b)`, `u3(a)`, dropping `u1`
writes `u3` before `u2`. A key that is the rowid has no index and takes no part
in this, as stored or as written.

Every constraint is written as a named table-level clause, column-level ones
too. Measured on the bundled library: the two forms act in the same order and
number the automatic indexes alike, and no order between the kinds of constraint
showed.

What cannot be kept: SQLite numbers `sqlite_autoindex_*` consecutively, so
dropping a constraint, or making a key the rowid, renumbers the later ones, and
a view or trigger that names one by `INDEXED BY` can then resolve to another. A
constraint the plan adds is inside `CREATE TABLE`, so it is made before every
kept `CREATE INDEX` index.

<a id="dec-3291-3"></a>

**DEC-3291.3. Between two child tables a rebuild keeps no order, and refuses to change one that can show, asking about the end of the transaction (#3291).**
SQLite takes the child tables of a parent last made first, and a rebuild makes
its table the newest. Keeping the order would mean rebuilding tables the
declarations did not ask to change, so the refusal of DEC-2950.27 stays, with
the same conditions, and its message names both tables and the reason. The
paths of following keys that connect two children are those the plan leaves: a
rebuilt table's keys are the ones its rebuild writes, a created table's the
ones it is created with, a dropped table has none, and every other standing
table keeps its stored ones. A created table has no standing order, so it only
connects and is never one of the two compared. The question is asked for delete
and for update apart: a key stands for an event where its rebuild writes one
over the same columns to the same parent columns with the same action for that
event, so editing the other event's action takes nothing out of it.
The columns are compared as pairs of child and parent column, not by position:
SQLite holds a composite key written with its pairs in another order as the same
constraint.

The question is about the state the plan leaves, not each rebuild's own: the
first rebuild's mark carries every rebuild of the plan, in the order they run,
and the tables the plan drops and creates. Tables rebuilt in the order they were made keep
their relative order and pass, and a dropped table has no order to keep. A
rebuilt table the database does not hold is refused. A dropped table whose name
the plan renames a table into is not listed: DEC-536.1 drops it before the
rename, so before any rebuild, and the name means the table that stays.

Triggers are taken as the plan leaves them too (#3312): the stored ones, less
those the plan drops and those on a table it drops, and with those it creates or
restates, a table that carries one still counting without its text being read. A
trigger on one of the two children counts, since a table reaches itself. Only
that final state is asked about, not the state between: the plan's transaction
runs with foreign keys off, where no key acts, so which child is newer shows to
nothing before the commit (measured).

<a id="dec-3291-4"></a>

**DEC-3291.4. A table that had statistics is analyzed again as the last statement of its rebuild (#3291).**
`DROP TABLE` removes the table's rows of `sqlite_stat1` and `sqlite_stat4`, and
the planner then chooses without them. Where `sqlite_stat1` holds rows for the
table, the rebuild ends with `ANALYZE main."<name>"`, inside its transaction, so
a later failure takes the new rows back with the rest. The qualification is
needed: `ANALYZE "main"` is the whole database.

The question is asked under the exact name the table has when the rebuild runs,
the same way at plan time and in the precheck, and a database that gained or
lost statistics since the plan is refused. Exact spelling, with no `NOCASE`:
`DROP TABLE` and `ANALYZE` delete by exact spelling, so rows under another
spelling are not lost with the table, while the planner reads them with case
ignored.

Limits:

- What is kept is that the table has statistics, not their values: rows written
  by hand are replaced by measured ones.
- A table that is empty at the rebuild gets no rows, even where old ones stood.
- `sqlite_stat4` rows with no `sqlite_stat1` row, which only a hand can make,
  are lost with nothing said.
- A rename leaves statistics under the old name, where the planner no longer
  uses them. That is the rename's loss, with or without a rebuild, and this does
  not ask under the old name.

<a id="dec-3291-5"></a>

**DEC-3291.5. What the change that first plans a rebuild owes the order and the statistics (#3291).**
Nothing plans a rebuild yet. The differ that does must:

- call `rebuild::baseline` on the live database for each rebuilt table, under
  its name there and with the name it has when the rebuild runs, inside the read
  that gives `before`: the drift checksum ignores order, so the order cannot be
  taken from a saved state;
- order the rebuilds of one plan by the age of their tables, oldest first. In
  another order DEC-3291.3 refuses a plan that could have run;
- not rely on a name the reader made for an unnamed constraint across a rename:
  it is a digest of column and parent names, so the same constraint has another
  one afterwards.

<a id="dec-2950-29"></a>

**DEC-2950.29. Which changes need the table rebuilt is one function, and what a rebuild performs is another (#2950).**
`emit::need::reason` answers, for one change, whether SQLite has no statement for
it and gives the words of the refusal. The emitter, the drop-blocker check and
`Dialect::needs_table_rebuild`, which the differ is to ask, all go through it, so a
form the engine gains or refuses is decided in one place. `table_rebuild::performed`
stays the list of what a rebuild may do, which is larger: a nullability change is
in it and has a statement of its own. A test pins that every change `reason` names
is one a rebuild performs, and that no change with a statement is named.

Named, each measured on the bundled library: a column's type and default (no
`ALTER COLUMN`); the drop of a column that holds a rowid's name (the library takes the `CREATE`
and refuses the drop: `cannot drop rowid alias`); `ADD COLUMN` with a name SQLite
keeps for the rowid, a default
that is not a constant, or `NOT NULL` with no non-NULL default, which SQLite
takes only on an empty table and a plan cannot know (the maintainer's answer: the
plan is a rebuild, and its copy refuses a table that has rows); a primary key, a
unique constraint, and a foreign key on a table the plan does not create; and the
drop of a constraint by a name the reader made. A foreign key on a table the same
plan creates is written inside its `CREATE`: a caller that sees the whole plan
leaves it out, and `emit::need::written_inside_create` is the one rule the
emitter and the drop-blocker check both ask (the differ plans only a new table's
foreign keys apart from its `CREATE`, so no other change is in this case).

Not named, and still their own refusals: a rename to or from a rowid name (no
rebuild does it either), and a form the project's version floor lacks.

The drop check keeps two kinds of answer apart: a drop the catalog must be asked
about (a table, a column, an index), and what the plan alone refuses, which
`inventory::refusals_from_the_plan` gives with no connection, so a plan with no
drop reads no catalog and a plan with both is refused by the plan first.

Every reason names the table, column or constraint it is about, shown and
escaped as its neighbours are, so that a refusal read from the emitter or from
the drop check says which change to address.

Texts moved with it: the `NOT NULL` refusal now carries the rebuild's prefix, the
drop-blocker refusal is `SQLite has no statement for this ...` with the same
words after it, and the predicate is asked before a column's own validation, which
the declaration check has already run.

<a id="dec-2950-30"></a>

**DEC-2950.30. A rebuild carries the most rows it may copy, and the plan and the run ask one function (#2950).**
`RebuildTable::max_rows` has no serde default, as its layout and statistics have
none, so the cap is under the plan's checksum and no saved-plan field is added.
The default is 1,000,000 (`DEFAULT_REBUILD_MAX_ROWS`), applied to every plan made
against a database; nothing in this change lets a project change it.

`rebuild::over_row_cap` counts the rows once (DEC-2950.32 replaced a bounded
read followed by a second, exact one). The precheck asks it where the plan runs, and
planning is to ask it when the plan is made, through `rebuild::refusal_to_plan`; a
table at the cap passes. A cap SQLite cannot count to cannot be exceeded.

<a id="dec-2950-31"></a>

**DEC-2950.31. What a plan is to read of the tables it rebuilds, and what it is to refuse before it is made (#2950).**
These are the pieces planning asks for (DEC-2950.33, DEC-2950.34), each tested
where it stands.

`Hints::rebuilds` holds, per table identity, a `RebuildFacts`: the order the
database holds the table's parts in, whether it has statistics under the name the
rebuild runs as, and the table's age, its place among the tables of
`sqlite_schema`, which DEC-3291.5 orders rebuilds by. A table with no entry was
not read, which is not an entry with an order of none. `rebuild::baselines`
reads the three for several tables from one reading of the catalog, in the order
asked, and a table the reader cannot read fails the whole ask.

`rebuild::Snapshot::refusal_to_plan` gives, by the precheck's words and from the same
helpers, what stops a table being rebuilt: a table that is not there, what the
table's own text holds that no rebuild writes back, an index no declaration
holds, a trigger on the table, and more rows than the cap (DEC-2950.30). A table
with a foreign key to or from it is refused by name for now
(`Dialect::table_rebuild_refusals`, from the two schemas alone), because the order
of keys across tables is the next part of the same item. A plan listing asks the
dialect (`Dialect::rebuild_heads`) which changes a rebuild performs, to say
that they write nothing of their own.

<a id="dec-3444-1"></a>

**DEC-3444.1. A test dialect borrows the answers it does not write through `answers_of!`; it does not write them out (#3444).**
`pbps_dialect::answers_of!(Base => name, name, ...)` (`crates/pbps-dialect/src/test_answers.rs`,
`#[doc(hidden)]`) emits, for each name, the `Dialect` method with the trait's
own signature and the body `Dialect::name(&Base, args)`. A fixture names every
method it does not write itself: its old hand forwards, and each question the
trait answers with an empty or constant default. A converted test dialect
therefore names every forwardable method, written or borrowed, so removing a
constant default from the trait later costs it no edit.

It is not the "macro that generates features" DEC-2798.19 rejected. It
generates no trait and no associated type, and it hides no signature: the trait
stays the only definition of each question, and a stale arm (a signature the
trait changed) fails to compile, in the macro's own self-test and in every
fixture. A name left out of a call is E0046 for a required method, a name given
twice is E0201, and a name that is not an arm is "no rules expected". The
self-test forwards every arm once and compares its list with the macro's arms,
so an arm cannot go unchecked. The macro is exported without `cfg(test)` only
because `pbps-diff`'s tests cannot see this crate's `cfg(test)`; defining it
emits no code until a fixture invokes it, and no engine does.

Rejected:

- **Writing every answer out in each of the 34 test dialects.** About 2,000
  bodies and 9,000 lines, and 34 more edits for every question added later.
- **A `TestDialect` trait with today's defaults and a blanket
  `impl<T: TestDialect> Dialect for T`.** It restates all of `Dialect`'s
  signatures twice, and every new question then has three definitions.

<a id="dec-2950-32"></a>

**DEC-2950.32. The row cap is one `count(*)` (#2950, #3476).**
A count bounded at `max_rows + 1` was to make a table far over the cap cost no
more than one just over it, and then read the exact count to say it. Measured on
the bundled library (debug build, file database, median of seven), a plain
`count(*)` is cheaper at every size tried, because SQLite counts a b-tree without
visiting its rows one by one and a bounded subquery does visit them: 1,000,000
narrow rows 3.5 ms against 20 ms (1.6 against 19 with an index), 1,000,000 rows
of 200 bytes 42 against 71 ms without an index, 4,000,000 narrow rows 14 against
20 ms. So the check reads once, and says the count it read.

<a id="dec-2950-33"></a>

**DEC-2950.33. The differ plans one rebuild per table from facts read before it (#2950).**
The plan session reads the facts (DEC-3291.5) of every table that stands in both
schemas by identity and differs, before the differ, and hands them in
`Hints::rebuilds`. That over-approximates the tables rebuilt, at the cost of one
reading of the catalog; a second diff to learn them first was rejected.

After the comparison, a table where `Dialect::needs_table_rebuild` names a change
and which has facts gets one `RebuildTable`, unless the plan moves its name or
columns (DEC-2950.42). `before` is the base and `after` the declaration, both
with the types in the engine's one spelling, as the parts carry them, and an
unnamed declared primary key takes the stored name.

The parts are gathered behind their head after the sort, not by sort keys of
their own: each change keeps one key, and the parts keep the order the sort gave
them, which their replay depends on. Rebuilds run oldest table first. A part
left outside its block is refused by name. The head's effects read the columns as
the baseline holds them, or the order verifier would put a part that changes one
before the rebuild that performs it.

With no facts the changes are left as found, so that a comparison that is no
plan, `verify` among them, is unaffected. The offline `plan` command refuses such
a change after writing the identity file, which the connected plan reads; the
emitter refuses it too.

<a id="dec-2950-34"></a>

**DEC-2950.34. A plan refuses the rebuilds it cannot carry out, after the diff (#2950, #3476).**
In the planning transaction, for the tables the plan really rebuilds: a foreign
key in or out by the two schemas (`Dialect::table_rebuild_refusals`), then, from
one `rebuild::Snapshot` of the catalog for all of them, what the table holds
that a rebuild would lose, a trigger the plan does not drop, a foreign key to it
that the model leaves out (a `DEFERRABLE` one, or one of a table the reader does
not read), and the row cap. Keys come from every table `sqlite_schema` lists,
those of a table the snapshot read from the snapshot:
SQLite takes a table standing under a virtual table's shadow name for that
table's, by the name alone, with defensive mode on too, and its keys stay
(measured on 3.54.1). A plan so reads
the catalog twice, for the facts and for these, whatever the number of tables.
The precheck does not refuse a key for being there: what runs a rebuild handles
them. Where the primary key changes it refuses one that names no column.

A retype's risk is its types' (`Dialect::type_change_risk`), and its plan line says the
copy converts by affinity, unchecked. What a column that becomes the rowid risks
is DEC-2950.35.

The refusals named by DEC-2950.29 are reworded: outside a rebuild the emitter
says it is planned only against a database, and the drop check that the plan
holds none.

<a id="dec-2950-35"></a>

**DEC-2950.35. Which column is the rowid is stated on the rebuild once, and read from there (#2950).**
A column is the rowid by its type and its key together. Judging it from a
retype's two types missed a change of the key alone, and called a respelling
into the rowid harmless. So the differ asks the engine for the rowid column of
`before` and of `after` (`Dialect::rowid_column`) and records on the head
(`RebuildTable::rowid`) the column that becomes the rowid and the one that stops
being it. The
risk gate, `change.narrowing-on-data`, `change.expand-contract` and the plan's
lines read it, and what the copy does to a retyped column is said in one place
(`RowidColumns::conversion`). The emitter refuses a head whose statement is not
what its two tables and its parts make, so that a plan cannot drop the gate by
saying otherwise.

Measured on the bundled library: a column that becomes the rowid, however it
does, gives each row the column's value as its rowid; a NULL there would be
numbered, which the precheck refuses, and a value that is no integer fails the
copy. That is `Narrowing` on the rebuild. A column that stops being the rowid
keeps its values, and only a later insert is no longer numbered by it, which is
said and not gated. The rows keep their rowids as well unless another column
takes the rowid: where the key moves from `k` to `j`, the rowids become `j`'s,
gated on `j`. `change.narrowing-on-data` notes a taken
column once, on the rebuild, and never on its retype as well: the retype's words
say the conversion is unchecked, which is false here. SQLite takes `'007'` and
`'7.0'` as 7 and `'1e2'` as 100, and refuses `'7.5'` or a word.


<a id="dec-2950-37"></a>

**DEC-2950.37. Rebuild blocks are ordered by the names they hand on, oldest first otherwise (#2950).**
Index names are one namespace for a SQLite database, and a rebuild writes its
table's indexes inside its block. An index name moving from a younger table to
an older one, or from a table the plan drops, was claimed before it was freed.
The blocks are gathered oldest first. Once the renames are in their order, and
only where nothing has refused the plan, it is settled once more with each block
as one step and each other change as its own, over the edges of the name
handovers (`order::slots::handovers`); the order given breaks ties. Before the
rename order it cannot be asked: the names are read from the plan as it runs,
and a chain of renames out of order holds two tables under one name. A block is
never split: its parts are written only inside it.
A table renamed onto an index name that a rebuild frees is still refused: the
rename order, decided after this, puts the rename among the block's parts.

Names swapped between two rebuilt tables leave no order, and the plan is refused
by the tables' names. Dropping the parts out of their blocks into statements of
their own was rejected: the emitter writes a rebuilt table from its declaration,
indexes and all.

<a id="dec-2950-42"></a>

**DEC-2950.42. A rebuild is planned only where the plan keeps its table's name and columns (#2950).**
A plan that holds a change needing a rebuild, and also adds, drops or renames a
column of that table or renames the table, is refused by name, offline and
connected alike (`rebuild_fold::refuse_beside_columns`). It is said of a plan
and never of a comparison, which writes nothing. Amended by DEC-3544.1: a
column `ADD COLUMN` takes may be added beside the rebuild; by DEC-3544.4: the
table may be renamed.

Why. A rebuild writes the whole table again from the declared text, so what that
text binds moves with any name or column the same plan moves, and SQLite reports
nothing: a renamed or dropped name can leave a quoted word to be read as a
string, and an added one can capture a string or keyword that spells it. Review
of #3514 found this over and over: 16 of its 29 findings came from these
shapes, and 4 of the 5 that gave a wrong result with no error. Each fix refused
one more narrow case, and the next review found its neighbour.

What the refusal says. It names the table, what the plan would add, drop or
rename, and what needs the rebuild, and asks for the two sides in separate
plans. Where the add or drop can itself be made only by a rebuild (a column
`ADD COLUMN` does not take as declared, a name of the rowid), it says that is
not built yet.

It names no route and no order. Review round 14 found three that the refusal
offered and that failed: a column added nullable and tightened in a later plan
cannot be filled for the rows already there; "the column change first" fails
where a named check still holds the dropped column; "then the rest" led to a
rebuild for a foreign key, which is refused. Whether a plan runs depends on the
rows, on what holds a column and on what a rebuild is refused for, which that
plan is asked when it is made, and the message says so.

The excluded shapes are follow-up work under #2950, held by #3544. Planning them
in one rebuild needs the engine asked what each kept text binds (#3540).

<a id="dec-3485-1"></a>

**DEC-3485.1. A SQLite retype that moves no stored value is written into the table's stored text, not rebuilt (#3485).**
A rebuild copies every row, drops the table with its triggers, and is refused
for a foreign key and above the row cap. A retype within one affinity changes
only the declared type words, which the engine has no statement for, so
`TableChange::EditStoredTypes` edits `sqlite_schema.sql` with
`writable_schema`. It is gated under its own class `schema-text`: nothing is
rewritten, but the catalog is written past the engine's `ALTER TABLE`.

- **One admission, asked twice.** `pbps-sqlite`'s `retype::edited` decides what
  text the retypes of one table make, or that there is none. The differ asks it
  to choose the edit and the emitter asks it again, so a saved plan cannot widen
  it. Each asks once a table: the text is parsed once, only the parser's spans of
  the types change, and the result is parsed once more and compared with the
  stored table but for those types.
- **Edits that stand together are one edit.** The first of a run of edits,
  adjacent in plan order, writes the statements for the run, and the others
  write none. A change between two edits splits them, so no statement moves
  across a change the plan orders between, a `depends_on` line's included. The
  usual plan is one run; a plan ordered apart pays one reset a run. A table
  has one edit, so columns of one table that are ordered apart move together,
  to the later place. A line that puts the edit after an index over a column
  it retypes is refused, naming the line, since the index waits for that
  rewrite. Each `writable_schema = RESET` makes the connection read the whole
  schema again, so one a table cost the square of the tables inside the write
  transaction (measured: 463 of 748 ms for 800 tables, release build). The
  texts are written by one joined `UPDATE` and checked from one reading, since
  `sqlite_schema` has no index and a look at it a table reads all of it: the
  join is indexed by the engine, one `UPDATE` a table is not. What stays
  quadratic is inside the engine: each `quick_check(table)` walks the schema
  (measured 16 ms of 37 at 800 tables, 262 ms at 3200), and the other way to
  ask it, of the whole database, reads every row of every table and refuses
  for a table no plan touched.
- **An edit answers ordering as its retypes would.** Effects, annotation
  boundaries and every pass that orders a retype read the same of each column
  the edit names.
- **All or nothing for a plan.** A plan that holds a rebuild carries no edit (the
  maintainer's decision on #3485): the rebuild's ordering and admission stay as
  they are. Likewise a plan with a rename, or with a retype that cannot be
  written, is planned as before.
- **A view made and dropped moves the schema cookie.** Measured on the bundled
  3.54.1 in both rollback-journal and WAL mode: after `writable_schema = RESET`
  alone, a second connection that had read the schema still answers the old type
  once the transaction has committed, and after the view it reads the new one.
  `PRAGMA schema_version` is not written by hand. Not a table: `DROP TABLE` also
  deletes the `sqlite_stat1` and `sqlite_stat4` rows held under its name, which a
  table renamed away leaves there, and `DROP VIEW` leaves them (measured).
- **The switch outlives a rollback** (measured), so the guard that owns the
  plan's transaction turns it off on every way out, and the rehearsal refuses an
  edit outside such a transaction. The guard also rolls back what a way out left
  open, then resets, and closes the connection if either fails: an open
  transaction could be committed with an edit that was never confirmed. The
  reset follows the rollback: after a rollback alone, a connection that had read
  the edited text between the reset and the view still answers the edited type
  (measured).
- **The text is compared where it is written.** The `UPDATE` names the planned
  text in its `WHERE`, and the check before it refuses another text, so an edit
  made since planning is not written over even where the model sees no
  difference. After the edit, the text, the types as `pragma_table_xinfo`
  answers them, and `quick_check` of the table are read before the commit.
  `quick_check` is linear in the table; it is what catches a row the table's own
  constraints refuse. Both pragmas are asked as statements (DEC-2994.1). The
  table's name is quoted: a bare `quick_check(2024_orders)` reads the digits as
  a count of errors and checks the whole database (measured).

<a id="dec-3544-1"></a>

**DEC-3544.1. A column `ADD COLUMN` takes may be added beside a table rebuild, or beside an edit of the table's stored types (#3544).**
This amends DEC-2950.42 for one shape, the added column. A drop, a rename of a
column or of the table, and a column only a rebuild could add (a name of the
rowid, a default that is not a constant, `NOT NULL` with no default) are
refused as before, and the refusal still names no route.

- **Scope.** The differ asks the dialect whether the `AddColumn` needs a
  rebuild of its own. One that does not is appended and moves no standing name:
  the rebuild writes it as one of its parts. A new key, unique constraint or
  check over the column is what needs the rebuild and is made by the same plan.
  Its statements begin with the engine's own `ADD COLUMN`, on the table that
  stands, and the column is then copied with the rest: an insert that leaves the
  column out reads some defaults otherwise (a text column with `DEFAULT 1.00`
  holds `1.00` after `ADD COLUMN` and `1.0` after the insert; measured), and a
  new integer key would have no value where its default gives one.
  The emitter's replay compares types in the engine's spelling, since the added
  column's part carries the declared one.
- **Beside an edit of stored types** (DEC-3485.1) the edit is made against the
  whole stored text the plan read, which an added column changes. Every edit is
  sorted ahead of every add, at a position of its own that keeps the edits of
  one run together, and where a `depends_on` line holds an edit back, the adds
  to its table wait with it. A line that asks for the edit after such an add is
  a cycle, refused by name.
- **Acceptance.** One plan behaves exactly as the two plans do: the column
  first, then the rest. It is not that an added name can capture nothing, which
  is how the issue first put it (the maintainer's decision, 2026-12-15).
  `ADD COLUMN` alone has SQLite read a kept text again: a double-quoted word,
  `TRUE`, a name in a subquery, a `NATURAL JOIN` or a trigger body can come to
  mean the new column, with no error and a clean `verify`, so a plan that adds
  a column and rebuilds nothing has this already. Refusing it is #3540's
  question, for both routes.
- **Measured** on the bundled SQLite. Added columns applied by one plan and by
  two gave identical readings, rowids unchanged, the capture shapes included.
  Where a check the new name is read into fails on the rows, the one plan is
  refused whole, while the first of two plans applies and leaves the check
  false. Beside an edit, the add made first has the edit refused at apply (the
  stored text is not the planned one); the edit made first applies and rewrites
  no row.

<a id="dec-2950-43"></a>

**DEC-2950.43. A table with a foreign key in or out is rebuilt like any other (#2950, slice 3b).**
This lifts the refusals DEC-2950.31 and DEC-2950.34 made "until the order of keys
across tables is built": a key to the table, a key from it, a key to itself, a
key the model leaves out (`DEFERRABLE`, a table the reader does not read).

- **Why it is safe.** Measured on the bundled library (`flow_sqlite`, and on
  3.46.1 in the planning notes): with foreign keys off and the statements in the
  order the emitter writes them (create, copy, drop, rename), a child's stored
  `REFERENCES` text is not rewritten, whatever `legacy_alter_table` says; a
  child's actions act after the commit as declared; two tables with keys to each
  other can be rebuilt in one plan; and the final state does not depend on the
  order of two rebuilds. A key the rebuilt table's new definition leaves with
  nothing to find shows only to `foreign_key_check`, which the commit already
  asks table by table, so it is a rollback and not a silent result.
- **Two refusals move to the plan.** What apply refused alone was reachable only
  behind the refusals above, and a plan that apply is certain to refuse must not
  be written (the maintainer's decision 4, 2026-12-11). A primary key that
  changes under a key naming no column (`rebuild::moves_with_the_key`) and a plan
  that changes which of two connected children of one parent is newer
  (`rebuild::reordered_by_the_plan`, from the same `RebuildSequence` the emitter
  builds) are each one function with two callers, as the row cap is
  (DEC-2950.30). A rebuild still does not rebuild other tables to keep an order
  (DEC-3291.3; the maintainer's answer, 2026-12-18).
- **Blocks go by their dependencies.** `gather` puts the blocks oldest table
  first, and `place` now also takes the order engine's own dependency edges
  between a block and anything else (`order::slots::dependencies`, the graph the
  final order is judged by), contracted onto the heads, so a foreign key added to
  an older child onto a rule a younger parent's rebuild makes runs after the
  parent's block, and a key dropped runs before the drop of the rule it names.
  Ties stay oldest first. This replaces a refusal by name that an earlier draft
  of this change carried (`check_key_order`): it matched the parts by hand, and
  was wrong for a parent that holds another key over the same columns before and
  after. The graph is the one source of "who needs whose key". A circle (two
  tables that each name a key the other makes, or that each wait for the other's
  rows) is `DiffError::RebuildOrder` naming both, and the plans it asks for
  apply. The order a plan really leaves is what R5 judges (`reordered_by_the_plan`
  reads the finished plan), so a block moved ahead of an older sibling that
  shares a parent is refused when the plan is made, not planned.
- **A parent's key that goes takes no key with it.** `Dialect::
  binds_foreign_keys_to_an_index` is `true` by default and `false` for SQLite, so
  `recreate_referenced_foreign_keys` plans no drop and add of the child's key
  there: that was a rebuild of the child for nothing. A key left with no key to
  find is `foreign_key_check`'s to report before the commit.
- **A key renamed and edited keeps its place (#3314).** The model holds no
  identity for a constraint, so the pair is a drop and an add. `layout::places`
  takes a stored key and a written one for one part where they are each other's
  only kin among what is left and are one key but for its actions (the same
  parent and the same pairs of columns). A check, which has no such mark, is not
  paired, and stays last when it is renamed and edited.
- **`Dialect::table_rebuild_refusals` is gone.** Its one use was the foreign-key
  refusal above, and no caller is left: SQLite answered `None`, and no other
  engine overrode it. A future engine that judges a rebuild from the two schemas
  adds the question again with its first user. Its place in every forwarding
  list is taken by `binds_foreign_keys_to_an_index`. `retypes_alone_need_no_rebuild`
  goes too: its only use was to explain the refusal. A retype beside another
  table's rebuild is now rebuilt with it, since DEC-3485.1's edit is all or
  nothing for the plan.
- **Cost (#3311).** `reordered` looks each table's place up once and visits only
  the pairs with a rebuilt table, where it scanned for the place in each pair.
- **Not here.** A unique index that backs a key reads as the key the order
  engine's effects name, which is its own definition, not changed here; a key's
  pairs in another order (#3315); and a rename of a column or of the table beside
  a rebuild (DEC-2950.42).

<a id="dec-3544-2"></a>

**DEC-3544.2. A column `DROP COLUMN` takes may be dropped beside a table rebuild (#3544, rows 2 and 5).**
This amends DEC-2950.42 for one more shape, the dropped column, as DEC-3544.1
did for the added one. A rename of a column or of the table, a column dropped and
added again under one name, and a column named like the rowid (which SQLite
refuses to drop) are refused as before, by name.

- **Scope.** The differ asks the dialect whether the `DropColumn` needs a
  rebuild of its own (`rebuild_fold::moved`). One that does not is a part of the
  rebuild and moves no standing name. A name that a plan drops and adds is
  `replaced` and moves, so the plan is refused. The order engine needed nothing
  more: the changes that hold the column come out before the block, as for the
  plain drop (measured with a view and an index over the column).
- **Acceptance.** One plan behaves as two do, the drop first and the rest
  after: the same stored texts, rows with their rowids, `foreign_key_check` and
  `integrity_check`, and the engine's own refusals in its own words. It is a
  rebuild that only leaves the column out that is not that: it says nothing of
  a view, a check or an index predicate that spells the column, and leaves them
  broken or gone. What SQLite's `DROP COLUMN` itself does not notice (a view that
  reads `"c"` in double quotes, a name that falls to an outer scope, a
  `NATURAL JOIN`, a trigger body) is so for a drop alone, in two plans and in
  one, and stays #3540's.
- **Two places.** The rebuild's statements begin with the engine's
  `ALTER TABLE .. DROP COLUMN`, after the columns it adds, on the table that
  stands, and the copy leaves the column out. Where the table holds the column in
  a primary key, a unique constraint, a foreign key, a check or an index (a check
  or a predicate is read as text, so a name it contains counts), which the
  rebuild takes away, the engine refuses the drop while that stands: the rebuild
  then writes the table with the column where it was, copies it, makes the
  indexes, and the drop is the last statement but the statistics, on the rebuilt
  table, as the second of two plans would be. The rowids stay what they were,
  also where the column was the rowid itself; a table with `AUTOINCREMENT` is
  not restated by a rebuild and is refused for that in both routes. A table whose
  every column goes, with none that `ADD COLUMN` adds, is refused in the
  emitter (SQLite refuses its last column; no route today).
- **The drop check** (`drop_blockers`) judges a column after a rebuild of its
  table against the table the rebuild writes (`after`), not against the stored
  table less the removals the plan names by name: the table's own foreign keys
  that `after` no longer holds, and the primary key it holds now, stop blocking.
  A key the file never named has no name to match, which is why the match by
  name was not enough. What the rebuild does not write away still blocks: the
  keys other tables hold to the column, and the views and triggers that read it.
  Unique constraints, indexes and checks are not the drop check's: the engine
  refuses them, and `held()` puts the drop behind the rebuild.
- **One place where the one plan is stricter.** What a rebuild could not write
  back (a collation, a name on a `NOT NULL`, two defaults, a foreign key that
  names no parent column) is read from the table as it stands, the dropped
  column's own text included, before the first statement. Two plans read it after
  the drop, so they pass what the one plan refuses. It is never the other way,
  and it is the only place found. Lifting it would put the dropped columns in
  the rebuild's check, a saved plan's format; not done (the maintainer was asked
  and has not answered).
- **The column limit** (2,000 by default; the bundled library has it). The
  drops that go early are written before the adds, but one of them where they
  would take every column (the engine refuses to drop the last while none
  stands): a keeper, which leaves right after the first add (DEC-3544.3), so the
  table holds at most one old column beside one new one, and is never wider than
  the plan makes it. A column that what the rebuild takes away holds
  stays in the written table until the rebuild is done, and the copy lists the
  rowid too, so one plan can need more room than the two plans it replaces. The
  emitter counts the table while the adds run, the table it writes and the
  copy's list, and refuses by name with the count and the limit, before any
  statement. It states the fact and gives no advice: whether another sequence of
  plans fits depends on keys and rowids it does not simulate. Measured at 1,999
  columns for a dropped index, a partial index, a unique constraint, a primary
  key, a foreign key and a check that read the column: one plan is refused where
  two plans pass; at 2,000 neither passes; at 1,998 the one plan runs. A
  standalone index the plan drops is gone only with the rebuild's `DROP TABLE`
  (its `DropIndex` is a part and writes no statement), so it holds the column
  like the rest.
- **Measured** on the bundled SQLite 3.54.1: `DROP COLUMN` refuses a view,
  an index, an index predicate, a check (also quoted), a key, a unique
  constraint, a table-level foreign key, a generated column and a trigger on the
  table that read the column, and lets the column-level foreign key go with it;
  the one plan and the two plans left identical texts, rows, checks and
  refusals for a retype, a default set and dropped, a unique and a key added and
  removed, a foreign key added, and for a unique, a key, an index, a check and
  the rowid alias held by the dropped column; the rebuild alone differs only
  where the engine refuses.


<a id="dec-3444-2"></a>

**DEC-3444.2. A `Dialect` question whose answer is "none" or a constant has no default: every dialect writes its own (#3444).**
The pure trait takes the connected one's rule ([DEC-2798.19](#dec-2798-19)):
adding a question, or an engine, stops the build until every dialect has
answered it. A default that says "none" (no dependents, no effects, `false`,
an empty list) is not a refusal. An engine whose author never looked answers it
silently, and for ordering that is a plan the final order check may pass and
the engine then refuses at apply, the outcome SPEC §7.5 exists to prevent.

So every default whose body is a constant, or wraps one, goes, and
`MinimalDialect`, PostgreSQL, SQL Server and SQLite each write the answer they
were getting. The list is computed from the trait, not picked by hand: a body
that is `false`, `true`, `None`, `Vec::new()`, `X::default()`, `Ok(None)`,
`Ok(Vec::new())`, `BTreeSet::new()`, `Some(0)` or `&[]` (after an optional
`let _ = arg;`), plus `implied_grants` (an empty body), `engine_effects`,
`symbolic_effects`, `session_pins`, `module_edit` and `rebuild_heads`. On
`bedbbf0e9` that is 76 methods, of which the four dialects inherited 76, 22,
51 and 56.

The defaults that stay compute from their input, and none of them is a
constant answer:

- **Shared logic and forwards:** a body that calls another question of the
  trait (the `*_with_sources` and `preflight_with*` forwards, `creation_parts`,
  `statement_count_in`, the `may_name*` family, `generation_calls`,
  `read_transaction_framing`) or carries the rule every engine shares
  (`validate_plan_analysis`, `value_change`, `change_risks`,
  `normalize_routine_arg`, `module_matches_declaration`). Removing one would
  copy the same logic into every engine.
- **Refusals:** `owned_sequence_default`, `validate_type`, `validate_search`,
  `validate_sequence`, `range_series` and `statement_count` fail closed and name
  the missing feature, which is ADDING-A-FEATURE's test for a shared default.
- **Identity answers:** `module_creation_text`, `generation_column_key`,
  `owned_sequence_name`, `name_reaches`, `may_bind_instead`,
  `opening_bindings`, `transfer_policy` and `attach_scan_key` answer with their
  argument, or a plain function of it, which is right for an engine with no
  rule of its own.

Test dialects borrow the answers they do not write through `answers_of!`
([DEC-3444.1](#dec-3444-1)). The change lands as two pull requests along the
issue's own seam: the dialects first write their answers, which changes
nothing, and then the trait drops the defaults.

<a id="dec-3544-3"></a>

**DEC-3544.3. A column dropped and added under its own name may stand beside a table rebuild (#3544, row 7).**

- **What one plan is.** The two plans' statements, in the order the emitter
  already has: the engine's `DROP COLUMN` ahead, the in-place `ADD COLUMN`, then
  the rebuild, whose copy takes the new column from the table that stands (NULL,
  or its default). The old values are gone, as they are in two plans. The differ
  no longer counts such a pair as a change of the table's columns; a name is the
  dialect's, so `c` replaced by `C` is this row. A column named like the rowid
  stays refused (DEC-3544.2).
- **The order is one function** (`order_of_drops_and_adds`), proven against the
  engine by exhaustion. SQLite constrains the statements ahead of the rebuild
  three ways only: it will not drop a table's last column, it will not add a name
  that stands, and it holds a table to a column limit. So every early drop goes
  first, and a replaced column is gone before it is added; but where every
  standing column is an early drop, one KEEPER stays until another stands: a
  column the plan does not add again if there is one, else the last. It leaves
  right after the first add that is not under its own name; the other adds follow
  in the order given, its own name among them. The peak for the column limit is
  the running maximum of that sequence, and the test proves it the least any valid
  order reaches. No
  order exists only where the plan adds no column in place but the keeper's own
  name (or none): then the plan is refused with the fact, naming no other plans.
  The unit test takes every table of one to three columns, every assignment of
  each column to kept, dropped, replaced or held (stands while the adds run), and
  zero to two fresh adds: where an order is given it runs on a table with rows
  and leaves the declared columns, where none is given no permutation of the same
  statements runs (the case count is printed). The same test lists every
  permutation of the statements, keeps those valid by the three rules (a small
  simulator, itself checked against the engine for the tables of one and two
  columns: what it calls valid runs, the rest fails) and asserts that the
  function's peak is the least of theirs.
- **Two shapes are refused by name before the order is asked** (the emitter, at
  the plan): (1) the old column is held by a FACT the rebuild takes away (a name
  in the primary key, a unique constraint, a foreign key, an index's columns or
  `include`), so its drop waits for the rebuild and the add cannot run while the
  old column stands; (2) the new column is one only the rebuild could write, so
  the written table would hold the name twice; the differ already says that
  column is not built yet. A table's only column replaced under its own name is
  refused earlier by the differ (every engine). The refusals state the fact and
  name no other plans.
- **A refusal by name rests on a fact, a text only chooses a route.** A check, an
  index predicate or an expression key is read as text by a scanner that holds
  more than the engine reads: measured, a function named like the column
  (`length(b)`), a string `'c'`, a type name (`CAST(b AS c)`), a collation
  (`COLLATE c`), a JSON path string and a comment each hold the name for the
  scanner, and the engine runs `DROP COLUMN` then `ADD COLUMN` over each. So for
  a replaced column a text hold chooses nothing: the drop is written ahead of the
  add and the engine judges it at the rehearsal, as it judges the first of two
  plans. Where the text truly reads the column, the engine refuses it while the
  check stands (`error in table t after drop column: no such column: c`). A plain
  drop keeps its rule (a text or a fact moves the drop behind the rebuild).
  In the CLI the plan's own check of what a drop leaves standing (DEC-3272.1)
  reads a check with the same scanner and refuses first, one plan and the first
  of two alike (`is dropped while the check holds it`), so the emitter meets a
  text-held replaced column only where the plan drops the check too. There is the
  one place one plan is stricter than two: the check goes with the rebuild, after
  the drop the add waits for, so the engine refuses the one plan with `no such
  column: c`, and the two plans run (the first drops the column and the check,
  the second adds the column). Pinned, and left.
- **More than two plans in one place.** The rebuild writes the table in the
  declared order. A column replaced beside a new one, as `(a)` made `(a, d)` with
  a new `a`, runs as `ADD d; DROP a; ADD a` and leaves `a, d`; the two plans (add
  `d`, then replace `a`) leave `d, a`, since the rebuild keeps the database's
  order. Rows, values, checks and everything else are the same.
- **A reader of the old column.** A view declared before and after is taken down
  around the block and made again over the new column, as it is where the column
  is replaced alone; the first of two plans, which leaves it reading a gone
  column, is refused by the rehearsal. A view that spells the column in double
  quotes is no reader to the engine once the column is gone and binds to the new
  one: one plan and two leave the same, which is #3540's to decide, not built on.
- **What the precheck reads** is the table as it stands before the first
  statement, the old column's own text included. That is the one place found
  where one plan is stricter than two (DEC-3544.2), and no other.
- **Measured** on the bundled SQLite 3.54.1: one plan and two left the same
  schema text, rows with their rowids, `foreign_key_check` and `integrity_check`
  for a column replaced with another type, with a constant default (old rows take
  it), beside a retype, a unique over another column, a unique over the new
  column itself, and under a name of another case. A table's only column
  replaced under another name needs no code: it already runs, alone or beside a
  rebuild.

<a id="dec-3544-4"></a>

**DEC-3544.4. A table renamed beside a rebuild is made by the two plans' statements in order (#3544, row 4).**

- **What one plan is.** The engine's own `ALTER TABLE .. RENAME TO`, as the plain
  rename writes it (`legacy_alter_table` off), and then the rebuild of the table
  under its NEW name; the parts of the rebuild (a retype, an in-place add, a
  drop, a column replaced under its own name) run on the table under the name it
  has then. `RebuildTable.name` is that name and `before` the table as the
  rename leaves it. The differ no longer counts a `RenameTable` as a change that
  moves the table (`rebuild_fold::moved`); the sort already puts a rename ahead
  of the rebuild head of its table.
- **The table is never created under its new name.** Measured on the bundled
  SQLite 3.54.1: with `legacy_alter_table` off the engine's rename rewrites the
  table's indexes, every view that reads it, the key of a child table that
  references it and the triggers that name it, with foreign keys on or off; a
  rebuild that creates the new name, copies and drops the old one rewrites none
  of them, and the first `INSERT` or `SELECT` through a view or a trigger then
  fails with `no such table: main.t`. The rebuild's own inner rename (the
  intermediate table to the table's name) runs with `legacy_alter_table` on and
  keeps every text as it stands, which is what the two plans do as well.
- **Measured, one plan against two plans** (a table with an index, a view, a
  child table's key, a trigger of another table that reads it, rows and rowids;
  the table renamed beside a retype, and beside a retype, a dropped column, a
  column replaced under its own name and an added one): the schema text of every
  object, the rows with their rowids, `foreign_key_check`, `integrity_check`, the
  view, and the log the trigger writes are the same. The plan runs the rename
  first (the plan's operations are `rename_table`, `rebuild_table`, ...).
- **`before` is the table as the plan's renames leave it.** Every rebuild's
  `before` is the standing table with the carried renames applied
  (`Renames::apply`, as `tables.rs` compares the same tables), not only the
  renamed table's: a key spells a table by name (its own, as a self-reference,
  or a parent's), and a rebuilt child of a renamed parent, which is not renamed
  itself, spelled the old name until then and was refused by the emitter's
  replay ("the changes that follow it do not make the whole difference ..."),
  with or without the rename of the child. Measured one plan against two plans
  for a self-referencing key, a rebuilt child of a renamed parent (the parent
  rebuilt or not) and a renamed, rebuilt child of a renamed parent: the same
  schema text, rows, `foreign_key_check` and integrity. Text is not read: an
  index predicate that qualifies a column by the old name is carried by the
  engine's rename as in two plans; a check that names its own table is refused
  by the rebuild itself, in the plan that rebuilds it, one plan and two alike.
- **The plan's checks read the database under the name it holds.** At the plan
  the database still holds the table under its old name: the rebuild's refusals
  (`refuse_rebuilds`) are asked of that name, and the order of the tables, which
  of two child tables is newer, reads the plan's names back through its renames
  (`reordered_by_the_plan`): a rename moves nothing in that order, so the
  refusal is made, and worded, with the database's names. The map from the
  plan's name to the held one, tables and columns (`Held`, from the plan's
  `RenameTable` and `RenameColumn`), is built once and read by every check of
  the database: the refusal at plan time and the order of the children. A parent's
  referenced column renamed beside a rebuilt child is made as two plans make it,
  and an order the rebuild would change is refused in `plan`, never saved for
  `apply` to refuse. A message
  about the stored database (which child was made after which) names the stored
  tables; every other message of the plan names what the plan declares. At the run the
  rename has been made and the rebuild's own check is asked of the new name, as
  it is of any rebuild.
- **A name another table leaves is no new case.** The rename intent refuses to
  take a name another declared table holds, or one freed in the same revision
  (a swap, a chain, a rename onto a dropped table): "rename target ... already
  exists in the declarations", with or without a rebuild beside. Two plans make
  it by freeing the name first; one plan does not, and that is the intent's rule
  for every rename and not this row's.
- **No place found where one plan is stricter than two.** The rebuild is asked
  after the rename in both. A rename of a COLUMN beside a rebuild stays refused
  (DEC-2950.42): it needs what the engine rebinds silently (#3540).
- **What the apply does with foreign keys.** The tool's transaction runs with
  foreign keys off (the rebuild's precheck refuses otherwise), so no measured
  comparison with them on is made: the plain rename rewrites the child's key in
  both states, as measured.

<a id="dec-3544-5"></a>

**DEC-3544.5. A `NOT NULL` column with no default is written by the rebuild, and the copy refuses a table that has rows (#3544, row 8, first half).**

- **The rule is the maintainer's** (M5, #2950, 2026-12-03): the rebuild is
  planned, and the copy refuses when the table has rows. A plan cannot know the
  rows offline. The other half of row 8, a default no `ADD COLUMN` takes, was
  refused here and is decided in DEC-3544.6.
- **What one plan is.** The rebuild writes the new table with the column
  `NOT NULL` and the copy does not list it (the mechanism a column the rebuild
  alone writes already has, DEC-3544.1). A table with no row takes it; a table
  with rows fails the copy with the engine's own words, `NOT NULL constraint
  failed`, the transaction rolls back and nothing is changed. The rehearsal says
  so when the plan is made; a plan made with `--no-rehearse` is refused by
  `apply` in the same words, as every copy the rows cannot take is (a new
  `NOT NULL` over a NULL, a key over duplicates).
- **No plan-time refusal on the row count.** Two plans refuse the same way (the
  column nullable, then `NOT NULL`: the second fails on rows) and the rule
  above says the copy decides; a count at plan time would be a second place that
  says what the copy says.
- **How the differ tells it apart.** `moved()` counts an added column that only
  a rebuild can write, unless the dialect no longer asks the rebuild once the
  column may hold NULL: then `NOT NULL` with no default was the only reason. A
  default `ADD COLUMN` refuses and a name of the rowid still ask it, and are
  refused as before (a `NOT NULL` column with such a default too).
- **Kept refused by a fact:** a column replaced under its own name that is added
  this way ("the rebuild itself would write the new column", DEC-3544.3).
- **Where one plan differs from two.** On an empty table the one plan and the
  two (the column added nullable, then made `NOT NULL`) leave the same columns,
  rows, rowids and integrity result, and the same stored `CREATE TABLE` apart
  from its layout: the in-place add keeps its line (`"a" integer, "c" text`),
  the rebuild writes one column to a line. Only whitespace differs, so the
  flow test compares the stored text with its whitespace squeezed.

<a id="dec-3311-1"></a>

**DEC-3311.1. A rebuild's precheck reads the catalog once, in its own transaction, and takes the table flags from the listing (#3311).**

- **The moment is the rule.** DEC-2950.27 asks the database before the
  rebuild's first statement what the statements would lose in silence, and
  DEC-3291.1 has it read the order of the table's parts again then. The precheck
  made two readings of the whole catalog for that, one for what the table holds
  that the model cannot and one for the order of its parts, so a plan of N
  rebuilds on N tables read N x 2 x N tables (measured on a release build,
  `report-name.md` of the measurement: 85% of the rehearsal and of the apply).
  It now takes one reading at the place where the first was taken, for this
  rebuild alone, and both answers come from it. Nothing between the two old
  readings wrote, so they saw one state. A reading is never carried from an
  earlier step or from the plan: an earlier rebuild of the same plan has changed
  `sqlite_schema` and the order, which is what the precheck exists to see.
- **The flags come from the row that listed the table.** `PRAGMA
  table_list('<name>')` walks every table of the schema for one name (measured:
  11.5 us at 400 tables, 76.8 us at 3,200), and the reading already held that
  row from `PRAGMA main.table_list`. A table gone between the listing and its
  columns has no column, which no table has, so it is still the error "listed
  by the catalog and then not found". The named question stays for the one
  caller with no listing row (`sqlite_stat1`, once per precheck).
- **What was not changed here:** the reading was still of the whole database,
  so the cost of a plan of N rebuilds was still N x N reads of one table's
  pragmas. DEC-3311.2 ends that.

<a id="dec-3311-2"></a>

**DEC-3311.2. A rebuild's precheck reads its table and that table's parents, and no other table (#3311).**

- **The scope is the table and the tables its foreign keys name.** What the
  precheck asks is asked of one table: what the model leaves out of it, the
  order its text declares its parts in, the table as the model holds it. The
  assembly of that table looks up its parents (an unnamed reference takes the
  parent's primary key, a named one must be a key of the parent that is still
  read, and the synthetic names of unnamed constraints take the parent's
  spelling) and nothing else of the file. So the reading takes the table and
  the parents its own `foreign_key_list` names (names compared with the ASCII
  case folded; a self-reference is the table; a name with no table, or a view
  or virtual table, is read as it is in the whole reading). A parent's parents
  are not in the scope: what a table is read as does not depend on its
  grandparent, and a test holds both sides of that (the child is read alike
  whatever the grandparent is, and the parent is not).
- **One function reads, with a scope or without.** `read_scoped(c, scope)` is
  `read_raw` with the rows of the tables outside the scope skipped (their
  per-table pragmas are not asked), and the whole reading is `read_scoped(c,
  None)`. A scoped reading takes no view, trigger, attached or temporary
  object and does not check that every table of the schema is listed: those
  are warnings and a consistency check of the file, which `introspect` and the
  closing read of an apply still make, and no answer of the precheck is made of
  them. Two readings that could drift are one reading.
- **The proof is a comparison, not a count.** In a test build `precheck` and
  `introspect` read the scope and the whole and assert, for the table (every
  table, in `introspect`), the same left-out parts, declared order, table as
  held, `unrestatable_in` and `layout_in`; every database the tests of the
  reader and of the rebuild build is a case. Named cases hold each shape of
  parent (unreadable, left out, another letter case, missing, a view, a virtual
  table, itself, two levels up, WITHOUT ROWID, composite key, a namesake
  attached under another schema), and a case where the answer changes without
  the parents shows the comparison can tell. A count test holds that the
  questions a precheck asks the engine are the same on 4 and on 41 tables.
- **What a scope does not read:** a scoped reading does not check the objects
  outside its scope for missing text, does not check that every table of the
  schema is listed, and does not take their triggers. It still selects every
  row of `sqlite_schema`, so an object outside the scope whose text is not
  valid UTF-8 stops it as it stops the whole reading. No command shows a
  difference: `plan` and `apply` read the whole catalog before any precheck
  and stop there, and SQLite refuses a file whose objects have no text when it
  opens it (measured with both readings, on the function and through the
  commands). Not measured: a damaged object that appears between an apply's
  first reading and a precheck.
- **What stays whole-schema:** `reordered` (the order of children, asked once
  at the last rebuild, DEC-3291.3) and `moves_with_the_key` (a key change asks
  the foreign keys of every table, one question for each; not measured and not
  exercised by a plan that keeps the key, so left as it was).
- **Why not one reading for the transaction:** an earlier rebuild of the plan
  rewrites `sqlite_schema`, its order, the statistics and the text of the
  children, which the precheck of a later one must see as they are now
  (DEC-2950.27, DEC-3291.1, DEC-3311.1). A reading carried across the steps
  needs a second model of what each statement does to the schema, and a missed
  effect is a check that passes where it should refuse. The scope removes the
  same cost with no state.

<a id="dec-3536-1"></a>

**DEC-3536.1. The plan asks which keys bind to a rebuilt table under the names it will be held by, in one scan (#3536).**

- **Two names, one place.** A plan that renames a table and rebuilds it is made
  while the database still holds the table under its old name, and runs the
  rebuild under the new one. A foreign key that names no column binds to the
  primary key of the table its name finds, and SQLite accepts a key to a table
  that does not exist yet. So the plan's question "would a rebuild that moves
  the key move a key with it" is asked of the name the database holds and of
  the name the plan gives, through `Held::names`, the place that maps a plan's
  table name to the database's (DEC-3544.4).
- **The rule, one sentence about facts:** the name the plan gives is asked
  unless the plan's `RenameTable` takes that name from a table of the database,
  because the engine's rename rewrites a key to that table with it. Measured: a
  plan that renames `b` to `c` and `a` to `b` beside an unmanaged
  `kid(p REFERENCES b)` is applied with `kid` now naming `c` and no row of
  `foreign_key_check`, and so is a chain of three (`c` to `d`, `b` to `c`, `a`
  to `b`), with `kid` naming `c`. The rule reads the plan's renames as a set
  and not in their order; both plans above were applied under it.
- **Measured on master, for the case with no `b`:** a plan that renames `p` to
  `dst` and moves its key beside an unmanaged `kid(p REFERENCES dst)` was
  refused only by the rehearsal (no plan written) or, with the rehearsal off,
  by apply (written, then `nothing was changed`); the two plans refused it when
  the second was made. The apply-side precheck was right already: it runs after
  the rename and asks under the name then. In the engine alone the key moves
  with the primary key and `foreign_key_check` lists `kid`, in each of
  `foreign_keys` ON and OFF with `legacy_alter_table` ON and OFF.
- **One scan.** `moves_with_the_key` takes the names as a slice and asks the
  keys of each table once, whatever the number of names: on 5 tables it asks 5
  questions for one name and for two, on 42 tables 42 (a test counts them). Two
  calls asked twice that, and the second one ran when the first had found a key.
- **Not reachable, measured:** a plan that drops `b` while `kid` references it
  is refused by the drop check before the rename's question is reached on
  master ("a foreign key on `kid` references `b`"); a rename onto the name of a
  view is refused by the plan's claim on names; two renames that swap names are
  refused by the rename intent ("a table `b` already exists"). A table `b` in
  an attached schema does not hold the name in `main`: the engine binds the key
  to the table the rename makes in `main`.
- **What else was asked by name and is right:** every other question the plan
  asks of a rebuilt table (what its text loses, undeclared indexes, triggers on
  it, the row cap, statistics, the order of its children) reads the table the
  database holds now and is asked under the stored name; a key left out of a
  managed table that names the new name refuses the plan before any of them
  (measured). A key to the old name is rewritten by the plan's rename, and is
  seen under the old name when the plan is made and under the new one at apply.

<a id="dec-3544-6"></a>

**DEC-3544.6. A column with a default `ADD COLUMN` refuses is written by the rebuild: NULL in the rows that exist where it may hold NULL, the default where it may not (#3544, row 8, second half).**

- **The rule is the maintainer's** (#3544, 2026-12-19): a nullable column keeps
  NULL in the rows that exist; a `NOT NULL` column takes the declared default in
  them, since it cannot be built otherwise; rows written later take the default
  in both cases, as the engine does. The last is the engine's ordinary
  behaviour and no act of the plan, so the plan's line does not say it
  (DEC-3544.8).
- **What the engine does (measured, SQLite 3.53.1).** `ADD COLUMN` with
  `CURRENT_TIMESTAMP`, `CURRENT_DATE`, `CURRENT_TIME`, `(1+1)`, `(random())`,
  `(datetime('now'))` or `(abs(-1))`, nullable or `NOT NULL`, fails on a table
  that has rows ("Cannot add a column with non-constant default") and is taken
  by a table with none. A constant (`1`, `'x'`, `(1)`, `(-1)`) is taken and the
  rows that exist hold it. So the plan cannot know offline, as for DEC-3544.5,
  and the rule is one fact about the column: `needs_table_rebuild` says it needs
  the rebuild because of its default, and nothing else asks.
- **One plan against two (measured).** Two plans, the column nullable and
  then its default, leave NULL in the rows that exist and the default in later
  rows, as the one plan does for a nullable column. For a `NOT NULL` column the
  second plan is refused by the copy over rows that hold NULL, while the one plan
  gives each row the default: that is the difference, and it is the maintainer's
  rule. A table with no row has no difference. A constant default stays the
  engine's own `ADD COLUMN`, which fills the rows that exist: that path is not
  touched.
- **How the copy writes it.** A column left out of the copy's list takes its
  default for each row, evaluated by the statement: `CURRENT_TIMESTAMP` and
  `(datetime('now'))` give one value to every row of the statement, `(1+1)` the
  same, `(random())` a value for each row (measured). A `NOT NULL` column is left
  out. A nullable one is named in the list and `NULL` is selected for it (measured:
  NULL in each row, and an insert that leaves it out afterwards takes the default,
  in a STRICT table with a generated column beside it too).
- **How the differ tells it apart.** `moved()` asks the dialect whether the add
  would still need the rebuild with the column nullable and with no default; if
  not, the nullability or the default was the only reason and the column is the
  rebuild's to write, beside the rest. A name of the rowid still asks it and is
  refused by name as before. The plan's line for the added column says what the
  rows that exist will hold. That question is one dialect function
  (`rebuild_writes_added_column`), asked by the differ, the emitter's copy and
  the plan's line alike, so that they cannot disagree: a constant default is
  never written as NULL by the rebuild (the emitter once asked only "nullable,
  has a default, not added in place", which a name of the rowid with a constant
  default also met). The default's text is still only an approximation of the
  engine's test, which DEC-3544.7 answers.
- **Kept refused by a fact:** a column replaced under its own name that is added
  this way ("the rebuild itself would write the new column", DEC-3544.3), and a
  table whose only column it would replace.

<a id="dec-3544-7"></a>

**DEC-3544.7. The engine, not the text of a default, judges before a rebuild writes NULL (#3544, PR #3584 review).**

- **The text of a default is an approximation, and now decides data.** DEC-3544.6
  sends a nullable column whose default the classifier does not read as a
  constant to the rebuild, which gives the rows that exist NULL. Where the engine
  adds that default in place, it fills them with it: a wrong result with no
  error. Measured on 113 spellings of a default, on a table with a row, on 3.53.1
  and the bundled 3.54.1 (identical): the engine takes in place, and the text did
  not read as a constant, `1_000`, `(1_000)`, `1_0_0`, `0x1_0`, `1_000.5`, `1.5_5`,
  `1e1_0`, `(1_0)` (digit separators), `_1` and `"a"` (a name or a double-quoted
  word read as a string), `(-(1))`, `(+ +1)`, `(- -1)`, `(CAST(1 AS text))`,
  `(CAST('1' AS integer))` and `(1 IS NULL)` (an expression of constants, which
  the engine folds). The other way, text says constant and the engine refuses,
  there was none, apart from a comment to the end of the text, which the emitter
  closes.
- **The plan still chooses the route by the text** (an offline plan has no
  engine to ask), and **a fact from the engine judges before data is written.**
  The rebuild's mark carries each column it writes for its default, with the
  default's text (`RebuildCheck::written_for_default`). The precheck, which runs in
  the apply transaction before the first statement and in the rehearsal as well,
  asks the engine for each, **on a connection of its own**: a private in-memory
  database of the same library (`Connection::open_in_memory`, as every
  connection of the tool is opened and set up; one for the whole precheck, and
  none where the mark lists no column), with one table of one row, takes
  `ALTER TABLE .. ADD COLUMN cN DEFAULT <text>`, each column under a name of its
  own. If the engine takes it, the rebuild is refused (the wording is in the
  rule below; nothing was changed).
- **Why not on the apply's connection** (PR #3584 round 4). A probe there, in a
  savepoint rolled back, still moves what a rollback does not restore: measured,
  `last_insert_rowid()` 5 became 1, `total_changes()` 7 became 8 (`changes()` is
  the probe's too), and a `NOT NULL DEFAULT (last_insert_rowid())` column the
  copy fills read 1 where it reads 4 with no probe; the authorizer and hooks of
  the connection see the probe's statements as well. The schema versions (main
  and temp), `data_version` and the temporary objects did not move. Whether a
  default is a constant does not depend on the database, so the question goes to
  a connection that holds nothing of it; the apply's keeps what it held. The
  engine's answer does not depend on the connection's settings (measured on all
  112 spellings: `legacy_alter_table`, `foreign_keys`, `trusted_schema`,
  `defensive`, `DQS_DDL`, `DQS_DML`, the encoding and the rest change none; the
  one difference is the artefact of a comment to the end of the text under
  `writable_schema`), and the tool registers no function or collation on its
  connections, so a fresh connection answers as the apply's does (the
  double-quoted word, whose meaning is the setting's, answers the same on both,
  by a test).
- **The probe's statement.** The `ALTER` is one prepared statement, which the
  driver refuses with more text behind it, and that refusal is an error and not
  an answer: the default comes from a declaration, where `validate` refuses every
  text that is not one value, or from a saved plan edited by hand and guarded by
  its checksum alone, and run as a batch on the apply's connection the text
  `1; COMMIT` ended the apply's transaction and `1; ROLLBACK` rolled it back
  (measured). The driver says "more than one statement" only where it can
  prepare the rest; a tail that does not prepare (`1; DROP TABLE main.t`, no such
  table on the probe) comes back as that statement's own error, so a `;` outside
  a string, a name or a comment is refused as two statements before the `ALTER`
  is asked. The engine's answer does not depend on the type, `COLLATE`, `CHECK`
  or `REFERENCES` beside the default (measured on eight forms of eight
  defaults), so the probe gives the column none. Only the engine's own SQL error
  for that statement says "not added in place": the driver carries the extended
  result code as text, and every refusal of a default measured (non-constant,
  a syntax error, an unrecognised token, an incomplete input, a column named in
  the default) is 1, a missing collation 257 (primary code 1 in both). Any other
  code (busy, locked, no memory, read-only, interrupt, I/O, full) and an error
  with no code are returned as the errors they are, and the precheck fails with
  nothing changed. Two statements have no code or typed variant in the driver,
  only its message, and reworded they are still an error. So
  `plan --db` refuses before a plan is written; a plan saved with
  `--no-rehearse` is refused at apply, with the table as it was (measured).
- **The text learns what the fuzz supports.** A digit separator between two
  digits of the number's base is a number (`1__0`, `1_`, `_1` as a number and
  `1_e3` are not, to the engine too), so those go in place. Nothing else is
  taught: the rest of the table stays a gap the precheck covers, and a test names
  the gaps, so that an engine that changes shows.
- **The rule is one, for a column of either nullability: the rebuild writes a
  column for its default only when the engine itself refuses to add that column
  in place.** A `NOT NULL` column left to its default does depend on the text:
  an earlier version of this entry said it did not, on seven spellings that
  happen to agree, and that was wrong. The engine's in-place add stores a text
  column's default as written, and the copy stores the value as the engine
  evaluates it: `text NOT NULL DEFAULT (+ +1.00)` and `(CAST(1.00 AS TEXT))` give
  `'1.00'` in place and `'1.0'` through the copy, `(+ +1.50)` `'1.50'` against
  `'1.5'`, `(- -1.00)` `'1'` against `'1.0'` (measured on 3.53.1 and 3.54.1, 888
  and 906 in-place cases of every spelling above, each of the affinities `text`,
  `integer`, `real`, `numeric`, `blob` and none, nullable and `NOT NULL`: 44
  differences, all a text value; `integer`, `real`, `numeric` and the rest agree
  in value and in `typeof`). So the mark carries, and the precheck asks the
  engine for, every column the one answer calls `Null` or `Default`, and an
  accepted probe refuses the rebuild whatever the nullability: "the engine adds
  `main.t`.`c` in place with the default `..`, and the rebuild the plan makes
  instead would not leave the rows that exist what that add does", which is true
  of both (NULL where the engine fills; a value it evaluates otherwise).
  `RebuildCheck::written_for_default` is the list. The probe's answer does not
  change with `NOT NULL` on the column (measured on all 112 spellings, the only
  one that differs is the default `NULL`, which is `Nothing` and written from no
  default). Nothing else reaches the rebuild for its default: a spelling the
  classifier calls constant goes in place (the engine stores it), whatever the
  affinity, so no difference between the two can arise there.
- **The copy's width counts the `NULL`s.** The insert list and the select list
  both hold them, and 2,001 expressions are refused (measured, with and without a
  rowid alias: 1,999 columns with no alias and one `NULL` is 2,001). The width
  refusal counts them. No other place counts the copy: the peak while the adds
  run holds the in-place adds only, and the written table's width already holds
  the column.

<a id="dec-3544-8"></a>

**DEC-3544.8. The plan's line for a column the rebuild writes is the emitter's own decision, and says only what the plan does to the rows that exist (#3544, PR #3584 review).**

- **One function.** `Dialect::rebuild_writes_added_column(change, after)` answers
  what the copy does with an added column the rebuild writes: `Null` (the copy
  names it and gives NULL: a nullable column with a default `ADD COLUMN`
  refuses), `Default` (left out; its default gives each row a value: the same
  `NOT NULL`), `Nothing` (left out and nothing fills it: `NOT NULL` with no
  default or with the default `NULL`; a table that has a row is refused by the
  copy), `Key` (the column is the table's new rowid alias, which the rows have no
  value for: the rebuild refuses a table that has rows, and the engine numbers
  them whatever the default is). Its answer is `None` for any other change. The
  differ asks it without the table and reads "is there an answer"; the emitter
  builds the copy from it; the plan's line reads it. A rowid name, a column in
  place and a generated column (refused before any plan) get none.
- **The sentence per case**, measured through the tool on the branch: `Null`:
  "the rows that exist hold NULL in it"; `Default`: "the rows that exist take
  the default"; `Nothing`: "nothing gives the rows that exist a value, and the
  copy fails on a table that has a row" (a table that has one is refused by the
  plan against the database, so the line shows on an empty table); `Key`: none,
  the head's line says the rows have no value for the key.
- **No promise about rows written later.** It is the engine's behaviour, not the
  plan's, and was false for the two shapes above: a rowid alias (`NOT NULL
  DEFAULT (40+2)` numbers rows, never 42) and `NOT NULL DEFAULT NULL` (an insert
  that leaves the column out is refused).
- **An offline plan prints no such line** (measured): a rebuild is planned only
  against a database, so offline it exits "needs `--db`" with the add line alone.
  The connected plan has run the rehearsal and its precheck, including DEC-3544.7's
  probe, before it prints, so a line it prints for a nullable column is one the
  probe has accepted. A plan made with `--no-rehearse` prints it before the
  probe and is refused by it at apply, with the fact: the line says what the plan
  does, and apply says what the engine does instead.

<a id="dec-2950-44"></a>

**DEC-2950.44. A rebuild writes the triggers of its table again, from the text the database stores (#2950, item D).**
`DROP TABLE` takes with it every trigger and every explicit index on the table
(measured on SQLite 3.53.1 and the bundled 3.54.1, equal). A trigger on another
table that names this one, and a view over it, survive the drop and the rename
and still work, so they are not touched. DEC-2950.27 refused the table for a
trigger; the maintainer decided on 2026-12-19 (#2950) that they are restated.
Only triggers, in this decision: see the last bullet for the indexes.

- **What is restated, read from the catalog.** The `sqlite_schema` rows of type
  `trigger` whose `tbl_name` is the table (ASCII case folded), oldest first
  (`ORDER BY rowid`), with their `sql`. Nothing of a body is read to say whose it
  is. Triggers are restated in stored order, which keeps which fires first
  (measured: the newest fires first, and `tr3` then `tr1` fired in that order
  after the rebuild).
- **The text is in the plan.** `RebuildTable.restated` (no default; a name and
  a text each) is read when the plan is made, under the checksum. The precheck, in
  the apply transaction and in the rehearsal, compares the table's own triggers
  with it before any statement runs, and refuses by name a trigger the plan does
  not list, a listed one that is gone, a text that differs byte for byte, and
  triggers in another order. A hand-edited text therefore never runs. A plan made
  before this field has none and is not read: no number moves (DEC-2412.2),
  because the plan's fingerprint is made of the schema of what the plan holds,
  which now has the field (pinned by a test). A trigger row with no text is
  refused by the trigger's name.
- **One list.** The differ builds it (`rebuild_fold::add_heads`, from the facts the
  plan session reads, less the triggers the plan drops, which are gone before the
  rebuild runs: names compare as SQLite does, ASCII case folded only, measured on
  `é` and `É`); the emitter, the precheck and the plan's line read
  `RebuildTable.restated` and nothing reads the facts a second time. A declared
  trigger the plan leaves alone is restated like an undeclared one; one the plan
  edits is dropped and made again by the plan's own module changes, as before.
- **A table renamed in the same plan** that holds a restated trigger is refused
  when the plan is made, by the fact that the plan renames it: the in-place
  `RENAME` runs first (DEC-3544.4), and the stored text read before it fails to
  run (`no such table`) while the text read after it has been rewritten by the
  engine, in a quoting that cannot be predicted. The remedy is the maintainer's:
  rename it in one plan and rebuild it in the next.
- **What judges the restated triggers is the check at the end of the plan, and
  there is no schema test of its own.** A rebuild's transaction already takes
  the verdict of DEC-2950.25 before its commit, at apply and in the rehearsal:
  every insert, every delete and one update for each writable column of every
  table is compiled (`Connection::prepares`, DEC-3347.1), and a failure that
  did not exist before the plan is refused with the engine's words, the
  transaction rolled back. A trigger is compiled by the write that fires it,
  so the triggers a rebuild writes again are judged after every edit, drop and
  rebuild of the plan has run. Measured through the tool: a plan that adds a
  column under a trigger that writes `t` by position, or `INSERT INTO u SELECT
  * FROM t`, is refused by the rehearsal (`table t has 3 columns but 2 values
  were supplied`), and with `--no-rehearse` by the apply at its end, rolled
  back and byte for byte as it was; a plan that drops a view, edits the
  trigger that read it and rebuilds the table is planned and applied. A column
  a restated trigger names that the plan drops, in a body's `UPDATE .. SET` or
  in a `WHEN`, is refused when the plan is made by DEC-3093.6. What the plan did
  not break is not the plan's: a trigger broken on another table, a restated
  trigger already broken, and one listing `UPDATE OF` a column the table lacks
  (the engine accepts the `CREATE TRIGGER`) are planned, applied and stand byte
  for byte as they did.
  A self-rename of a column (`ALTER TABLE t RENAME COLUMN c TO c` in a
  savepoint, with `legacy_alter_table` off) was built first and is gone. Measured
  against the verdict on the bundled library, on the same schema: the compile
  sees a positional insert, `UPDATE .. SET` of a gone column, an unknown
  function in a body or a `WHEN`, which the rename test passes; the rename test
  sees a dormant trigger (`UPDATE OF` a gone column with a broken body) that the
  compile cannot fire, and it names the trigger where the compile names the
  column, table or function. Its own faults, each found by review: the
  engine refuses the statement for a column named `oid`, `rowid` or `_rowid_`
  (`cannot rename from rowid alias`), so a valid rebuild was refused; its
  target was decided per rebuild; it read the stored triggers before the plan's
  own edits and drops ran, so a valid plan (a dropped view, an edited trigger)
  was refused; and it refused a database whose schema was broken before the
  plan, which the verdict does not call the plan's (maintainer decision 2 of
  2026-12-03 in DEC-2950.25 said the same). A plan with no rebuild has no
  verdict at apply: with the rehearsal off an in-place add of a column under
  the same trigger applies and leaves it failing (measured; not this change's).
- **A rename beside the rebuild never leaves a stale text.** The engine rewrites
  the stored text of a trigger that names a table or column the plan renames, and
  a rename (classes 1 and 3) runs before a rebuild (class 5, docs/ORDERING.md),
  so the text the plan read could be stale at the precheck. Measured through the
  tool, `plan --db` then apply: a trigger on `t` that names another table or
  column the plan renames is refused by name before any plan (DEC-3093.6) until
  the declarations edit it, and an edited one is dropped and made again by the
  plan, which the drop filter takes out of the list; a name only in a comment or
  a string is not rewritten by the engine, and the trigger is restated; an
  added column beside the rebuild leaves the text byte for byte; a rename of the
  table itself is refused above. The comparison's refusal states the fact that
  holds in every case, the stored text is not the text the plan holds, and
  advises nothing. Cost: the triggers of every table are read by one query on
  `sqlite_schema` in rowid order, grouped by the table's folded name, the text as
  stored, when the first baseline asks (`Snapshot::baseline`), and each table's
  baseline takes its own from it. One `plan --db` sends that query once: the facts
  read before the differ ask it, and the snapshot the refusal after the order
  builds asks no baseline and sends none (pinned through the plan session for 4 and
  41 tables, with `Snapshot::read` alone sending none). The question for one table
  (`restated_of`) is asked once per rebuild by the precheck only, which must read
  the present state. Measured (bundled SQLite 3.54.1, test profile, a trigger on
  every table): the query takes 0.19, 0.69 and 2.79 ms at 400, 1,600 and 6,400
  tables, against 17, 95 and 860 ms for the whole snapshot; `plan --db
  --no-rehearse` with one rebuild takes 0.5 s at 400 tables and 2.9 s at 1,600
  (debug binary). Asking the table's triggers one table at a time for every
  table cost 6.7 ms for 400 tables and 101 ms for 1,600 (system SQLite 3.46.1, a
  scan each, quadratic). The precheck's comparison of a table's triggers with the
  plan's is by name for each trigger: identical lists of 100 triggers take 0.1 ms
  and of 1,000 take 7 ms beside 8 ms to read them and 27 ms to create them, so it
  is not changed.
- **Indexes the reader leaves out stay refused, and so is every index no
  declaration holds.** A file with an expression index or one with a collation on
  a key in the managed set is refused before any plan (`Refusing to compare, plan
  from, or record a partial schema`, measured), so no command reaches a rebuild
  of a table that holds one, and writing it again would be code no command runs.
  The refusal of DEC-2950.27 for an index no declaration holds is therefore kept
  as it was. When the reader stops leaving such an index out, the rebuild must
  restate it from its stored text, between the held indexes where it stood so that
  `index_list` reads as it did (measured: restating in the reverse order reverses
  it); `an_index_the_reader_leaves_out_refuses_the_plan_before_any_rebuild` is the
  test that shows it.

<a id="dec-3544-9"></a>

**DEC-3544.9. A column renamed beside a rebuild is made by the two plans' statements in order (#3544, row 3; the second PR of #3540).**

- **What one plan is.** The engine's own `ALTER TABLE .. RENAME COLUMN`, as the
  plain rename writes it, and then the rebuild of the table planned over the table
  as the rename leaves it, as DEC-3544.4 does for a table's name. A rename is no
  change that moves a column (`rebuild_fold::moved`), so DEC-2950.42 no longer
  refuses it; an added or dropped column is judged as before. The sort already puts
  the rename ahead of the rebuild head of its table; no reordering was needed
  (measured, with the pass that gave it removed).
- **`Renames::leaving`.** The table as the plan leaves it holds a renamed column
  under its new name, in the place it stood. `Renames::apply` carries the engine's
  rewriting of the table's parts and not its columns, and the order engine reads the
  columns of a rebuild's `before` at the rebuild's own step ("as the baseline
  holds them"), so a rebuild that kept the old name found it gone: `no order runs
  this plan's table rebuilds: nothing holds main.t.a before change 1
  (DEC-2950.37)`, even for a table with no check, index or view. `leaving` is
  `apply` and that one re-keying, used by the rebuild only. Making `apply` do it
  for every caller was tried and was wrong: a plan that retypes the renamed
  column then failed at apply (`main.t column a has a different type from the one
  the plan was approved over`), so a caller of `apply` reads the old keys
  (`one_plan_renames_a_column_beside_a_rebuild_as_the_two_plans_do`, its second
  case, fails with it).
- **A trigger of the table is refused, by the facts.** The rebuild writes the
  table's triggers again from the text read when the plan is made, and the engine's
  rename rewrites that text (`new."b"`), so the text the plan holds is not the text
  the database then stores: the precheck refuses it at apply, and written anyway it
  breaks the first insert (`no such column: new.a`, measured by hand). The plan is
  refused before it is written, naming the table, the column's two names and the
  triggers: ``the plan renames the column `a` to `z` and the table holds trigger
  `t_own`, which the rebuild writes again from their stored text; nothing was
  planned``. **No text decides which trigger reads the column**: a scan is not a
  fact to refuse by, so a trigger that does not read it is refused too. **No
  route is named** (the maintainer's decision for #3540). The sentence for a
  renamed table (DEC-3544.4) is a separate arm and is kept byte for byte, route
  included; where both a table and a column are renamed it is the one said. A
  trigger of ANOTHER table is not written again: the engine rewrites it and the
  plan is made. Reading the stored text after the rename, from the rehearsal, would
  lift the refusal and is not built.
- **What was measured**, through the tool, one plan against the two plans, on
  copies of one database (every stored text, the rows with their rowids, a probe
  through the view and through the trigger of another table, the order and the
  classes the plan shows, the plan after it empty, `verify` clean): the same for a
  retype of a column the rename does not involve and of the renamed column itself,
  a name that differs by case only, the old name declared again as a new column,
  another column dropped, a unique key over the column kept and changed, a foreign
  key to the column with the parent, the child, both and neither rebuilt, and the
  child's own key column. A view the rename makes ambiguous is refused by the
  rehearsal with the engine's words, as the rename alone is. A kept check that
  spells a word the rename gives or takes is asked as DEC-3540.1 asks it, with or
  without the rebuild. An offline plan says a rebuild is planned only against a
  database.
- **No input**, so nothing is planned or refused newly: a swap or a chain of
  renames (`pbps rename` refuses a name the declarations already hold, and a name
  that stands in the baseline is read as a retype; a chain is `could not be decided`);
  a generated column, a STRICT table and a WITHOUT ROWID table (refused before any
  plan: the model has no field for them); an expression index (refused to
  read or declare), which is why the question of DEC-3540.1 for an expression key
  is asked by no SQLite input. A rename to or from `rowid`, `_rowid_` or `oid` is
  refused by the tool, before any statement, in the emitter
  (`is_rowid_name`, `pbps-sqlite/src/emit/column.rs`), with the same words alone
  and beside a rebuild: ``renaming a column to or from rowid, _rowid_ or oid: SQLite refuses to
  rename ...`` (reworded by DEC-3544.10). That list of names is the emitter's, older than this
  entry and not decided here. Measured on the bundled library (3.54.1), the engine
  too refuses it for a table with a rowid, a plain one or one with an
  `INTEGER PRIMARY KEY`, in both directions and in any case of the letters
  (`cannot rename to rowid alias: rowid`, `cannot rename from rowid alias: oid`;
  `ADD COLUMN` of such a name likewise); for a WITHOUT ROWID table it accepts,
  and such a table never reaches a plan. An older library may differ.

<a id="dec-3587-1"></a>

**DEC-3587.1. Every SQLite plan transaction takes the end-of-plan check before its commit, asked with `query_only`; the rehearsal's scratch run does not take it twice (#3587).**

- **What was missing.** DEC-2950.25's verdict (`rehearsal::resolution` before the
  first statement, `compare` before the commit) was taken only by a transaction
  that holds a rebuild, so a plan of in-place changes had it only in the
  rehearsal, and `--no-rehearse` left nothing to judge what it leaves. This
  amends, by reference, the sentence at the end of DEC-2950.44's check bullet
  ("A plan with no rebuild has no verdict at apply") and the two sentences of
  DEC-3093.6 that say a plan made without the rehearsal "applies with" a stale
  trigger text ("without it the plan applies with the stale text, and the next
  write that fires it fails"): the apply now refuses it, and
  `a_rename_a_kept_trigger_did_not_follow_is_refused_by_the_rehearsal`, which
  DEC-3093.6 cites, pins both. Those entries are not edited.
  Measured through the tool on a build of `origin/master` (release): a table
  `t(a, b)` with `CREATE TRIGGER g AFTER UPDATE ON t BEGIN INSERT INTO t
  VALUES(new.a+1, new.b); END`, a third column declared: `plan --db` refused, `plan
  --no-rehearse` then `apply --plan` applied, and the next `UPDATE t SET a = a`
  failed with `table t has 3 columns but 2 values were supplied`.
- **The gate is one condition in one place**: `apply` opens its plan transaction
  with `Verdict::Take`, and a SQLite connection then takes `resolution` right
  after the transaction begins, under its lock, and `compare` before the commit.
  There is no list of kinds. A transaction that holds a rebuild takes its own
  verdict whatever the caller says (DEC-2950.25). The parameter has no default,
  so a caller cannot skip the check without writing `Verdict::CallerTakes`, which
  only the rehearsal's scratch run does: it takes its own verdict on a connection
  that may write, and a second one there answered first, with less (measured on a
  prototype: the plan-time sentence changed from "the trigger `g` on `u` does not
  compile" to "an insert into `u` does not compile", and one more before and
  after pair was paid). Another engine's connection has no such check
  (`Conn::sqlite()` is `None`).
- **Why no narrower gate.** Measured on the bundled library (3.54.1), the
  in-place statements the emitter writes, each with the write or the `SELECT` that
  fires a trigger or reads a view, before and after: `ADD COLUMN` breaks a
  trigger of another table that inserts by position or `INSERT .. SELECT *` into
  a fixed-width table; `DROP COLUMN` breaks a positional insert (a trigger or view
  that names the column is refused by the engine itself); `DROP TABLE` leaves a
  view or a trigger of another table that reads or writes it; `DROP INDEX` leaves
  a view that names it `INDEXED BY` and a trigger's `ON CONFLICT(a)` that needed a
  unique index; dropping or re-creating a view leaves what reads it; creating or
  replacing a trigger is accepted whatever its body names, and it fails when it
  fires; dropping the `INSTEAD OF` trigger of a view leaves the write that reaches
  the view (`cannot modify v because it is a view`). Renaming a column or a table
  (the engine rewrites triggers and views), adding an index, adding or dropping a
  check or a foreign key, `SET`/`DROP NOT NULL` and creating a table (which can
  only mend a trigger that named it) break nothing. A gate on "the plan changes a
  table's columns" would leave the trigger, the dropped `INSTEAD OF` trigger and
  the dropped index unjudged: through the tool, with the rehearsal off, those
  three applied and left a write failing, and are now refused. A drop of a column,
  a table or a view that a trigger reads is also stopped at plan time by
  `drop_blockers` and `module_dependents`, which this does not touch.
- **A stored-type edit takes it, and cannot break what it was measured against.**
  An edit of a column's stored type (`varchar(10)` to `varchar(20)`, no value
  moves) under a trigger whose `WHEN` compares the column and whose body
  `CAST`s it, and under a view that reads and `upper()`s it, applied with the
  check, the trigger fired afterwards (`hello` became `hello!`) and the view
  answered (`HELLO!`): `a_stored_type_edit_is_judged_and_breaks_neither_a_trigger_nor_a_view`.
- **Asked with `query_only`, as a rebuild's is.** The isolation that names a
  trigger changes the schema inside a savepoint (DEC-3347.1), and the target's own
  connection is not made to do that for a check. So the words are the rebuild's:
  they name the write, not the trigger (`an insert into `u` does not compile
  after the plan, though it did not fail before it: table t has 3 columns but 2
  values were supplied`), and the line under `Unresolved` is the one the rebuild
  path gives, with `Nothing has been applied — the transaction was rolled back.`
  No route is named. `Connection::asking` in `pbps-db` and
  `ForeignKeysOff::enforcing` are one guard (`ask_with`) with one difference,
  whether enforcement is turned on while the question runs; `query_only` is read,
  set, and read back on every exit, unwinding included, and a connection on which
  it cannot be confirmed restored is closed, as before.
- **What it does not blame.** The comparison is of what resolved before the plan
  with what resolves after it, each by its own key (DEC-3347.1): a trigger broken
  before the plan, with an unrelated in-place change, is applied; a plan that
  mends it, or drops it, is applied; an old break and a new one: only the new one
  is told. Measured through the tool with the rehearsal off. Temp triggers and
  attached databases are not read (DEC-3347.1's table): the apply's connection
  opens one file and attaches nothing.
- **What it leaves.** Nothing but the ledger. A refused apply records its failure
  entry in the ledger, as the rebuild's refusal does, so the file is not byte for
  byte as it was; the stored schema and the rows are
  (`an_in_place_plan_with_the_rehearsal_off_that_breaks_a_trigger_is_refused_at_apply`).
  After an applied plan the stored text equals what the same statement leaves
  without the check, and `query_only` and foreign keys read as they were
  (`the_check_leaves_no_residue_in_the_stored_schema`).
- **Cost, in tables and in rows.** Tables: measured with timers around the two
  calls in a prototype of this design (release build, one added column, N tables
  each with one trigger, a call count of 1 each): one `resolution` and one
  `compare` take 1.1 and 1.1 ms at 100 tables, 4.0 and 4.0 ms at 400, 15.8 and
  15.7 ms at 1,600, against whole applies of about 0.13, 0.22 and 0.3 s, so about
  2 %, 4 % and 10 %; linear in the tables. Rows: the first form of the check also
  ran `PRAGMA foreign_key_check` once for each table with a key, in each of the two
  calls, which reads every row of the child. Measured on a database with one
  parent of 1,000 rows and one child with a key to it (release build, bundled
  library; the same pragma timed on a copy through the system library 3.46.1): 23
  ms for 1,000,000 child rows and 0.23 s for 10,000,000, with or without an index
  on the child's key, so the pair cost about 0.05 s and 0.45 s of every apply of
  an unrelated `ADD COLUMN`. Whole applies, minimum of five runs on the same
  file (the runs themselves vary by more than the small figures, so only the
  10,000,000 row case without the index is a signal): at 10,000,000 child rows
  `origin/master` 0.40 s, the first form 1.22 s, this form 0.45 s; at 1,000,000
  0.16, 0.20 and 0.17 s; at 10,000 rows no difference. The in-place check now
  asks only what compiles (below, and the bullet on evaluation), so it reads no row of any table: the call count
  of `foreign_key_check` is 0 for an apply of an in-place plan, down from two for
  each table with a key
  (`asking_only_what_compiles_reads_no_row_of_a_table_with_a_key`). The scan stays
  the rebuild's. The plan-time rehearsal's own `resolution` and `compare` on the
  scratch copy do run the scan, once each, as they did before this change: that
  cost is in the plan, on a copy in memory, and is not changed here. The whole apply of the built
  form at 1,600 tables took 0.32 to 0.56 s in three runs against 0.25 to 0.40 s without
  the check, which is inside the noise of a run.
- **What is asked of the keys: a transaction with enforcement on is not asked for
  orphans.** The orphan scan was built for a rebuild, which runs with enforcement
  off and can leave an orphan (DEC-2950.25). A plain or an editing transaction
  runs with enforcement on, and the engine answers an orphan at the statement, or
  at the commit where a key is deferred. Measured on the bundled library
  (`PRAGMA foreign_key_check` after each plan; a refused statement or commit
  leaves the data as it was): `DROP TABLE` of a parent with rows in the child:
  `FOREIGN KEY constraint failed` (with the key deferred, at the `COMMIT`); of a
  parent whose child is empty: applied, no orphan; renaming a table or a column on
  either side, `ADD COLUMN` (a `REFERENCES` column with a default other than null
  is refused by the engine), `DROP COLUMN` of a column of the key or of an
  unrelated one, creating an index, adding a check, `SET NOT NULL`, dropping a
  foreign key, creating a table: no orphan afterwards. A stored-type edit of the
  child's or the parent's key column (`integer` to `bigint`, `text` to
  `varchar(5)`) writes the schema text and no row, and left no orphan; one that
  would move an affinity is a rebuild. Dropping the unique index a key to a
  parent column needs leaves the key unusable (`foreign key mismatch`), which is a
  write that no longer compiles and is asked. So the in-place verdict asks
  `Asks::Compiles` (everything compiled, nothing evaluated: no row read, no default run, no view stepped) and the rebuild asks
  `Asks::CompilesAndOrphans`, as before; `compare` asks what its `before` asked.
  The parameter is a typed value of `resolution_asking`, not a boolean, and the
  transaction names it where it takes the check (`resolved_before`), never by
  reading SQL text.
- **No switch is offered for what the plan does on the copy.** The rehearsal's
  refusal of a statement that the data refuses, or of a plan that leaves a write
  that no longer compiles, used to end by offering `rehearse: false` or
  `--no-rehearse`; with this decision following it moved the refusals measured
  to apply and added a failure entry (but see the limit, below). The sites on SQLite: `rehearsal.statement`
  (a statement the data refuses on the copy runs at apply as it did there:
  `a_statement_the_data_refuses_is_refused_on_the_copy_and_at_apply_without_a_switch`),
  and `rehearsal.resolution` from the compare or from a rebuild's transaction
  (the refusal at apply is `refused_at_apply`): both now state the facts and
  say, as a fact, that apply takes its own check of the end of the plan whether or
  not the plan was rehearsed (not that it refuses the same plan, which the limit
  below shows is not so), or, for a statement, that apply runs the plan's
  statements (not that the data refuses them there too: rows written between the
  plan and a later apply can lift a refusal), and name no route. The switch
  stays where the rehearsal cannot run for a reason of its own: a copy over the
  size limit, one that grew while it was copied, a database busy for the whole
  wait (`rehearsal::WAY_OUT`, unchanged). The PostgreSQL and SQL Server sites
  (`rehearsal/connected.rs`) are untouched: those engines take no check at apply.
- **A stated limit: the apply-time check does not see everything the rehearsal
  sees.** The rehearsal asks on a copy that may write and asks each trigger
  alone; apply asks with `query_only`, which sees a write and not each trigger of
  it (DEC-3347.1's read-only limit, `a_read_only_connection_cannot_tell_a_second_broken_trigger_of_one_write`).
  Where a write already failed before the plan, a second broken trigger of the
  same write is not told at apply. Measured through the tool (release build,
  bundled 3.54.1): `old` (`AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END`,
  already broken in the database) and a declared `fresh` (`AFTER INSERT ON t BEGIN
  INSERT INTO missing VALUES (1); END`): `plan --db` is refused with
  ``the trigger `fresh` on `t` does not compile after the plan: no such table: main.missing``;
  `plan --no-rehearse` then `apply` applied it (exit 0, `fresh` stored). Where the
  write did not fail before, the same trigger is refused at apply. Pinned as
  present behaviour, by name, in
  `a_second_broken_trigger_of_a_write_that_already_failed_is_told_by_the_rehearsal_and_not_at_apply`;
  a change that closes the limit changes that test and this bullet.
- **Compiled, never evaluated (round 3 of #3597).** The first form of the in-place
  check was said to "only compile" and did not: `resolution` stepped
  `SELECT (<default>)` for every stored default and `SELECT * FROM <view> LIMIT 0`
  for every view. What the engine does for each question, `Asks::Compiles` after
  this decision: prepared, and nothing else is stepped but the catalog (pragmas and
  `sqlite_schema`, deterministic reads that run no user expression). Views,
  tables' writes, triggers' `UPDATE OF` lists and the key's insert: prepared (the
  trigger isolation is DDL). Defaults: **were stepped, now prepared.** A default
  that fails on some evaluations (`abs(CASE WHEN random() > 0 THEN
  -9223372036854775808 ELSE 1 END)`, integer overflow; `json(CASE WHEN random() > 0
  THEN '{' ELSE '1' END)`, malformed JSON) answers differently on two askings of
  an unchanged schema: 115 of 200 and 99 of 200 evaluations failed in a loop on the
  bundled library, while a `SELECT * FROM v LIMIT 0` over the same expression
  (plain, ordered, grouped, distinct, compound, materialized, windowed, over rows)
  failed in none of 200 (`LIMIT 0` evaluates nothing, measured; a view is
  prepared all the same, so that no question of this verdict steps anything).
  Through the tool, a table with the first default and an unrelated `ADD COLUMN`
  on another, `plan --no-rehearse` then `apply`, 40 applies on copies of one file:
  `origin/master` refused 0, the first form refused 14 and, on a second run, 6
  (words: ``the default of `d.a` cannot be evaluated after the plan: integer
  overflow``), and this form refused 0. No in-place change can make a default not
  compile (it names no object), so nothing is lost by not stepping it; what does
  not compile after a plan is still refused
  (`a_default_that_sometimes_fails_does_not_make_an_unrelated_in_place_plan_refused`,
  its negative; `what_compiles_is_the_same_on_every_asking_of_an_unchanged_schema`,
  with the whole resolution as the negative, which disagrees with itself;
  `compiles_runs_no_default_and_still_reports_one_that_does_not_compile`, which
  shows a prepare gives a missing function the evaluation's own words). A question
  that can differ run to run does not belong in a before and after comparison.
  **Not changed here, and stated:** the whole resolution (`CompilesAndOrphans`) of
  a rebuild and the plan-time rehearsal still evaluates defaults, as on
  `origin/master`, and has the same false refusal there: a rebuild beside such a
  default, 10 of 40 refused on `master` and 11 of 40 on this branch; the
  rehearsed `plan --db` of an in-place plan, 5 of 40 on `master` and 9 of 40 here.
  Not stepping it there would stop the rebuild from refusing a default that fails
  every time: a rebuild that restates a column's default as `json('{')` is
  refused on `master` with ``the default of `t.y` cannot be evaluated after the
  plan: malformed JSON``, which a prepare does not say. That is a change of what
  the rebuild verdict catches and is left to the maintainer.

<a id="dec-3598-1"></a>

**DEC-3598.1. The before-and-after check evaluates a column default only where the plan writes it, and compiles every other (#3598).**
This closes the part DEC-3587.1 left "to the maintainer" (maintainer decision of 2026-12-22, the first of three candidates).

- **The question.** A comparison of a database before and after a plan may only ask
  a question whose answer is the same for two askings of an unchanged schema.
  `SELECT (<default>)` is not: a default that fails on some evaluations
  (`abs(CASE WHEN random() > 0 THEN -9223372036854775808 ELSE 1 END)`) or whose
  answer depends on the connection (`total_changes()`) passes before and fails
  after, and the plan is refused for a default it never touched.
- **What is evaluated.** `compare` steps `SELECT (<default>)` for each default in
  `DefaultsWritten::of(plan)`: a column the plan adds (`AddColumn`), a default it
  alters to a new value (`AlterColumnDefault` with a default after), and every
  default of a table it creates (`CreateTable`), by the names the plan leaves
  (`Renamed`). **Every other default is prepared**, as `Asks::Compiles` prepares
  all of them. The decision is the plan's typed changes; the text of a default is
  read by no one. `resolution`, taken ahead of a plan that is not yet known to it,
  compiles all.
- **Why the typed changes and not the stored text.** A rebuild's new `CREATE
  TABLE` repeats every column's default, so "the table is rebuilt" says nothing,
  and a rename keeps one. Measured through the tool (release build of
  `origin/master`, bundled library): `n` retyped alone plans `rebuild_table` and
  `alter_column_type`; the same with a renamed `a` plans `rename_column`,
  `rebuild_table` and `alter_column_type`; a default changed plans
  `alter_column_default` as well; a column added plans `add_column`; a rebuild's
  parts account for all that it changes, so none of its unchanged defaults is
  named. The stored text did not change across a rebuild in any of 13 spellings
  (case, spacing, a comment, quotes, signs, hexadecimal, `TRUE`,
  `current_timestamp`), so a comparison of texts would also have agreed, but it
  would have to pair a renamed column's two keys and read SQL; the plan already
  says what it writes.
- **What it does to the rows measured on `origin/master`** (40 runs each, copies of
  one file, the default above on table `d`; refused of 40): a rebuild of another
  table, `plan --no-rehearse` then `apply`: 9; the same with the rehearsal: 14 at
  `plan` and 6 more at `apply`; an in-place `ADD COLUMN` on another table,
  `plan --db`: 6; the same, `--no-rehearse` then `apply`: 0 (DEC-3587.1). With a
  default that fails only after a row was written: refused before this change on an untouched
  table, on a rebuilt table whose default is unchanged and on a renamed column that
  keeps it, accepted after it (`a_default_the_plan_leaves_is_not_evaluated_by_the_rehearsal_or_at_apply`,
  `only_a_default_the_plan_changes_is_evaluated_after_it`).
- **What is still refused.** A default the plan writes and that fails to run: a
  default changed to `(json('{'))`, ``the default of `d.a` cannot be evaluated
  after the plan: malformed JSON``, in the rehearsal and at apply; one written as
  `(nosuchfunc(1))`, the engine's own words (a prepare gives the same); a column
  added by a rebuild with a default that fails (`a_default_the_plan_writes_is_evaluated_and_refused_where_it_fails`,
  `a_written_default_that_fails_always_is_refused_and_an_unchanged_one_is_not`).
  No plan makes an unchanged default stop compiling (it names no object), so
  nothing is lost by compiling it.
- **Names.** The three changes that write a default carry the declared (final)
  names (the differ builds them from the declared side), and the set keeps them
  as they stand, through no rename: a name a rename gave up and a new column
  took again names the new column. The tool does not accept that plan (`pbps
  intent --rename` refuses it: ``declares both `a` and `b``, and the table twin
  ``declares `main.d` and ... `main.e```), so the rule is held by a test over
  hand-built changes (`a_name_a_rename_gave_up_and_a_new_column_took_is_the_new_columns`).
  The reading lists every kind of change, with no wildcard arm; a rebuild's
  parts are entries of the plan beside it, so a default only a rebuild's part
  changes is written (`a_rebuilds_default_is_written_only_by_the_part_that_changes_it`).
- **A plan that only creates a table is in place, and writes any expression.**
  Measured on a release build of this change and of `origin/master` alike
  (identical): a table created with a default `(json('{'))` or
  `(abs(-9223372036854775808))`: `plan --db` is refused (``malformed JSON``,
  ``integer overflow``); `plan --no-rehearse` then `apply` applies it, the check
  of an in-place plan only compiling (DEC-3587.1), and the table then holds a
  default that fails every insert omitting the column. Not changed here. An
  in-place `ADD COLUMN` cannot write one: the engine refuses a non-constant
  default on it (``Cannot add a column with non-constant default``, measured for
  `(1+2)`, `CURRENT_TIMESTAMP`, `(random())` and the two above on a table with a
  row), and the plan then writes the column by a rebuild (DEC-3544.6).
- **The remaining edge, stated.** A volatile default the plan itself writes can
  still be refused at random: a rebuild that adds a column whose default is
  `abs(CASE WHEN random() > 0 ...)` passes its evaluation before the commit about
  half of the time. A plan that writes a default has answered for it. One more
  difference: the `before` of a rebuild only compiles, so a plan that rewrites a
  default which always fails into another which always fails is refused where it
  was silent, because the plan writes a failing default.
- **Cost.** One statement for each default, as before: 1,000 tables of 10 defaults
  ask 10,000 statements before the plan and 10,000 after it, whatever the plan
  writes; a default the plan leaves is prepared where it was stepped, and one it
  writes is stepped once instead of prepared (`a_default_the_plan_leaves_costs_one_prepare_and_one_the_plan_writes_one_step`:
  10,000 compiled and none evaluated for no written default, 9,999 and 1 for
  one).

<a id="dec-3544-10"></a>

**DEC-3544.10. A column named `rowid`, `_rowid_` or `oid` is refused when added, dropped or renamed, by the engine's fact and by what a rebuild would do to the table's readers (#3544, the last row).**

- **What is said.** The refusal states two facts and names no route. SQLite
  refuses `ADD COLUMN`, `DROP COLUMN` and `RENAME COLUMN` of such a name on a
  table that has a rowid (``cannot add rowid alias``, ``cannot drop rowid alias``,
  ``cannot rename to|from rowid alias``; measured on the bundled library, 3.54.1,
  in any case of the letters and quoted or not, for a plain table and for one with
  an `INTEGER PRIMARY KEY`). And no rebuild is planned, because in a table rebuilt
  with such a column (without one) a check, an index predicate, a view or a trigger
  of the table that spells the name reads the column where it read the row's number
  (the row's number where it read the column). It says what a rebuild does, and
  claims nothing of the table's own objects: nothing is scanned to say it. It
  replaces the words that said the rebuild was "not built yet", which was not the
  reason: rebuilds are built, and the engine's refusal is.
- **One source of words.** The dialect says it
  (`Dialect::no_rebuild_reason`, SQLite's in `emit/need.rs`), the differ refuses
  exactly the changes the dialect gives such words for and repeats them, and the emitter
  says the same for a plan with none (`plan --db` of the rename, which the
  emitter refuses). The differ names no engine and no name: the dialect says which
  change it is.
- **What was measured** (the rebuild simulated by hand on the bundled library, the
  same for the four names and four spellings, on a plain table and one with an
  `INTEGER PRIMARY KEY`). A view, a partial index predicate, a trigger body
  (`new.rowid`, `SELECT rowid FROM t`) and a trigger head (`UPDATE OF rowid`) are
  rebound silently in both directions: on an add the row's number reads as NULL, on
  a drop the column reads as the row's number. A quoted expression key
  (`("rowid"+0)`) is rebound silently too. A bare or bracketed expression key
  cannot exist before an add, and the engine refuses it at the rebuild of a drop. A
  check `rowid > 0` is silent on an add (a NULL passes), and the engine refuses
  `rowid IS NOT NULL` at the copy. A generated column or a foreign key cannot exist
  before an add, and the engine refuses the rebuild's `CREATE` of a drop. Nothing
  finds a silent cell afterwards: `integrity_check` is `ok`, `verify` sees no drift
  and `plan --db` plans no change.
- **What already catches part of it.** Asked directly of such a name,
  DEC-3540.1's question refuses every kept check, predicate or key that spells
  it, in every shape, because the engine cannot say what it reads; through the
  tool an add shows this entry's refusal alone, and a drop beside a kept check or
  predicate that spells the name also shows DEC-3272.1's. Neither reads a view or
  a trigger: nothing refuses for those.
- **A table that is created** with such a column plans, applies and verifies, and
  `pull` reads it back: no statement the engine refuses is written.
- **Decided by the maintainer (2026-12-22): it stays refused.** The other
  candidate was a plan where no check, predicate, key, view or trigger of the
  table spells the name, with a scan of the table's views and triggers for the
  three names to refuse the rest. It is not built: SQLite itself refuses to add
  such a column, a reader that spells the name changes meaning with no sign
  (measured above), and a table
  can still be created with one. This is the answer to the last row of #3544.
- **Not decided here.** A WITHOUT ROWID table, where the engine accepts all three,
  never reaches a plan, because the model has no field for it. An older library may
  differ. The list of names is the emitter's, older than this entry.

<a id="dec-3619-1"></a>

**DEC-3619.1. An in-place plan's check at apply evaluates the defaults the plan writes, and compiles every other (#3619).**

- **The rule, one.** The end-of-plan check compiles every default and evaluates the
  ones in `DefaultsWritten::of(plan)` (DEC-3598.1), whatever it asks of the keys.
  `Asks` says what is asked of foreign keys and views (`Compiles`: no row read, no
  view stepped; `CompilesAndOrphans`: both); it no longer says whether a default
  runs. `compare` already passed the plan's set in both cases, so the change is
  one condition in `default_answered`, and the in-place and the rebuild's check
  differ only in the orphan scan and the views. This amends by reference the
  sentences of DEC-3587.1 that say the in-place check runs "no default" ("compiled,
  never evaluated"), and the paragraph of DEC-3598.1 that says a created table's
  default is only compiled at apply ("Not changed here"); those entries are not
  edited. DEC-3587.1's reason for compiling is unchanged for the defaults it was
  about: a default that already stands may fail on some evaluations or answer by
  the connection's state, and the plan did not cause it.
- **Measured before** (release build of `origin/master`, bundled SQLite 3.54.1, a
  table `t` with a row; the plan is made with `--no-rehearse`, then applied):

  | plan | `plan --db` | `--no-rehearse`, `apply` |
  |---|---|---|
  | creates `n(a default (json('{')))`, in place | refused: ``the default of `n.a` cannot be evaluated after the plan: malformed JSON`` (exit 2) | **applied**, exit 0; `n` exists; `verify` ok |
  | creates `n` with a good expression, a constant, no default | applied | applied |
  | adds `b` with a constant default (in place, `ADD COLUMN`) | applied | applied |
  | adds `b` with `(json('{'))` (not a constant: a rebuild) | refused, as above | the plan is a rebuild: refused at apply (``the default of `t.b` cannot be evaluated after the plan``), exit 1, nothing applied; with `(lower('X'))` applied |
  | alters a default (to a constant, to `(json('{'))`, or removes it) | as above | always a rebuild: the bad one refused at apply, the others applied |
  | creates `n` (bad) beside a rebuild of `t` | refused | refused at apply, ``Nothing has been applied`` (a rebuild's transaction evaluates what the plan writes) |
  | creates `n` (bad) beside a stored-type edit of `t` (DEC-3485) | refused | **applied**, exit 0 (the editing transaction takes the in-place check) |

  So the ways an in-place plan writes a default are two: a table created (any
  expression) and a column added with a constant default (which the engine takes
  and cannot fail: the emitter's classification of what `ADD COLUMN` takes is
  checked against the bundled library by `add_column_is_written_exactly_when_the_engine_takes_it_on_a_table_with_rows`).
  The gap was the first, in the plain transaction and in the editing one.
- **What a default can run.** A default cannot hold a subquery or a column (the
  declaration is refused, or the engine says `default value of column [a] is not
  constant` at the `CREATE`). It can call a scalar function: `random()`,
  `total_changes()`, `changes()`, `last_insert_rowid()` and `sqlite_version()` are
  accepted and read connection state; `load_extension(...)` is refused (``not
  authorized``); `1/0` is NULL, not an error. The check runs under `query_only`
  (DEC-3587.1), so nothing a default calls can write.
- **Cost, counted.** `an_in_place_verdict_runs_exactly_the_defaults_the_plan_writes`
  asks as an in-place plan asks (`Asks::Compiles` before and after) over 1,000
  tables of 10 defaults each, and counts statements that prepare and statements
  that run a default (compiled, evaluated): a plan that writes none, (10,000, 0);
  one default, (9,999, 1); three, (9,997, 3). A written default is run instead of
  prepared, so the number of defaults asked does not change, the number run grows
  by the defaults written, and no row of a table is read
  (`asking_only_what_compiles_reads_no_row_of_a_table_with_a_key` holds). Nothing
  grows with the schema.
- **A default that fails only sometimes, when the plan writes it.** It is the plan's
  own default, so the refusal is right (DEC-3598.1, "The remaining edge"): one
  evaluation, accepted or refused with the same words, and a second `apply` of the
  same plan may pass. A volatile default that evaluates (`random()`,
  `CURRENT_TIMESTAMP`) is run once and accepted. A default the plan leaves is
  compiled, so the three rows of #3598 stay at no refusal
  (`a_default_the_plan_leaves_is_not_evaluated_by_the_rehearsal_or_at_apply`, unchanged).
- **What it leaves.** The refusal is the rehearsal's and the rebuild's sentence,
  with ``Nothing has been applied — the transaction was rolled back.``: the table
  is absent afterwards and the stored schema is as it was
  (`an_in_place_apply_refuses_a_created_tables_default_that_fails_when_run`, which
  also pins the stored-type edit beside it and, as negatives, a good expression, a
  constant and no default).
