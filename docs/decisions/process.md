# Repository process

CI, the merge queue, and how tests are arranged. Part of the [decision
record](../DECISIONS.md), which says how to add an entry here.

<a id="decision-49"></a>

49. **A guard built twice is a guard that fires early.** `dev::Container::start`
    built its cleanup guard, then *shadowed* it with a second one holding the
    same container id. A shadowed binding is not dropped early — it lives to the
    end of the function — so the first guard's `Drop` ran `docker rm -f` on the
    container just returned, and `plan --dev docker://...` failed with
    "connection refused" from the day the feature was written. It survived
    because **every `--dev` test passes a connection string**: the docker path
    had no coverage at all. `scripts/live-tests.sh` now sets
    `PBPS_TEST_DEV_IMAGE` to cover it; CI's live job deliberately does not, as a
    second SQL Server on that runner is a CI decision of its own.

<a id="decision-198"></a>

198. **A live test arranges its state over its own connection, in its own
    database.** Four tests in `flow.rs` needed state the tool will not produce —
    a lock held by somebody else, a table with an `IDENTITY` no `ALTER` can add
    — and reached for it with `docker exec pbps-test-mssql … sqlcmd`. Each
    treated a failure to reach the container as a reason to `return`, so on a
    host whose `docker` cannot see it (this suite also runs under podman) they
    reported a pass having executed nothing. Measured: with `docker` replaced by
    a program that exits 1, all four were green; the bug one of them was written
    to catch went unmeasured for as long as that was true.

    They now run their statements through `pbps_db::Conn` on the connection the
    test already has, which the file does in a dozen other places, and a failure
    is a panic: setup is a precondition, and a test that cannot arrange its
    state has not passed. Against an unreachable server the four now fail with
    `cannot reach the server under test`.

    Making them run exposed the second half. All four worked in whatever
    database `PBPS_TEST_DB` names, shared with every other test in the file, and
    the ledger entries and tables they leave behind made *other* tests fail —
    which ones depending on the order they ran in. So each takes a database of
    its own, as every other state-writing live test here already does. Teardown
    stays tolerant: after the assertions, a failed `DROP` hides nothing, while a
    panic there would replace the failure the test actually found.

<a id="decision-199"></a>

199. **One helper owns a per-test database, and a guard drops it.** 198 gave
    four live tests a database of their own by copying what eleven others did
    by hand, and the copy inherited both defects the hand-rolled shape carries.

    The connection string was built as `format!("{server};Database={name}")`
    with `PBPS_TEST_DB` verbatim. An ADO.NET string is a list of `key=value;`,
    so a trailing separator is legal and makes `;;`, which tiberius refuses:
    "Key must not be empty". Measured — every one of those tests creates its
    database and then cannot connect to it. `with_key` trims the trailing
    separator and any whitespace, and is the only place a key is appended.

    The drop was each test's last statement, so an assertion that panicked
    skipped it, and the name carries the pid, so the next run created a
    differently named database rather than reclaiming the old one. Counted on
    the shared container: 58 left behind. `OwnDatabase` drops in `Drop`, which
    runs while unwinding. The teardown stays tolerant for a second reason
    there: a panic during unwinding aborts the process and would take the rest
    of the suite with it.

    Both halves are pinned by tests that fail when reverted — the string one
    without a server, since the defect is in the string.

<a id="decision-206"></a>

206. **CI is a gate started by hand, not feedback on every push.** The
    workflow no longer has a `pull_request` trigger. A review round takes
    several commits, and running the full matrix on each of them spent the
    private repository's minutes on states nobody would merge. Instead, the
    checks CI runs are run locally before every push (CLAUDE.md), and CI is
    started once, on the commit about to be merged, with
    `gh workflow run ci.yml --ref <branch>`. A repository ruleset
    (`ci-before-merge`, outside the repo — hence this entry) requires the
    `ci-gate` commit status to be green on the PR head, so a push after the
    run clears it and the run has to be repeated. The ruleset is strict: the
    branch must contain the latest `master` before the merge, so the tree CI
    ran on is the tree the merge commit holds, and this workflow runs nothing
    on `master` after a merge. (The dependency audit is a separate workflow and
    keeps its own `master` trigger: its subject is the advisory database, which
    moves without the tree.) The price is that a PR waiting while `master`
    moves has to rebase and run CI again; with one issue in flight at a time
    that is rare, and the alternative — a post-merge run on `master` as a
    safety net — doubled the minutes of every merge to cover it.

    **The first version of this did not work, and looked as though it did.**
    It required the five job names directly, on the theory that a check run
    on the head commit is a check run. It is not: a check run reaches a pull
    request through the *check suite* that holds it, and a suite is
    associated with the PR only when the run's event is one of
    `pull_request`, `pull_request_target`, `push` or `merge_group`. A
    `workflow_dispatch` suite is associated with nothing. So the Actions tab
    showed five green jobs on the PR head while the PR's own checks list
    showed none and the merge box sat on "Expected — Waiting for status to be
    reported" forever. The gate this entry describes had locked out the very
    pull request that introduced it.

    The repair keeps the trigger and changes what is reported: a `gate` job
    needing all five writes one `ci-gate` **commit status** to the dispatched
    SHA. A commit status has no suite — it is addressed to a commit and read
    off that commit — so the association problem cannot arise. It is also
    what makes the expiry exact rather than incidental: a status belongs to
    one SHA and is never inherited, so the next push starts with no `ci-gate`
    and the gate is shut without anyone clearing anything.

    Not the Checks API, which is the more commonly suggested workaround for
    the same limitation: a check run created that way still lands in a suite,
    and a suite is the mechanism that just failed here. Not a
    `pull_request` trigger with a label or `ready_for_review` guard either —
    a required job skipped by `if:` reports `skipped`, which GitHub counts as
    success, so the guard that saves the minutes is also the guard that opens
    the gate. Not a merge queue: `merge_group` would be associated correctly,
    but merge queues need an organisation-owned or public repository and this
    one is neither.

<a id="decision-374"></a>

374. **`maintain` is gated on the connected server, and the live suite
    therefore runs two PostgreSQLs.** ADR-0010's amendment set the rule: the
    model holds no server version, so `validate_role` cannot ask. The reading
    is `pbps_pg::roles::unsupported_permissions`, called on the connected path
    the way `plan --db` gates on SQL Server's edition.

    "This engine refuses the word" and "this engine takes it" are two
    different servers, and no single one can show both, so
    `scripts/live-tests-pg.sh` and the `live-pg` CI job start a pinned
    PostgreSQL 16 beside the pinned 18. Measured on it: `server_version_num`
    160015, `GRANT MAINTAIN ON t TO r` is `unrecognized privilege type
    "maintain"` (SQLSTATE 42601, the parser stopping at the word), and the
    owner's default relation ACL has no `m`. A bump of that pin must stay
    below 17, or the test asserting the refusal passes for no reason.

<a id="decision-375"></a>

375. **A live permission test that runs as a superuser measures nothing.** The
    SQL Server suite learned it with `sa`, which holds `CONTROL` and
    short-circuits the whole permission list — how three permission bugs
    survived that suite's first run. On PostgreSQL it is worse: a superuser
    does not consult an ACL at all. So every test in the roles section of
    `pbps-pg/tests/live.rs` acts through a `LOGIN` role created for it, and
    the pull is exercised as that role too — a read that needs a superuser is
    a read that fails in the one environment that matters. `pg_roles` rather
    than `pg_authid` for the same reason: the second holds the password hashes
    and is superuser-only.

    Those tests assert on the **SQLSTATE**, not on the message.
    `tokio_postgres::Error` renders as `db error` and keeps the server's text
    in a source the seam deliberately does not carry (ADR-0014 §1), so a test
    matching on prose would pass on any failure at all — including the wrong
    one.

<a id="decision-437"></a>

437. **Retain settled spikes as evidence outside the production workspace.**
    `spikes/yaml-span`, `spikes/pg-driver` and `spikes/pg-measurements` stay in
    the tree together (#302). The ADRs preserve the conclusions, but the
    experiments also preserve the inputs, method and original observations
    needed to challenge or reproduce them. Recovering those pieces from old
    commits is possible; keeping the small evidence directories beside their
    live ADR links makes that audit direct.

    Retention does not promote the spikes to product code or CI gates. The
    root workspace explicitly excludes both Rust experiments; `pg-driver`
    keeps its independent workspace and `pg-measurements` is not a Cargo
    package. Their historical dependencies are not added to the production
    workspace. Current behavior is verified by the production crates' tests
    and live suites. Re-running old measurements is a deliberate investigation,
    with changed observations and versions recorded rather than silently
    replacing the evidence. This supersedes the deletion promises in the
    spike manifests and ADR-0001/ADR-0014; `spikes/README.md` states the common
    policy for all three.

<a id="decision-501"></a>

501. **CI is triggered by the pull request again; the gate is a check run, not
    a commit status.** This supersedes 206, whose every premise was a property
    of the private repository. That entry made CI a hand-started
    `workflow_dispatch` workflow because "running the full matrix on each
    [commit] spent the private repository's minutes on states nobody would
    merge", and made its `gate` job report a **commit status** because a
    `workflow_dispatch` check suite is associated with no pull request. Since
    the move to the `pongbiphang` organisation the repository is public,
    standard runners bill nothing, and the trigger that forced the workaround
    is gone. `ci.yml` now runs on `pull_request`, on `push` to `master`, on
    `merge_group`, and still on `workflow_dispatch` for running the matrix on a
    branch that has no pull request; `gate` is an ordinary job named `ci-gate`,
    and its check run reaches the pull request the ordinary way.

    **Dispatch cannot retry a pull request's CI**, and saying it could was the
    first error this entry's own pull request made. `gh workflow run` raises a
    `workflow_dispatch` event, and 206's finding applies to it unchanged: the
    suite belongs to no pull request, so the run goes green in the Actions tab
    while the required check stays unsatisfied. `gh run rerun <run-id>` is the
    retry, because it is another attempt at the *same* run and keeps its event
    and its association. Measured on this pull request rather than assumed:
    after `gh run rerun`, run 35114661123 reported `event=pull_request`,
    `attempt=2`, and the pull request's own checks list showed it.

    Measured against fifteen comparable projects rather than chosen: every one
    of rust-analyzer, cargo, diesel, bevy, rust, clap, tokio, sqlx, ripgrep,
    atlas, deno, uv, polars, sea-orm and paradedb triggers on `pull_request`
    together with `push` to the default branch. None is dispatch-only.

    **One required check rather than seven job names, and it is not a style
    choice.** A ruleset lives outside the repository: it has no history, no
    review, and nothing ties it to a job rename. Requiring the job names makes
    a rename close the gate forever and a new job open it silently. More
    decisively, GitHub counts a **skipped** required check as a passing one, so
    requiring job names directly cannot survive any future conditional job. The
    aggregating job can, because it inspects `needs.*.result` itself and treats
    `skipped` as the failure it is. The same reasoning is visible in
    rust-analyzer's `conclusion` job and clap's `ci` job, both of which carry
    the warning in a comment. The cost is that the `needs` list must name every
    job; the gate's comment says so, and a check that asserts it is issue #637.

    **The gate runs on `always()`, and the first version of this got that
    wrong too.** It carried `if: ${{ !cancelled() }}` over from the
    commit-status design without re-deriving it. Cancel the run and
    `!cancelled()` skips the gate; a skipped required check passes; the merge
    box opens over a matrix that never ran. The commit-status version had no
    such hole, because it wrote nothing on cancellation and an absent required
    status blocks. The guard's own reason belonged to that version as well: a
    status is addressed to a SHA, so a cancelled run writing `failure` late
    could overwrite the run that superseded it — whereas check runs never
    overwrite one another, each belonging to its own run. The race was gone and
    the guard against it was still there, which is the shape AGENTS.md calls a
    filter nobody re-reads. `always()` buys the opposite error: a cancelled run
    reports a failing gate, which a re-run clears. Wrongly shut is recoverable;
    wrongly open is not.

    Measured on the pull request that made the change, not argued: run
    35117078034 on the commit that introduced `always()` was cancelled by
    `cancel-in-progress` when the next commit was pushed, and the gate reported

        run conclusion = cancelled
          ci-gate: failure
        GET /commits/<sha>/check-runs -> ci-gate status=completed conclusion=failure

    A real cancellation produced a real `ci-gate` check run, and it is
    `failure`. Under `!cancelled()` that check run would not have existed as a
    conclusion at all — the job would have been skipped, and a skipped required
    check passes.

    **`paths` and `paths-ignore` stay off the trigger.** A required check that
    never reports leaves a pull request blocked with nothing that can clear it —
    the same class of stall 206 records, reached from the other side. Skipping
    work for documentation-only changes is therefore not attempted here; the
    projects above that do it either keep those checks unrequired or filter at
    the job level behind exactly such an aggregator.

    What does not change: the `ci-before-merge` ruleset still requires the one
    `ci-gate` context, so this is a workflow change and not a ruleset change,
    and the fan-in of every job onto `quick` stays. That fan-in was justified
    by the minutes and is kept for fail-fast alone — nothing expensive should
    start for a commit that does not compile.

    The strict up-to-date policy 206 relies on is left in place here. It
    serialises merges when several pull requests are in flight, which is the
    subject of issue #636: a merge queue is the automated form of the same
    guarantee, and 206 rejected one only because "merge queues need an
    organisation-owned or public repository and this one is neither". It is now
    both.

<a id="decision-502"></a>

502. **A merge queue on `master`, and the strict up-to-date policy off.** With
    several pull requests in flight the strict policy serialised every merge:
    merging one left the rest `BEHIND`, each had to rebase and re-run the full
    matrix, and whoever merged next invalidated the others again. That cost is
    inherent to the policy rather than to how long CI takes, so making CI
    faster could not have removed it.

    The queue is the automated form of the same guarantee, not a weaker one.
    GitHub states the relationship plainly: it "provides the same benefits as
    the **Require branches to be up to date before merging** branch
    protection, but does not require a pull request author to update their
    pull request branch". The property 206 wanted — that the tree CI ran on is
    the tree the merge commit holds — is what the queue enforces, by building
    `master` plus everything queued ahead plus this pull request and running
    `ci.yml` on the `merge_group` event against exactly that.

    206 rejected a queue for a reason that expired: "merge queues need an
    organisation-owned or public repository and this one is neither". Since the
    move to `pongbiphang` it is both. 501 added the `merge_group` trigger so
    that turning the queue on would be a ruleset change alone; a queue whose
    required checks do not run on the merge group never advances.

    **Strict is turned off, and the two are not mutually exclusive.** GitHub
    accepts both at once. Leaving strict on would nevertheless have made the
    queue pointless: the author would still have to update the branch before it
    could be queued, which is the exact work the queue exists to remove. So
    this is a deliberate pairing rather than a constraint.

    **What it costs, stated rather than discovered later.** A pull request must
    be green on its *own* head before it can be queued, so a merge costs **two
    pre-merge runs** of `ci.yml` — one on the pull request, one on the merge
    group — and 501's `push` trigger adds a third on `master` afterwards, which
    gates nothing. That is the cheap half of the trade: what disappears is not a
    run but the *repetition* of runs caused by somebody else merging first,
    which had no bound. A conflict is still the author's to resolve; the queue
    ejects a pull request it cannot merge rather than guessing.

    **An ejection is read, not re-rolled.** A merge-group failure is not
    automatically an interaction with what merged ahead: this repository's CI
    has a documented resource-shaped engine startup crash, and issue #638 was
    two genuinely flaky tests. Nor is it automatically a flake — that reading is
    how a real interaction merges on the second attempt. The rule is therefore
    procedural rather than a verdict: read the failing job, name which it was,
    and only then fix or re-queue. The `push` run on `master` afterwards is read
    the same way and for a stronger reason: the merge group passed that exact
    tree minutes earlier, so a red one is a flake until the failing job says
    otherwise.

    **An open stacked pull request needs a verified base change after its
    upstream merge.** First apply DEC-1475.1's closure disposition; the following
    retargeting and queue checks concern open dependents after that disposition.
    A PR still based on a merged feature branch does not enter the `master`
    queue. DEC-1228.1 replaces the assumption that deleting that branch reliably
    retargets every dependent: the primary agent explicitly changes and verifies
    open dependent bases before deleting the merged remote head, then
    verifies them again, including DEC-1458.1's operation-window/all-state check
    for newly discovered dependents. Deletion remains a separate step after the
    merge
    actually lands. With a queue required, `gh pr merge --delete-branch` still
    errors instead of enqueueing, because early head deletion can close the PR
    and remove it from the queue.

    Measured against the field rather than chosen. Of the fifteen projects
    surveyed for 501, the four running a merge queue — rust-analyzer, cargo,
    diesel, bevy — are precisely the ones with many concurrent pull requests
    and long CI, and rust-lang/rust ran bors, the same idea, for years before
    GitHub shipped one. The projects without one (atlas, tokio, sqlx, ripgrep,
    clap) keep the strict policy and pay the serialisation. This repository has
    the first shape, not the second.

    Settings: `merge_method: MERGE`, because the merge commit is what this
    repository keeps (AGENTS.md). `grouping_strategy: ALLGREEN`, so every pull
    request's own merge commit must pass, not only the head of the group —
    the weaker setting would let a pull request merge on somebody else's green.
    `max_entries_to_build: 5`, which is what makes the validation parallel and
    therefore what actually removes the serialisation; `max_entries_to_merge: 5`
    to match it, since a group cannot merge more than it built;
    `min_entries_to_merge: 1` with no wait, so a ready entry merges instead of
    waiting to be batched. `check_response_timeout_minutes: 60`, because the
    engine-backed jobs take tens of minutes and a timeout shorter than the
    matrix ejects healthy entries for not having answered yet. These values are
    recorded here because the ruleset lives outside the repository: this entry
    is the only reproducible record of them.

    **The ruleset is not sufficient on its own: `allow_auto_merge` has to be
    enabled on the repository too.** Adding a pull request to the queue goes
    through the auto-merge API, so with the ruleset in place and that repository
    setting still off, enqueueing fails outright — measured here as `gh pr merge
    --merge` answering `Auto merge is not allowed for this repository
    (enablePullRequestAutoMerge)`. The queue is therefore two switches rather
    than one, and the second is easy to miss because the ruleset reads as
    complete without it.

    The rest of the ruleset is unchanged and worth naming, because one of its
    values is routinely misread: alongside the single required context
    `ci-gate`, it sets `required_approving_review_count: 0` and
    `required_review_thread_resolution: true`. A pull request that is `BLOCKED`
    with green CI is therefore never waiting for an approval — there is none to
    wait for. It is waiting for an unresolved review thread, and looking for a
    reviewer instead has cost time here more than once.

<a id="dec-671-1"></a>

**DEC-671.1. The record is split by topic, and a new entry is named after its
issue rather than given the next number.** While the record was one file, every
branch that added an entry appended at the same end of it, so any two such
branches conflicted by construction; and because the number each took was "the
next one", resolving the conflict meant renumbering the entry and every
citation of it. #640's entry went 499 → 501 → … → 509 in one session. A conflicted
pull request also gets no merge ref, so its CI does not fail but never starts.

Splitting the file alone would have made this worse, not better. Two branches
taking the same next number in two topic files merge with no textual conflict,
and the duplicate lands unseen. So the split and the naming rule are one
change: `DEC-<issue>.<k>` uses a number GitHub has already allocated to exactly
one branch, and the identifier is final from the moment it is written. The
existing 539 entries kept their numbers, because about 1,600 citations name
them, and that sequence is closed.

`scripts/check-decisions.py` enforces what the naming makes likely but cannot
make certain: that no identifier is claimed twice, that no entry takes a new
number in the closed sequence, and that every `DECISIONS <n>` and
`DEC-<issue>.<k>` citation resolves. The issue suggested asserting that numbers
are contiguous. That no longer fits: issue-numbered identifiers have gaps by
design, and the closed sequence already has four (523–526, numbers branches
reserved and abandoned, which ADR-0015 and ADR-0017 still mention).

Two branches that add entries to the same topic file still conflict, at its
end. That conflict is resolved by keeping both, with no renumbering. A
`merge=union` attribute would resolve it automatically, but it would also keep
both sides of two concurrent edits to one existing entry as a silently spliced
paragraph. That is the silent failure this change exists to remove, so the
attribute is not set.

<a id="dec-1017-1"></a>

**DEC-1017.1. A pull request's CI runs once, when the head it will merge has
qualified in review, not on every push.** Every push to a pull request used to
run the whole matrix, and a review round pushes several times: every run but
the one on the qualifying head was discarded, and the matrix only grows. The
merge group runs the matrix again on the exact tree that merges, so the
per-push runs decided nothing the merge group does not decide again.

Dropping the `pull_request` trigger was not an option. The merge queue admits a
pull request only once `ci-gate` is green on its own head, and a required check
that never reports blocks it with nothing that can clear it. Nor was a
`pull_request` run that skips the matrix and passes the gate: that reopens the
hole DECISIONS 206 closed, a green `ci-gate` for a matrix that did not run. A
label that starts the run was the other candidate; it leaves the label on the
pull request, where the next push, cancelling nothing it can see, reads as
already approved.

So every push still starts a run, and its first job, `approval`, names the
`ci-approval` environment, whose required reviewer must approve before any job
starts. An unapproved run is pending, so `ci-gate` is pending and the merge box
shut; a rejected one fails `approval`, which skips everything after it and
fails the gate, which treats `skipped` as failure. A newer push cancels the
waiting run through the pull-request concurrency group. The merge group,
`master` and dispatched runs name no environment and start by themselves, so
the queue's own run needs no one.

The cost is where a failure surfaces. Windows, the MSRV build, the resolver
fixtures and the dev rehearsal are not in the local checks, so a failure there
now appears on the approved run rather than on the push that caused it, after
review has qualified the head. That run is a single run on a head that is about
to be queued, which is where a failure is cheapest to act on; the local checks
remain the per-push gate.

<a id="dec-958-1"></a>

**DEC-958.1. The dedicated-server fixture starts SQL Server once more after a
startup core dump, and only then.** Retrying a flaky fixture usually hides the
failure it should expose. The shape here is narrow enough to tell apart. In
every merge-group failure of the `resolver (mssql)` job read for #958, five of
five, the target server core-dumped about two seconds after `docker start`.
No test had connected by then, so no code under test could have caused it.
The fixture also spent three minutes polling an engine that had already
exited, and the 80-line log tail its reporter kept was all dump-collector
noise.

The retry needs every one of these conditions:
- the engine is SQL Server;
- the container has exited;
- its log names a `core.sqlservr` dump.

It happens once, and a second crash fails the run. An engine that is still
running, an exit with no dump, and every PostgreSQL failure fail as before.
Each crash is reported before the container is removed, so the retry leaves
the first occurrence on record. The reporter keeps 300 lines, which is long
enough to reach past the dump report to what the engine printed first.

The cause is still unproven, as docs/PITFALLS.md records for the `live` job.
This makes the crash cost one start instead of a queue ejection, and makes its
next occurrence readable. It is not a fix for the crash itself.

Pinned by `scripts/live_resolver_server_test.py`, which runs in the `lint`
job.

<a id="dec-2875-1"></a>

**DEC-2875.1. The live-suite SQL Server fixtures start once or twice more after a
startup core dump, and only there.** This extends the rule of
[DEC-958.1](#dec-958-1) from the dedicated-server fixture to the primary and
Express containers `scripts/live-tests.sh` starts. Five times in two days a
shard's server dumped core at or just after start-up (twice on one machine and
three times on another), and each one emptied that shard's receipts
(`shard is empty for the whole suite`) and failed a gate for a reason no code
under test could have caused. One of them came five seconds after the fixture
had answered its readiness probe, so readiness is not proof of survival.

A fixture this run started is held for a survival window after it is ready
(15 s, `PBPS_TEST_MSSQL_SURVIVAL_SECONDS`). The retry needs the same conditions
as DEC-958.1: the container has exited and its log names a `core.sqlservr`
dump. Then the crash is printed with the container's log, the container is
removed with its volumes and a fresh one is started, at most twice, so three
starts in all. These fail as before: any other exit, a log that cannot be read,
a third crash (the stopped container stays, and the fixture admission refuses it
with its usual message), a fixture that was already there (its owner decides)
and everything on PostgreSQL. A poll for readiness stops at once when the
daemon says the container is not running, instead of waiting two minutes for an
engine that has exited. Nothing is retried after the tests have started.

The cause is still unproven (DEC-958.1). This turns a crash that costs a whole
gate into one that costs one start, and leaves the first occurrence on record.
It does not cover the scratch server `scripts/resolver-mssql-fixtures.sh`
starts, the CI service containers or an in-test start; each keeps its own rule.

Pinned by `scripts/live_test_runners_test.py` (`SqlServerStartRetry`, with a
stand-in `docker` in place of the engine) and `scripts/check_live_fixture_test.py`
(`Survival`), which run in the `lint` job.

<a id="dec-1208-1"></a>

**DEC-1208.1. CPU-heavy engine fixtures use an optimized test profile with all
test assertions retained.** The ordinary quick suite keeps Cargo's unoptimized
`test` profile. PostgreSQL's private capture regressions and the resolver
fixtures use `live-test`, inheriting `test` with `opt-level = 1`,
`debug-assertions = true` and `overflow-checks = true`. A release build would
remove checks that these fixtures must still exercise; removing catalog
observations or executable-content hashes would remove the facts they prove.
Local and CI runners select the same profile, and native fixtures discover
the resulting binary from Cargo artifacts rather than guessing its directory.

The measured tradeoff is additional compilation for less repeated CPU work,
not fewer test cases or weaker qualification. The representative timings and
reproduction commands are in [CI performance](../CI-PERFORMANCE.md). Engine
versions, test filters, serialization, fixture ownership and both merge gates
remain as before.

<a id="dec-1130-1"></a>

**DEC-1130.1. Ignored tests have checked execution owners discovered from compiled
artifacts.** A source attribute is not evidence that a CI runner selects the
case, and a library-wide `--ignored` would execute private PID-1/root helpers
without their parents. The execution inventory uses Cargo artifacts and libtest
listings for names, targets and platform conditions, then checks the maintained
CI selectors and scoped fixture invocation witnesses. Nested helpers name their
compiled parent and its fixture path. Linux and Windows check the cases they
compile; conditionally ignored cases can be owned by ordinary tests on another
platform when that relationship is explicit. The inventory establishes a
scheduling contract, not dynamic branch coverage or permission to weaken the
fixture's execution assertions. See [test execution](../TEST-EXECUTION.md).

<a id="dec-1370-1"></a>

**DEC-1370.1. Every job waits for compilation only, and each engine suite is
spread over as many runners as it takes to stay level with the rest of the
run.** A run took about 45 minutes. Two thirds of that was one job, `live-pg`,
running suites that must be serial against one server: `flow_pg` for 20
minutes and the private `pbps-pg` regressions for 13. No other job ran half as
long (runs 36841115280, 36830024040, 36817575465). Compilation took one to
three minutes per job and the cache hit in full, so build tuning had little
to offer.

The obvious alternatives each weaken something. Running those suites with
more threads against one server reintroduces the races they were made serial
for (#437). A sampled or nightly subset would drop cases from the gate. A
`paths` filter is refused for the reason DECISIONS 501 gives. So the
suites keep their exact commands, filters and serial schedules, and are cut
across runners instead. Each variant runs a share against its own pinned pair
of servers, and the shares are a filter and its exact `--skip` complement. A
new case lands in one of them whatever it is called. `resolver` is cut the
same way, at the point where each engine's sequence of fixture scripts
halves. Each script already owns and removes its own containers and scratch
root, so none depended on one before it, and each half builds the test binary
for itself.

`scripts/ignored_test_inventory.py` already proved that every ignored case had
an owner whose CI command selects it. Its matrix reading now covers any axis
and conjunctions of equalities. Without `include` or `exclude` every
combination runs, so that reading is exact. A split that leaves a case in no
variant therefore fails `quick`, rather than merging with that case silently
unrun.

The fan-in DECISIONS 501 kept "for fail-fast alone — nothing expensive should
start for a commit that does not compile" stays, but it waits only for that.
Fmt and clippy over `--all-targets` moved to `lint`, which every other job
`needs`. The workspace tests stay in `quick`, which now runs beside the
engine jobs. A unit-test failure no longer skips the engine jobs; they report
their own results beside it, and `ci-gate` still requires every job.

The price is runners: about fifteen jobs at once instead of nine. The
organisation's concurrency limit can queue a few of them when two runs
overlap. Standard runners bill nothing on a public repository.

<a id="dec-1383-1"></a>

**DEC-1383.1. An active With path and its suppressed continuation use separate
binding states.** Merging skipped writes into every active read refused an
ordinary safe shadow, but deleting suppression handling lost reflective aliases
when an exception skipped that shadow. The running path therefore applies
writes in order; snapshots of possible skipped prefixes join only at the exit.
Class observers share module-state capture with their enclosing managers.
Explicit following writes replace the joined state. A directly raised exception
ends that body's statement scan; unknown exceptions retain conservative prefixes.

Superseded for the current Python inventory checker by DEC-1413.1. The
historical evaluator behavior below is retained as provenance.

A successful shadow does not prove an intervening opaque callback harmless.
Narrow native-call and inert-manager facts distinguish the required safe
controls from unproved execution after a reflective alias was erased. Opaque
execution permanently removes that native proof and keeps selector evidence
conservative. The proof is intentionally limited to literal/native arguments,
empty fresh-object callables and trivial async-manager methods, without importing
or executing source. It is not a general Python evaluator or a new witness
adapter. Context-result targets, general manager effects, compound expression
provenance and direct-spelling SelectorEffects precision remain separate issues.
Acceptance requires actual Python plus complete ownership for synchronous
cases, explicitly component-scoped legal async evidence, and independent
counterfactual failures for active transfer, suppression joining and opaque-effect
refusal. See [test execution](../TEST-EXECUTION.md).

<a id="dec-1389-1"></a>

**DEC-1389.1. Namespace continuations carry their scope owner.** An enclosing
manager's retained module bindings cannot describe an erased class-local alias.
Each continuation therefore captures and compares state through its owning
observer; an inherited class adds its own local capture and copies the stack.
Enclosing captures still observe their own state and the shared module, while
class-local state never becomes an enclosing lookup scope. This also prevents a
finished class's captures from refusing an unrelated later enclosing call.
Suppressed exits retain the prefix join from DEC-1383.1.

Superseded for the current Python inventory checker by DEC-1413.1. The
historical evaluator behavior below is retained as provenance.

Treating every class helper as opaque would lose the issue's measured safe
controls. Two bounded AST facts preserve them: a plain zero-argument function
consisting only of `return None`, and a single native class-frame assignment
through `sys._getframe(1).f_locals` under a literal string key. The latter resolves
sys and its reflective builtin or builtins-module RHS from module bindings at
call time, then records the proven local write. A subsequent real shadow may
replace it. Decorators, defaults, annotations, extra statements, nonlocal target
semantics, custom class namespaces, modified frame access and unproved RHS effects
cannot use this proof. A zero-argument lambda returning a fresh empty dictionary
is a proven following shadow; it does not erase exposure from an opaque helper.
This is neither fixture execution nor general source-helper interpretation.

Acceptance requires actual Python and complete ownership validation for class
restoration, nested classes and managers, deleted-local fallback, enclosing-class
effects, shared module suppression and real following shadows, with both selector
orders. Legal async execution qualifies only the separately replayed visitor
component. Independently removing class capture, stack isolation, opaque-effect
refusal, suppressed-prefix joining and the two bounded helper proofs must break
their corresponding properties before the exact source is restored. General
helper effects, context-result targets and direct reflective-spelling precision
remain separate issues. See [test execution](../TEST-EXECUTION.md).

<a id="dec-1299-1"></a>

**DEC-1299.1. Unpacking assignments retain corresponding namespace aliases.**
A tuple or list target does not make its reflective RHS harmless. Assignment-only
immutable snapshots preserve the values of supported literal elements before any
target writes; chained assignments reuse that snapshot and nested/starred targets
bind in Python's left-to-right order. A following proven native binding replaces
the alias, while merely retaining an unused reflective value does not expose the
module namespace.

Superseded for the current Python inventory checker by DEC-1413.1. The
historical evaluator behavior below is retained as provenance.

Unknown shape or iteration, unsupported scalar results, arity failures and
unproved attribute/subscript target protocols cannot establish execution ownership.
They retain conservative exposure instead of empty alias facts. A starred
remainder is a list, not its contained native callable or module, so contained
native facts never grant its calls a native exemption. Recursive unknown elements
also remain unknown when captured by a starred name.

The snapshots are private to one assignment; this does not cache mutable container
structure, execute fixture code or duplicate the general NamedExpr/IfExp/BoolOp
provenance work. Loop targets, context-result targets, class exports and selector
literal extraction retain their separate boundaries. Acceptance requires actual
Python plus complete ownership for callable/module aliases, nested/starred targets,
RHS and target ordering, unused/shadow controls, unknown shapes, suppressed arity
failures and opaque target escapes. Independent counterfactuals pin transfer,
snapshot reuse, target order, nested/starred precision and fail-closed unknown
handling; native-container exemption evidence is explicitly component-scoped.
See [test execution](../TEST-EXECUTION.md).

<a id="dec-1300-1"></a>

**DEC-1300.1. Conditional deletion retains an explicit namespace fallback.**
A skipped deletion keeps its existing shadow; a completed deletion removes that
scope's entry. The latter is absence, not an empty non-reflective value. The
namespace audit joins those states and carries absence as a distinct marker so
later reads use the live module binding or builtin fallback. Copying the fallback
value at deletion time is insufficient: an executed nested class can replace
the module binding before the deleted local is read. A further conditional write
keeps that possibility, while a guaranteed following shadow replaces it.

Superseded for the current Python inventory checker by DEC-1413.1. The
historical evaluator behavior below is retained as provenance.

Class-local deletion uses the class namespace; an explicit class global uses the
module namespace. A readable fallback does not make an absent local deletable.
Known missing targets refuse execution-owner evidence rather than treating their
NameError as a successful deletion. Definite deletion remains a removal, and
merely retaining an unused reflective fallback does not expose the namespace.

The same lookup resolves captured continuation states against their captured
module dictionaries. An opaque callback cannot hide a reflective fallback that
was possible before a following native shadow. This preserves the existing
scope-owned continuation proof without executing helper bodies or fixture code.
Acceptance uses actual Python and complete ownership for module builtin lookup,
class-local/module/global lookup, taken and skipped branches, nested control,
live module updates, subsequent conditional/guaranteed shadows, opaque callback
restoration and missing-target failures. Independent counterfactuals remove the
deletion join, absence lifetime, conditional preservation, scope destination,
continuation lookup and missing-target refusal. General control-flow truth,
compound results, protocol dispatch and unpacking completion retain their
separate issues. See [test execution](../TEST-EXECUTION.md).


<a id="dec-1413-1"></a>

**DEC-1413.1. Python fixture owners share a literal grammar and a syntactic
form, rather than a namespace evaluator.** Extending alias, class protocol,
continuation and cached-value proofs made each new Python feature another
proof obligation. The checker now reads literal selector dependencies and
checks spelling, binding and use contexts. It never executes an owner. This
supersedes DEC-1299.1, DEC-1383.1, DEC-1389.1 and DEC-1300.1 for active checker
behavior; their measurements and historical descriptions remain recorded.

The same grammar supports list/tuple/string data, addition and one synchronous
unfiltered literal-data comprehension. Every protected name has one plain
module assignment and no other binding. A mutable list may be read only in a
direct iteration position, including qualified, from-import and class-pattern
keyword attribute references, preventing mutable aliases without following
effects. String and immutable tuple reads remain ordinary. Source-wide AST
restrictions refuse reflective spellings, reflection-module imports (including
gc), syntactically qualified sys module/frame access, wildcard imports and any
__name__ binding. Identifier reference fields in imports and class patterns
are checked too; ordinary strings are data. Imports, arguments, definitions,
exception/match targets and type parameters are binding fields too. These are
syntactic rules, including in uncalled or annotation scopes; they do not pretend
to reproduce each scope's execution semantics. Unrelated Python expressions
are not evaluated or banned.

Data/call selector owners end with a canonical __main__ guard calling the unique
undecorated module main, directly or through raise SystemExit(main()). Existing
named-function witnesses check helper invocation routes; main need not read
the selector. Witness-only module runners retain their direct execution form.
Neither launch nor server receives a per-file profile or a pinned helper
skeleton. Statement boundaries remain in Python witness tokens, while supported
partial, continued, multiline and nested call fragments keep their meaning.

This is a maintenance lint, not a hostile-code sandbox. ctypes and repository
helper imports remain trusted source boundaries; deliberate indirect writes or
changes to those helpers require maintainer review, not a growing interpreter
inside the checker. Issue #1100 records the analogous distinction for deliberate
UI guardrail evasion; it does not supply a pre-existing policy for this checker.
This decision establishes the checker boundary explicitly.

Retired regressions keep their exact sources, actual-Python controls and named
construct/line dispositions. Safe cases within the form are accepted; safe
cases outside it are refused by the rule they actually violate. Operator
permissiveness cannot make a prohibited import acceptable. Permanent operational
rule-removal tests must admit a complete owner after disabling only their rule;
a second guard's refusal is not evidence. Unsupported literal nodes never use
an execution or evaluator fallback. See [test execution](../TEST-EXECUTION.md).


<a id="dec-1428-1"></a>

**DEC-1428.1. Historical Python programs carry explicit syntax windows and
earn execution receipts on every supported interpreter.** The fixture checker
supports Python 3.11+, but historical inputs include type-alias statements
introduced in 3.12 and named expressions in annotations rejected in 3.14.
Changing those sources to fit one interpreter would lose their provenance;
skipping them would turn missing evidence into successful coverage.

Optional corpus metadata supplies an inclusive minimum, an exclusive upper
boundary and a nonempty reason. Untagged rows keep the documented minimum.
Malformed, empty or contradictory ranges fail. Independent case-to-boundary
assertions prevent a broader qualification from hiding ordinary programs.
The shared harness still invokes the actual interpreter and complete owner for
every row. Eligible programs retain their original runtime and owner oracles.
Ineligible programs must fail with SyntaxError; below a syntax minimum the
owner must refuse parsing. Python 3.14 still parses the annotation AST before
rejecting compilation, so those rows retain their original owner diagnostic.

Only completed runtime and owner checks earn receipts. Independent eligibility
and full-row coverage assertions catch dropped tasks and broad skips. Actual
3.11, 3.12 and 3.14 runs qualify the boundaries; removing each boundary restores
the corresponding regression, while skipping eligible tagged rows fails the
ledger. Existing source-form rule-removal controls remain required. This does
not expand DEC-1413.1 into an effect interpreter or prove the separate module
annotation behavior in #1262. See [test execution](../TEST-EXECUTION.md).


<a id="dec-1228-1"></a>

**DEC-1228.1. Explicitly retarget and verify dependent PRs before deleting an
actually merged parent branch, then verify them again.** The automatic
retargeting assumption in Decision 502 made remote deletion the action that
would establish the downstream base. An observed failure made that ordering
unsafe: deleting #1216's merged head closed #1226 with its old base intact.

[GitHub's branch documentation](https://docs.github.com/en/pull-requests/how-tos/commit-changes/managing-branches-within-your-repository)
describes automatic retargeting after merged-head deletion. The retained
[#1216](https://github.com/pongbiphang/pbps/pull/1216) and
[#1226](https://github.com/pongbiphang/pbps/pull/1226) events instead show
`base_ref_deleted` and `closed` at 2026-09-27T23:37:04Z (31952476780 and
31952477016), followed by parent restoration, reopening and an explicit base
change. The dependent head remained `ed622e0bd1bd6a88b7278333c0ce24050fc85fd2`.
Reopening started [another CI run](https://github.com/pongbiphang/pbps/actions/runs/36359397387)
after [the qualified run](https://github.com/pongbiphang/pbps/actions/runs/36356526170).
These events do not establish a cause or equate every deletion mechanism.

At every dependent read, first apply DEC-1475.1's closure disposition before
retargeting or requiring OPEN state. The retarget/OPEN checks below concern
open dependents after that disposition; preserve qualifying closed dependents
and still complete their final provenance/content audit.

The primary agent first verifies the parent actually merged and begins
DEC-1458.1's window before enumeration, then reads every page of open PRs based
on its head branch. For each dependent, record the head
and expected surviving patch before changing its base to the merged parent's
base, while the parent branch still exists. For an ordinary stack, verify the
merged parent head is an ancestor of the dependent head and use their diff to
identify the downstream work; otherwise inspect the commit provenance rather
than assume a subtraction. After retargeting, compare the complete PR diff to
that expected patch, checking content as well as file names. OPEN state, the
intended base and the unchanged head are separate required checks. Unexpected
parent changes or missing downstream changes are failures, even with the right
base name. Refresh the enumeration immediately before deletion and apply the
same checks to new dependents. A failed or incomplete read cannot authorize
deletion; a successfully verified empty set needs no base changes.

Only then delete the owned remote head. Re-read the recorded PRs by ID and
complete DEC-1458.1's all-state operation-window check afterwards, so a recorded
or late-created closed dependent cannot vanish from the check.
On failure, stop cleanup and report the observed state. The historical recovery
was to restore the exact owned parent ref, reopen the dependent, explicitly
retarget it and verify its state, head and remaining diff before retrying
deletion; a changed or foreign ref must not be overwritten. Remove the local
branch and worktree after successful verification.

This procedure changes bases without rewriting reviewed heads. It does not
waive review or CI gates: refresh current evidence after the base change and
require the existing gates before enqueueing each dependent. A conflict or
confirmed merge-group interaction still follows Decision 502's rebase path;
ordinary cleanup and movement of `master` do not. Validation uses the retained
failure/recovery sequence and a real successfully enumerated empty-dependent
closeout, not throwaway production PRs.

<a id="dec-1262-1"></a>

**DEC-1262.1. Module-annotation controls separate versioned execution from
unconditional owner refusal.** Python 3.14 defers annotation evaluation
([Python's porting guidance](https://docs.python.org/3.14/whatsnew/3.14.html#pep-649-and-pep-749-deferred-evaluation-of-annotations)).
The original `annotation: TESTS; __annotations__["annotation"].clear()`
program clears the selector on earlier versions, but bare-name access raises
NameError on 3.14+. Retain that exact source with its explicit versioned runtime
oracle; an execution error must never count as successful selector mutation.
Accessing the running module object's `__annotations__` attribute forces
evaluation and retains actual mutation evidence on both 3.12 and 3.14.

Both complete owner sources must be refused on every interpreter at the
annotation's protected list read, independently of their runtime outcome.
Disabling only the `list_reads` rule admits each owner, pinning the shared
closed-form restriction without reviving an annotation effect interpreter.
The portable mutation control is unconditional; the compatibility branch
applies only to the original bare-name runtime oracle. These actual-Python
controls resolve the execution question left separate by DEC-1428.1 and retain
DEC-1413.1's maintenance-lint boundary. See [test execution](../TEST-EXECUTION.md).

<a id="dec-1458-1"></a>

**DEC-1458.1. A closeout window includes newly closed dependents, rather than
only the PRs still open after deletion.** DEC-1228.1's recorded-ID checks catch
closure of a known dependent. A dependent created after the final enumeration
has no recorded ID, so an open-only post-delete scan can silently miss its
closure. [GitHub's PR listing API](https://docs.github.com/en/rest/pulls/pulls#list-pull-requests)
supports `state=all`; complete that repository-wide scan after deletion.

Before the first enumeration, record the operation window and the owned parent
ref, reviewed head and merged base. Complete an initial `state=all` scan and
retain the identities, states, bases, heads and closure times of already closed
parent dependents. Retain the deletion request and confirmation times; confirmed
deletion ends the window. Use inclusive timestamp boundaries and require
evidence before treating a PR as outside the window. Re-read all recorded dependents by ID and inspect
PRs created in the window. Current base names do not prove prior association:
inspect base-ref history when needed, and stop if that evidence cannot decide.
Subject to DEC-1475.1's independent deliberate closure exemption, every newly
discovered parent-dependent PR is failed closeout, including one now closed or
already retargeted. Record its observed state, base, head and
remaining diff, and inspect commit provenance to establish expected surviving
work; no earlier head or patch is fabricated. Recorded dependents must retain
their expected OPEN/base/head/content checks unless DEC-1475.1 establishes an
independent deliberate closure. That exemption also applies to closures before
the window.

Any failed, incomplete or ambiguous read stops local cleanup. Restore only the
exact recorded owned parent head using an atomic missing-ref lease; a recreated
changed or foreign ref is not overwritten. Reopen and explicitly retarget
affected dependents only as authorized by DEC-1475.1's closure-provenance rule,
verify their state/head/base/expected content, and repeat
the closeout before retrying deletion. Existing review and associated current-
head CI gates remain required. A verified empty-dependent case needs no base
changes but still requires the pre-delete and all-state post-delete reads.

Validation retains #1216/#1226's actual closure/restoration/reopen/retarget
events and unchanged surviving patch. They establish closure and recovery, not
an observed late creation. Bounded negative controls cover late-created closure,
older intentional closure, changed head/base, missing content, incomplete reads
and pagination, and changed or foreign restoration refs. Removing the all-state
selection must hide the late-closed control; removing the window distinction
must turn the older-closed control into a false alarm. #1463's real closeout
supplies the successfully enumerated empty-dependent all-state control, without
creating a throwaway production PR.


<a id="dec-1457-1"></a>

**DEC-1457.1. Request fresh retargeted CI with a PR label event; exclude
metadata edits at the trigger.** GitHub's default `pull_request` activity types
are `opened`, `synchronize` and `reopened`. Add `labeled` as an explicit,
head-preserving request for a new PR-associated run on the current base's
merge ref. After refreshing OPEN/base/head/remaining diff and existing review
evidence, the primary agent adds `ci-retest` to the owned PR. If it is already
present, remove only that label before adding it again. Removal is not a CI
activity type. Verify head/base around the event and select the newly created
associated run, including when the head has no passing required check. The
label grants no approval: the current reviewed head must qualify before its
`ci-approval` deployment is approved, and the full matrix must pass.

Every label addition uses the same route, including ordinary triage labels;
there is no label-name condition that can replace the required gate with a
skipped check. Label additions start an approval-held run and cancel older PR
runs through the existing concurrency group. Title/body edits and base edits
alone do not trigger this workflow. A base change that requires fresh evidence
therefore needs the explicit label action; unrelated description edits need
nothing and spend no matrix. The gate remains the literal `ci-gate`, requires
every job through `always()`, and treats failure, cancellation and unexpected
skips as failure. Master, merge groups and dispatch remain uncancelled and
need no approval environment.

The rejected alternative admitted `edited` and skipped/renamed the metadata
gate in a separate concurrency group. Real #1535 evidence disproved it: after
run 37293158064 passed the entire matrix on head
`fe2f7a4839c957929c664a6127b41097fe75527f`, a body-only edit created skipped
run 37298874061. The successful run and its `ci-gate` check remained, but the
PR changed from `clean` to `blocked`. Ordinary queue admission returned
`Required status check "ci-gate" is expected.` The metadata suite had a literal
expression as its skipped name. Preserving the run or seeing green required
checks through the check API did not establish merge-box admission. Excluding
`edited` prevents that replacement at event ingestion instead of trying to
hide it with conditions or supply a passing gate for tests that never ran.

A PR event SHA is not accepted as proof of the tested combined tree. The
historical edited run 37273424527 was associated with the right PR/head/base,
yet checkout `b66f67da589c5fc5ba2eb0ffcd5e7a755b61844d` had the former base
as its first parent. Approval bootstraps the immutable defining workflow
revision (`github.workflow_sha`), so reviewed heads predating a new selector
need no rebase to acquire it. Select the live `refs/pull/N/merge` only when
stable complete PR/ref snapshots and both commit parents match the event's
reviewed head and intended base ref. The event base SHA is an ancestry floor:
the selected base parent includes it and belongs to the intended branch.
GitHub can retain a stable earlier merge ref while the same base advances;
ancestry checks allow that valid movement without rebasing. Pin the selected
SHA as an approval output for every execution job. Missing, unreadable, changed
or ambiguous evidence fails the bounded selector. Non-PR events retain their
exact event SHA.

A transient failure reruns its PR-associated run with `gh run rerun`; dispatch
cannot supply the PR check (Decision 206). A rerun keeps the original event
head/base intent, so use a new label event for a newly retargeted base. Missing
retry evidence stops admission; it never permits close/reopen, rewriting the
head or bypassing required checks. Moving master alone needs no rebase or
new review (Decision 502); the merge group tests the exact integrated tree.

Permanent tests use GitHub's pinned expression parser and verify trigger
activity types as well as approval, cancellation, complete fan-in, bootstrap
and per-job checkout contracts. Actual owned-PR controls must prove that
metadata edits create no run both while CI is pending and after success, and
that the complete current-head run remains admissible after the latter edit.
Retain actual label/base/run/ref/parent evidence, including missing-check
recovery; no throwaway production PR is needed. See
[GitHub's pull-request events](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#pull_request),
[rerun identity](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs),
and [required check troubleshooting](https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/troubleshooting-required-status-checks).


<a id="dec-1473-1"></a>

**DEC-1473.1. Audit parent association over the fixed closeout window for every
observed PR identity, regardless of age.** DEC-1458.1 selects newly created PRs
for its history check. An older PR can acquire the parent base and lose it again
before the final read, leaving the same base, head and state at both endpoints.
Neither creation time nor snapshot equality proves that it was never dependent.
An update timestamp is not an association log, and unrelated metadata activity
is not evidence of dependency.

Use the union of identities from the initial and final complete `state=all`
scans and the explicitly recorded dependents. For each identity, retain readable,
complete base/state history with a known anchor and all transitions through its
post-delete read. Reconstruct association during the fixed window from before
the first enumeration through confirmed deletion. A base-change event's previous
and current ref both matter: moving away from the parent proves prior
association even when the final base is already `master`. Include events at
either timestamp boundary. When timestamp precision cannot order relevant
events relative to deletion, retain the ambiguity and stop cleanup. Do not
exclude a PR merely because its snapshots or `updated_at` match.

The audit is bounded by this identity set, fixed window and finite paginated
history reads, not a new background monitor or an executable cleanup service.
History may be limited to a trustworthy anchor before the window and all later
transitions through the final read; absent, hidden, truncated or inconsistent
evidence cannot establish an empty association history. Reconcile replayed
base/state with the observed endpoints. A disappeared identity, changed recorded
head, unavailable content or incomplete page stops cleanup under the existing
checks. No wait or repeated snapshot can substitute for missing history.

A newly established parent dependent fails closeout even if it is now closed or
already retargeted. Retain its observed state/base/head/diff without inventing
an earlier head or expected patch, then inspect commit provenance and apply
the existing recovery and verification rules, subject to DEC-1475.1's deliberate
independent closure exemption. Proven absence of parent association requires no
recovery even if an older PR reopens and closes again within the window. A
reopen or renewed association of an actual dependent instead requires fresh
checks under DEC-1475.1; PR age does not decide either case. This decision
extends association detection; DEC-1475.1 supplies closure provenance. Preserve
actual merge, recorded-ID reads, exact-owned-head atomic missing-ref restoration, refusal to overwrite a recreated foreign
ref, expected surviving content and associated current-head review/CI gates.

Read-only retained #1226 history supplies real closure, reopen and
`BaseRefChangedEvent` evidence naming both
`fix/issue-1130-ignored-test-ownership` and `master`, with complete pagination.
It demonstrates the available history fields, not an observed older-PR race.
Offline controls must separately qualify old PRs acquiring and losing parent
association, acquiring then closing, equal endpoint snapshots, unchanged older
intentional closure, unrelated activity, changed head or missing content,
incomplete/missing history and boundary ambiguity. Removing only this
association-history rule must restore the missed-dependency result. These are
policy qualifications; they do not claim an automated enforcement mechanism.


<a id="dec-1475-1"></a>

**DEC-1475.1. Parent association requires investigation, not permission to undo
an independent deliberate closure.** DEC-1458.1's blanket failure/reopen rule
can override a collaborator who intentionally closed a dependent during the
window but before the owned deletion request. DEC-1473.1 detects association
regardless of age; the closure disposition must also be independent of age.

First establish parent association with the bounded complete history audit.
Proven unrelated closure or reopen/close activity needs no recovery, including
an older PR with equal final snapshots. Missing association history remains
unknown, not unrelated. Every dependent read in the ordered procedure applies
this disposition before retargeting, requiring OPEN state or classifying closure
as failure, including a closure between successful verification and deletion.
Before a deletion request exists, use the completed read as a provisional
closure cutoff and retain its evidence; verify again against the actual request
and through the final read. Provisional preservation never skips the final
operation-window audit. For an actual dependent, preserve its closed state and
base without reopening or retargeting only when all of the following hold:

- Complete readable closure, reopen and base-ref history, with a trustworthy
  anchor and available actors/timestamps, establishes a deliberate closure
  independent of the owned deletion and strictly before its request. Retain
  linked evidence of an explicit close action or collaborator confirmation;
  actor, `closed_at`, state reason and the absence of a deletion event alone do
  not establish deliberate intent or causation. Timestamp ties or precision
  insufficient to order closure against the request are ambiguous, not exempt.
- Record the closure's head and content baseline from retained observations or
  verifiable event/commit provenance; never invent an earlier head or expected
  patch for a newly discovered PR. The final closed state, base, head and content
  must agree with that baseline, with no subsequent reopen or renewed parent
  association through the post-delete read. Missing content or provenance stops
  cleanup. Apply this same rule to recorded and newly discovered dependents,
  whether created before or during the window.

This exception preserves an independent deliberate closure; it does not exempt
an open dependent, deletion-caused closure, changed head/content, later reopen
or renewed association. Those cases require fresh current state/base/head and
expected surviving patch checks. Autonomous reopening requires evidence that
this owned deletion caused closure. Explicit collaborator direction is a
separate authorization to reopen the identified PR within that instruction;
direction for another PR or action is insufficient. Then explicitly retarget
and verify the open PR. For an independent closure that no longer qualifies,
or an unknown closure cause, stop cleanup and PR recovery mutations: retain the
observations and obtain missing evidence or scoped collaborator direction.
Authorization to reopen does not resolve missing or ambiguous cleanup evidence
or waive owned-ref protection, state/base/head/content checks, or existing
current-head review and associated CI gates. Restoring the exact owned parent ref under an atomic missing-ref lease may
preserve recoverability; it does not itself authorize reopening. Never overwrite
a changed or foreign ref. No repeated polling substitutes for missing evidence.

The exemption changes the disposition after association is established, not
the identity set, operation window or actual-merge prerequisite. Retain both
all-state scans, recorded-ID reads, complete history including both timestamp
boundaries, exact-owned-head protection and expected surviving content. Any
retargeted open dependent still needs existing current-head review and complete
associated CI before enqueueing. No cleanup executor or new service is added.

Read-only #1226 history retains a `ClosedEvent` and `BaseRefDeletedEvent` at
2026-09-27T23:37:04Z with the same actor, followed by reopen and base change.
The closure's `intent` and `closer` fields are null; its `COMPLETED` state reason
also occurs on the later merged closure. These are actual API observations, not
proof that an actor name or state reason identifies a deliberate independent
close. Retain them without creating throwaway production PRs or inferring an
unobserved intentional-close race.

Offline policy controls cover deliberate pre-request closure of both older and
in-window PRs, deletion-caused closure, independent-close-then-reopen, renewed
association, changed head/content, missing baseline, unavailable/incomplete
history, unrelated closures and timestamp ambiguity. The unrelated older
reopen/close case must stay clear even with equal endpoint snapshots. Removing
only the exemption must restore false recovery of intentional-closure controls;
weakening unknown-history refusal must expose unsafe acceptance. These qualify
the written policy, not a shipped automated enforcement mechanism. Exercise
them through the ordered retarget/verify/recheck/final-audit steps as well as
the final predicate. Cover deliberate closure before retargeting, during
verification and after successful verification, plus scoped reopening direction,
no direction and direction for another PR/action. Removing the early disposition
must restore false failure; removing only the authorization alternative must
restore false refusal. Keep changed-content, unknown-evidence and timestamp
boundary controls so neither alternative weakens the other checks.

<a id="dec-1133-1"></a>

**DEC-1133.1. Release qualification executes the hashed artifact in a native,
source-free consumer.** A host test build proves neither the distributed
target's linkage nor the absence of an accidental runtime dependency. Build the
locked musl/MSVC release, inspect its linkage/imports, and copy only that
artifact and generated user inputs into the consumer. Keep Git as the existing
provenance prerequisite; do not add Cargo or database client packages to make a
broken artifact pass. Record the artifact hash again inside the consumer and
require both engines' complete named cases before publishing qualification
evidence. An unreachable fixture is not a successful TLS refusal: the refusal
must identify a TLS handshake or certificate error, followed by restored-trust
success.

Windows uses native owned PostgreSQL and SQL Server fixtures on a disposable
administrator runner and a process-isolated Windows consumer. Hosted WSL tooling
does not prove a supported Linux container backend, and a new remote-fixture
service would expand the scope without qualifying another product property. The
native fixture owns a unique SQL instance, private PostgreSQL data directory,
personal-store server certificates and narrowly scoped firewall rules; its
cleanup record survives setup failure. Client trust stays in explicit PEM files.
This ordinary CLI qualification does not extend frozen peer-verification
profiles or lift unsupported Windows resolver/compose refusals.

<a id="dec-1134-1"></a>

**DEC-1134.1. Qualify a finite engine matrix with real core operations and
verify reused fixture identity before writing.** A source-level image digest
says nothing about a same-named container left running from an older test.
Resolve the digest to its concrete image ID, inspect the running fixture and
published port, and read actual server properties; the CLI contract also checks
the identity through its own endpoint before setup. SQL Server 2022 Developer,
2025 Enterprise Developer and Express under a case-sensitive collation, and
PostgreSQL 16 and 18 run one compact shared contract. Each row has an explicit
CI owner and reaches the required gate. Primary full suites keep their existing
scope. Capability floors and native release qualification remain separate
claims: a new version string in a unit test cannot qualify catalogs or DDL.

<a id="dec-1233-1"></a>

**DEC-1233.1. Annotation text is not direct scheduling evidence.** Local
variable annotations never evaluate their expressions; a future directive
postpones module annotations, and Python 3.14 makes ordinary module annotations
lazy. The ownership checker must not accept an uncalled helper merely because
its spelling occurs there. Its copied scheduling projection excludes
annotation-only statements and retains the value and target of an annotated
assignment with a value. The same projection serves invocation tokens, command
literals and selected-case calls. The original AST remains subject to every
closed-form admission rule in DEC-1413.1.

Use this portable source rule even where an older Python eagerly evaluates an
annotation. Explicit annotation forcing, annotation-only target side effects,
and definition-time defaults are not inferred as independent direct-call
witnesses. Require a supported invocation instead of reviving a versioned
Python effect interpreter. This does not relax protected bindings, selector
reads or reflective spellings in otherwise inert annotations. Actual Python
controls distinguish eager and deferred evaluation; full-owner controls and
removed-projection counterfactuals pin the scheduling boundary.

<a id="dec-1838-1"></a>

**DEC-1838.1. The full local gate runs on the heads that can be queued; a
review round runs a round gate.** The full gate (the decision checks, `fmt`,
`clippy`, the workspace tests and both live suites) took about thirty minutes
and ran before every push. A pull request usually takes several draft review
rounds, and each round's head is reviewed and fixed again before the head that
merges exists, so most of that time qualified heads nobody would queue.

The heads that can reach the queue are the first push of the branch, the head
marked ready, a ready-phase push and a rebase made for a conflict or a
confirmed merge-group interaction. The full gate runs before each of those,
except a rebase whose conflicts are documentation only (DEC-2000.1).
Before ready rather than just before enqueueing: if nothing is pushed after the
ready mark, that head is the one queued, so the run is the same, and a failure
found there is fixed while the pull request is still a draft instead of
resetting the ready-phase review count. A full-gate failure is fixed as a draft
round, and its head needs its own completed review before ready.

Every other push runs the round gate: the two decision checks, `fmt`,
warning-free `clippy`, and the tests that pin the round's fixes, live ones
included when a fix is engine-facing. Those tests already run, since each fixed
thread names its pinning test and the fix is reverted to watch that test fail.
A docs-only push runs only the decision checks.

The cost is that a round fix which breaks something it did not touch is found
at the ready mark, not on its own push, and may take another draft round. Once
the pull-request CI run stops running the live suites (#1835), the full gate at
the ready mark is their only run before the merge group, so it is the one run
this decision cannot drop.

<a id="dec-1835-1"></a>

**DEC-1835.1. A pull request runs a reduced job set; the merge group runs every
job.** Every merge ran the full matrix twice before it landed: once on the
approved pull-request head, which the queue needs green before it admits the
pull request, and once on the merge group. The pull-request run almost never
decided anything. Its `live` and `live-pg` jobs repeat the suites the local
full gate already ran on that head (DEC-1838.1), and the merge group runs the
whole matrix again on the exact tree that merges.

So the pull-request run omits `live`, `live-pg`, `resolver` and
`release-windows`: the two suites the local gate covers, plus the two long jobs
left. Everything else still runs on the pull request, including `windows`,
`msrv` and `dev-rehearsal`, which DEC-1017.1 names as outside the local checks.
The omitted jobs carry `if: ${{ github.event_name != 'pull_request' }}`, and
the gate step names them once, in `PR_OMITTED`. `scripts/ci_gate_verdict.py`
accepts `skipped` for exactly those jobs on a `pull_request` run. Anywhere else,
a skip fails the gate, and so does a listed job that ran on a pull request.
Every job must succeed on every other event. The CI policy test holds the list
and the conditions together. `scripts/ignored_test_inventory.py` accepts that
one condition, and no other, on a job that owns ignored tests, because the job
still executes them on the merge group before every merge. The pull-request set stays a subset of the
merge-group set, so no job can fail a pull request that the merge group would
pass.

This supersedes the paragraph of DEC-1017.1 that rejected "a `pull_request` run
that skips the matrix and passes the gate". That rejection held while the
pull-request gate was the last qualification before a merge. It no longer is:
the merge queue is required (#636) and cannot be bypassed, so every change
reaches `master` through a merge group whose gate demands `success` from every
job, on the tree that merges. A reduced pull-request run therefore cannot
qualify an untested merge, which is the hole DECISIONS 206 closed. For the same
reason, DEC-1457.1's "the full matrix must pass" on a label-requested retest now
means the pull-request job set. Approval itself is unchanged: one approved run,
on the head the ready gate qualified.

The cost is where a failure surfaces. A failure in an omitted job now first
appears in the merge group, which ejects the pull request and rebuilds the
groups queued behind it, instead of failing before enqueue. `live` and
`live-pg` failures there mean the local gate missed something; `resolver` and
`release-windows` failures are the ones no local check could have caught.

<a id="dec-1836-1"></a>

**DEC-1836.1. `master` runs CI nightly, not on push, and only `master` saves
caches.** With the merge queue required, a push to `master` is the merge
group's own commit: the five most recent `master` push runs before this change
each had the head SHA of a merge group that had already passed. The push run
re-tested that tree with every job after every merge, and it competed for the
free plan's concurrent runners with the next merge group. Its one red run in
ten days was a fault in the run on a tree its merge group had passed, and it
still had to be read.

It could not simply be removed. Every pull request and merge group restores
its Rust caches from `refs/heads/master`, and the push run was what refreshed
them. A nightly `schedule` run keeps that, because a scheduled run executes on
the default branch. It also runs every job unconditionally, so a job that
another rule narrows for a change still gets a backstop, and it catches drift
in runner images and pinned engines on days nothing merges. Its tree is
`master` at that hour, which may span several merges; a red one is read by
the procedure AGENTS.md gives for an ejection.

Caches are saved only where they can be restored: every `rust-cache` step
carries `save-if: github.ref == 'refs/heads/master'`. A cache saved under a
merge group's temporary `gh-readonly-queue/...` ref, or under a pull request's
merge ref, can be restored only by a run on that same ref, which never comes.
Those caches held about 2.7 GB of the repository's 10 GB budget and pushed out
the `master` entries every run depends on. The `master` caches hold
dependencies only, since workspace crates are not cached, so a nightly refresh
goes stale only after a merge that changes `Cargo.lock` or the toolchain. Until
the next night those runs restore the previous dependency cache and compile
only what changed.

<a id="dec-1834-1"></a>

**DEC-1834.1. The Windows release qualification runs in full only when its
inputs change, and always nightly.** DEC-1133.1's checks need the locked MSVC
build with a static CRT, its import table, and the hashed binary run in a clean
Server Core consumer against owned native PostgreSQL and SQL Server Express
fixtures. That made `release-windows` the longest job in `ci.yml`, at about 28
minutes, while the qualification itself took under a minute. In its first day
it caught no product defect: its failures were its own development and two
merge groups whose Windows runner never started Docker.

Those checks can change only with their inputs: the dependency graph and build
configuration (manifests, `Cargo.lock`, the toolchain, `.cargo/config`), the
driver and TLS code in `crates/pbps-db`, and the qualification's own scripts
and workflow. Of the 577 pull requests merged in the month before, 90 touched
any of them. So a merge group runs it in full when
`merge_group.base_sha..checkout` touches that set, which covers this pull
request and everything queued ahead of it. The nightly run (DEC-1836.1) and a
dispatched run always run it in full, so a regression from outside the set is
reported at most a day after it merged. A pull request never runs the job at
all (DEC-1835.1).

The job always starts, and every step after `scripts/ci_release_scope.py` is
conditioned on its `run` output. A job-level condition or a `paths` filter
would report `skipped`, which `ci-gate` reads as a failure (DECISIONS 206).
Unknown is not unaffected: a missing base, an unreadable diff or an event
without a defined scope runs in full. The script compares both sides of each
rename, because a file moved out of the set is still a change to it. It writes
its output as bytes, because text mode on the Windows runner would end the line
with `\r` and the value would never equal `true`. A crate that starts building
a driver or TLS configuration belongs in the script's trigger set. The release
workflow (#1158) must still qualify the exact tagged artifact unconditionally.

<a id="dec-2000-1"></a>

**DEC-2000.1. A rebase whose conflicts are documentation only reruns CI and
nothing else.** DEC-1838.1 runs the full gate before a conflict rebase, and the
review loop then wants a completed review naming the resulting head. Most
conflicts here were two branches appending entries at the end of the same
`docs/decisions/` topic file, or rows at the end of the index. Resolving one
keeps both sides' text and changes no code, test, script or CI file, so the
change that was gated and reviewed is the one being queued; a thirty-minute
gate and a review round bought nothing but a later place in the queue, where
the next merge often brought the next conflict.

When every conflict a rebase resolves is in documentation, and `git range-diff`
shows the branch's own commits differ only in documentation, the rebase runs
the two decision checks, is pushed, and its CI run is approved, with no full
gate and no new review. The full gate and the reviews that qualified the head
it was rebased from stand for it. A rebase for an interaction the merge group
confirmed is never one of these, since the reason for it is code.

The index rows that caused half of those conflicts are gone. A DEC entry is
listed only in its topic file; `docs/DECISIONS.md` keeps the rules for adding
one and the list of topic files, and the closed table of entries 1–543 moved to
`docs/decisions/legacy-index.md`, which no branch has a reason to touch. The
rule is written, not enforced by `scripts/check-decisions.py`: a check for DEC
rows had to guess every spelling GitHub renders as a table row (spacing, no
leading pipe, bold, code, a link), and each guess drew a review finding for
the next one. With the closed table in its own file, a stray row is a reviewer's
catch and a one-line conflict, not a recurring one.

<a id="dec-2113-1"></a>

**DEC-2113.1. Test builds optimize the two crates that run the SCRAM loop, and
no others.** `profile.dev.package.postgres-protocol` and
`profile.dev.package."sha2@0.11"` set `opt-level = 3`. `test` and `live-test`
inherit `dev`; `release` is untouched, and workspace crates keep their profile,
debug assertions and overflow checks. The set is what the measurement showed
mattered, not every crate on the dependency path: `hmac`, `digest` and the rest
add nothing once these two are optimized, because the generic HMAC code is
compiled into `postgres-protocol`. `sha2 0.10` is the plan checksum and is not
on the path.

`profile.dev.package."*"` is not adopted. It was measured and is not wrong, but
it recompiles the whole tree for a benefit past this one, and that choice
belongs to its own decision. The numbers are in
[CI performance](../CI-PERFORMANCE.md#scram-in-test-builds).

Amended by [DEC-3235.1](#dec-3235-1), which makes that decision and adopts it
at level 1.

<a id="dec-2117-1"></a>

**DEC-2117.1. Development and test builds retain line tables instead of full
debug information.** `[profile.dev] debug = "line-tables-only"` is inherited by
`test` and `live-test`, retaining file/line panic backtraces with less target
disk usage and relink memory. Workspace optimization levels, debug assertions
and overflow checks remain as before, including `live-test`'s optimization
level 1 and the two SCRAM dependencies' level 3; release settings are unchanged.
The [paired measurements](../CI-PERFORMANCE.md#test-build-debug-information)
include cold builds, model and leaf relinks, incremental state and a
third-party cache proxy. Full type and local-variable debugger information is
an opt-in through `CARGO_PROFILE_DEV_DEBUG=2` rather than a cost paid by every
test executable.

<a id="dec-2166-1"></a>

**DEC-2166.1. The ledger-trust performance regression compares growth in one
run instead of an absolute duration.** The ordinary `test` profile checks
1,000 and 10,000 cluster login roles, separately for no grant, `TRIGGER` to
`PUBLIC`, and sequence `UPDATE` to `PUBLIC`. Both sizes retain the expected
0/n/n named roles for each sample and the crowd guard; creation and removal
stay outside the timers, and removal precedes the assertions. Each case runs
three times on the same crowd at each size. The minimum at 10,000 roles must
take less than 25 times the minimum at 1,000: a transient load spike inflates
an individual sample, while a quadratic editor walk inflates every sample.

Unchanged-source observations put the same check between 0.25 and 1.07 seconds
as host CPU ranged from 28% to 99%. The reported 2.1-second outlier under
heavier load has the same host-contention shape. Most measured time was in
PostgreSQL, so changing the Rust build profile would not address that cause.
The multiplier leaves room for shared-host variation while still rejecting
each dense quadratic editor walk independently. The positive measurements and
shortcut-removal controls are recorded in
[CI performance](../CI-PERFORMANCE.md#ledger-trust-growth-comparison).

<a id="dec-2121-1"></a>

**DEC-2121.1. The full PostgreSQL resolver regression bounds SQL request growth
instead of elapsed time.** [#2166](https://github.com/pongbiphang/pbps/issues/2166)
and [DEC-2166.1](#dec-2166-1) replace an absolute timing bound with a same-run
ratio and repeated minima. That remedy did not separate the full resolver's
fixed cost and shared-host variation from the original per-role round trips:
healthy min-of-three ratios were 1.58–1.99, the `ROLE_BATCH=1` control reached
2.50, and the previously posted loaded single-sample ratio reached 4.91.
[#2121](https://github.com/pongbiphang/pbps/issues/2121) therefore measures the unit
of work that #2049 changed: a PostgreSQL driver query or execute invocation,
with a whole batch counted once and failures counted as attempts. A task scope
covers the entire `produce` future, its new connections' startup requests and
normal scratch cleanup; crowd setup and inventory checks stay outside it.

Run once at 1,000 roles, grow the same crowd to 10,000, and require
`count_10k <= count_1k + 168`. The extra 9,000 roles add 108 requests across
250-role CREATE/GRANT/DROP batches. Each of 12 capture cursors gains at most
18,000 rows (a role and membership per added role), allowing five additional
4,096-row FETCH pages each, or 60 requests. The fixed allowance is independent
of production `ROLE_BATCH`, so its own regression cannot enlarge the bound.
Four healthy pairs measured 344/480 requests, growth 136, while three
`ROLE_BATCH=1` pairs measured 4,077/31,105, growth 27,028, despite 10,000-role
elapsed times ranging 11.70–27.67 and 63.14–214.09 seconds respectively. The
healthy margin is 32 requests; the control exceeds the allowance by 26,860.

The counter and all driver hooks are gated by `test-request-count`, enabled
only by the CLI's dev-dependency; ordinary builds have neither instrumentation
cost nor a counter API. Concurrent and nested measurement scopes keep separate
counts. The resolver SQL measured here stays in the caller's task; spawned
tasks would need an explicit scope. The full-resolver timings remain diagnostic
only. Binding correctness, before/after scratch inventory and the armed crowd
cleanup guard remain, with cleanup before assertions. The focused 20,000-role
reverse-map lookup test retains its CPU-shape guard; SQL request counts do not
measure the in-process lookup cost.

<a id="dec-2183-1"></a>

**DEC-2183.1. The ignored-test audit checks key spellings only at scheduling
mapping paths and refuses quoted keys containing backslashes there.** The
scheduling witness reads a bounded YAML subset by canonical key spelling;
normalizing just some double-quoted escapes would leave another spelling that
can hide a disabling condition. Refusing every backslash-bearing quoted key at
those positions is smaller and complete without a second YAML string decoder.
Single-quoted keys decode only doubled single quotes: `'i''f'` names `i'f`, not
`if`, and passes. The same conservative backslash rule applies to single-quoted
keys even though their backslashes are literal.

The guard follows block indentation and flow mapping/sequence boundaries to
the job, its `strategy` and `strategy.matrix`, and each `steps` item. Quoted
audited names and whitespace before their colons are refused only at those
paths; nested `env`, action `with`, and `services` values are opaque to this
policy. Quoted scalar values and block scalar text never become mapping keys.
`steps` is also guarded because it selects the step mapping path. The script
has no YAML parser elsewhere, and CI runs it without a YAML dependency; this
lexical guard preserves the existing scheduling reader rather than replacing
it or claiming that unsupported flow scheduling definitions execute. A table
crosses audited and unrelated paths with quoting, whitespace and hexadecimal
or Unicode escapes in block and flow forms, including a flow job header.

Skipping an opaque flow value needs only where it ends, so the scanner must
tell a comment from text by token state, never character lookbehind. A quote
opens a quoted scalar only at its start; quotes inside a plain scalar remain
text, even after whitespace. A `#` continues that plain scalar unless
separated by whitespace; between tokens it starts a comment. A completed
quoted key makes its following colon an indicator, while `a:#b` remains plain
text. Separation and comment line endings use YAML's characters, not Python's
broader Unicode whitespace; a non-breaking space is plain text. Opaque
collections and audited scalar values share this reading, pinned
against PyYAML. This is smaller than adding a separate refusal policy for
comments and embedded quotes, which would still need to distinguish those
tokens. Unreadable quoted tokens and node properties or aliases outside this
bounded grammar are refused as unsupported flow mappings. Reading a text `#`
as a comment could hide a later scheduling key, so uncertainty must refuse,
never accept while hiding that key.

<a id="dec-2357-1"></a>

**DEC-2357.1. The local sharded live driver qualifies as the full gate when
each invocation's union is exact and fixture-sensitive tests remain isolated.**
The maintainer accepts `scripts/live-shards.py` as the live portion of the
AGENTS.md full gate on two conditions: each cargo invocation's shard union
equals its authoritative `--list` set exactly, and tests that count containers
or select fixture names are isolated by owned identities or pinned to one
shard. The driver runs the same repository runners and immutable images;
unset shard mode retains their existing commands. It replaces each invocation's
filters with assigned exact names, runs one test thread per shard, and requires
each assigned name to report `ok` or `FAILED` exactly once with a matching
libtest summary and exit status. An empty invocation assignment is skipped,
never passed as an empty filter; a shard empty for its entire suite fails.
Missing, duplicate or extra tests and unreadable evidence fail the union audit.

Resolver container-count assertions already filter by their process's unique
label (#2095), SQL Server removal assertions inspect run-owned IDs, and psql
and pg_dump cases consume the runner's exported container names. Keep those
contracts. TLS transport runs once on shard 0, with its repeated trust variants
retained as distinct invocation obligations. The merge group still executes
the canonical CI layout. The equivalent gate preserves test membership and
fixture admission, not the order of test neighbours, which was never a
guarantee. Weight-based balancing may change neighbours without changing that
membership or the serial execution within each shard.

With both suites selected, one pool launches every shard concurrently and
audits both suites even when one fails. Choose counts from one startup memory
snapshot: reserve roughly 1 GiB for each PostgreSQL set (up to four by default),
then allocate 9 GiB for SQL Server shard 0 and 4 GiB for each additional set
without Express (up to four SQL Server shards; DEC-2366.1). Explicit counts
must also fit the joint budget. Missing weights use the observed median so an
unmeasured test does not look artificially cheap.
Use the measured working budget rather than the containers' worst-case caps;
record the lowest available memory at startup and 15-second intervals, along
with per-shard wall times, so the budget remains accountable to live evidence.

Only shard 0 starts Express. Classify its consumers by exact names in the
driver's fixture inventory, enumerate their binaries and verify the pin before
launching any runner, then check it again at execution and audit. Seed weighted
balancing with that pinned load; an Express reader may never fall through to a
hash-selected nonzero shard. This preserves every test while removing unused
Express servers from the other shards.

<a id="dec-2366-1"></a>

**DEC-2366.1. A whole sharded run owns a fresh exact-name fixture assignment,
removes it at exit, and refuses ports in the host's ephemeral range.** The
canonical runners retain fixtures for reuse; the whole-run driver instead
refuses any existing assigned name before launching runners. On success,
failure, SIGINT or SIGTERM, stop the run's runner process groups before removing
existing assigned containers with `docker rm -f -v` by exact name. Include
containers created before a failed port bind. Never select by a prefix or
pattern, and never treat a failed container listing as an empty set. Report
cleanup failures and fail the run, attempting the other removals as well.

Keep fixed shard bases 26330–26332 for SQL Server and use 27320–27322 for
PostgreSQL, distinct from canonical runner defaults and below the usual Linux
ephemeral range. Read `/proc/sys/net/ipv4/ip_local_port_range` and check every
resolved port, including overrides and shard offsets, before launch; unreadable,
malformed or invalid range evidence refuses. Name the fixture and port on
overlap. Fixed bases keep runner endpoint handling unchanged, but prefixes do
not reserve ports: support one whole sharded run at a time per host. The shared
gate slot enforces that scheduling contract locally. Canonical runner defaults
and fixture retention are unchanged.

Budget 9 GiB for SQL Server shard 0 with Express, 4 GiB per Express-free SQL
Server shard, and 1 GiB per PostgreSQL shard; cap SQL Server at four shards.
The maintainer's 2026-10-25 measurement of three SQL Server plus four PostgreSQL
shards started with 24.9 GiB available and retained about 14.4 GiB at the low
point: about 10.5 GiB used by the whole run, including cargo. That aggregate
does not establish a safe per-shard floor: the maintainer's 2026-10-17 host
measurement hit SQL Server error 701 in `binding619` below about 4 GB per
engine. Keep the Express-free estimate at 4 GiB rather than 3 GiB on that
evidence. Four plus
four needs 25 GiB by the ordinary joint admission formula; below that, use
three plus four when its 21 GiB budget fits. No over-commit exception applies.
Record the chosen counts and the run's minimum available memory. A minimum
below 3 GiB must be reported, identifying the Express-free SQL Server shard
budget as the budget to raise before repeating that assignment.

<a id="dec-2415-1"></a>

**DEC-2415.1. The first push runs the round gate; an agent holds at most two
independent issues; hot files are scheduled through a shared board.** This
amends DEC-1838.1 for the first push of a branch.

- **First push.** A draft head is reviewed and usually changed again before the
  head that merges exists, and the full gate still runs before ready, before
  every ready-phase push and before a code rebase. The first push now runs the
  round gate with the change's own tests, live ones when engine-facing. A live
  failure found at ready costs one more draft round instead of one more gate
  per branch.
- **Two issues per agent.** Agents mostly waited on the one shared gate slot
  and on reviews; the rework that day came from review findings and rebases,
  not from gate failures. A second issue may proceed while the first waits,
  only when it is independent, so a failed gate never invalidates both.
  *Amended by [DEC-2415.2](#dec-2415-2): a pull request in the merge queue is not
  counted, and an issue may be built on its head.*
- **Hot files.** Concurrent pull requests collided on format versions,
  `schema_diff.rs`, `plan.rs` and decision topic files. Recording each issue's
  hot files on one board, and scheduling overlaps through one coordinating
  session, avoids starting two such issues at once.
- **Conflict precheck.** A head that conflicts with `master` gets no PR run and
  is ejected by the queue, so a gate on it is wasted; it is rebased first.

<a id="dec-2434-1"></a>

**DEC-2434.1. CI partitions the full ignored flow_pg list into three sorted
round-robin shares, and the viewer qualifies in its own job.** In merge-group
run 40318808239, the 420 flow-rest cases consumed 1,992 seconds of execution;
a slower runner and apt mirror later stretched that job past the queue's
timeout. Each CI share now enumerates the full ignored list, assigns sorted
positions modulo three, prints assigned/total counts, and runs exact names
serially. This extends the existing partitioner and reuses its union and
execution checks (DEC-2357.1), without starting or removing CI's service
containers. Empty lists, empty assignments and incomplete results fail.
Every share has the same old/current PostgreSQL services, pg_partman packages
and container bindings, because any new case can land in any share. No weights
or maintained case lists participate. The viewer keeps its existing build and
browser runner, including OS dependency installation, in a separate job so
mirror delays no longer extend flow_pg. It remains omitted from pull-request
runs, as it was within live-pg; ci-gate requires it on every other event
(DEC-1835.1). Actual shard durations are measured in the merge group.


<a id="dec-2509-1"></a>

**DEC-2509.1. SQL Server resolver CI shards the existing selections and audits
execution receipts at the required gate.** The serial resolver job approached
the merge queue timeout. Each of three runners retains the same two matching
SQL Servers and seven ignored-test selections, including the reasoned Express
skips. The shared CI entry in `live-shards.py` accepts selection filters and
partitions their enumerated names by sorted position, as for `flow_pg`
(DEC-2434.1). It checks the complete six-case kill inventory before partitioning,
then checks each assigned test's actual result and summary (DEC-2357.1).
Single-case invocations may leave an empty share: CI explicitly opts into
empty invocation receipts, never an empty filter, while the suite audit still
refuses a shard empty across all seven selections. Existing single-invocation
CI callers retain their nonempty-share requirement.

Each shard publishes its authoritative lists, partitions, results and timings.
`ci-gate` waits for the whole matrix, downloads all receipts and reuses the
existing union audit, requiring seven invocations per shard. Missing receipts,
inconsistent lists, an unselected test, incomplete execution or a failed test
fail the gate. The resolver job and its audit retain the pull-request omission;
every other CI event requires them. Merge-group job durations and the listed
versus executed union provide the final timing and membership evidence.


<a id="dec-2562-1"></a>

**DEC-2562.1. Ignored-test module rules add ownership without rewriting the legacy
inventory.** Per-case additions to shared arrays made independent live-test PRs
conflict. A separate rules file maps a compiled target and literal module prefix
to an existing owner. Empty prefix means the whole target; nonempty prefixes end
at `::`. Matching must be unique, even for equal owners; no specificity or file
order can hide overlap. A rule/legacy disagreement names the case and fails.
Uncovered cases name the rule to add, and dead rules fail on the owner's platform,
which retains authority over cfg availability. Legacy platform/ignore conditions,
Cargo artifact discovery, list-only execution and CI selector proofs remain.

The selector audit consumes each owner's rule-matched and legacy cases. Python
fixture and nested-child owners retain exact entries and their DEC-1413.1
source/witness contract. Uniform module subtrees are derived from current owners;
mixed roots and indivisible mixed modules keep exact fallback without moving
tests. The migration test proves that every legacy case retains its owner under
the combined assignment. New ignored cases discovered on their owner's platform
can use covered modules without a file edit; uncovered modules get a rule.
Rule-only cases must be discovered on the owner's
job platform; a namespace supplies no cross-platform existence evidence. Exact
entries retain that obligation on `validate_on`, and both sources use the same
existence and ignore-condition checks. A foreign-platform rule-only case names
the remedy: an exact entry with the right owner, or a locally executing owner.
The legacy file is unchanged in this PR so existing branches may still append
entries; cleanup must retain cross-platform existence entries. DEC-1370.1's
complete CI selection guarantee remains unchanged.

<a id="dec-2553-1"></a>

**DEC-2553.1. A stopped gate is completed on the same head by its receipts, never
repeated whole.** Of 67 retained gate runs, 15 (22 %) ended on an infrastructure
fault or a known flake, and the stopped run's receipts already proved 73–99 % of
the suite; workers finished such gates by hand, without a guard.
`scripts/live-shards.py` now records the head tree, an inputs digest and the names
carried from earlier runs in each receipt, and writes a manifest before the first
runner starts, so an interrupted run is as resumable as a failed one.
`--resume <output>` refuses unless the previous run's head tree and inputs digest
equal the current ones, reruns only the names with no `ok` receipt, and applies
DEC-2357.1's audit to the combined receipts: every listed name is `ok` in its
latest run, exactly once, and the union equals `--list`. The tree is the worktree's
`HEAD^{tree}` and only counts when the worktree is clean, untracked files included.
It proves every tracked file, including the lockfile, the runners and the images
pinned in them, so the digest covers only what the tree cannot: the toolchain
(`rustc -vV`) and the environment the runners and tests read, default-include
(every `PBPS_*`, `INSTA_*` and `CARGO_PROFILE_*` variable and the `RUSTFLAGS`
family), minus scheduling and fixture identity. A receipt is evidence only when it
parses, carries both values equal to the current ones and is `valid`; a missing
receipt is merely an unproven name. A resumed run also keeps what it inherited: its
`resume-input.json` is read back, checked against the digest in its manifest and
against the current head and inputs, and merged with its receipts, so a resume of a
resume loses nothing when a link stops before an invocation writes receipts, and
every link of a chain answers to the same head and inputs. An unreadable, partial
or mismatched previous output, or inherited snapshot, refuses. A runner that reads
the proxy's per-test output afterwards, as the TLS helper does, sees nothing for a
carried call; it may accept one only when the proxy printed the carried line for
that call's key and the key's receipt confirms, against the run's snapshot, head
and inputs, that everything was carried and nothing ran. Silence, another key or
occurrence, or a run without `--resume` stays a failure. A `FAILED` name outside the register of DEC-2553.2, or one that
failed more than twice on a head, counted across the whole chain, refuses,
whatever row reported it. A resume may
use other shard counts and weights, since ok-ness is per invocation and name, and
it still starts each suite's fixtures. The accepted gaps are gitignored files,
`~/.cargo/config.toml`, the engine and host, and time-dependent tests, which keep
their earlier verdict as any full gate does until the merge group. This amends
DEC-2357.1 (the union holds across runs of one head) and DEC-1838.1 (a stopped
full gate is finished, not retaken). It selects, skips and requires exactly what a
plain run does, and the merge group still runs everything (DEC-1835.1).

<a id="dec-2553-2"></a>

**DEC-2553.2. A flake is waived only by a register entry that names an open issue
and expires.** "Rerun it alone and call the gate green" had no rule and no end
(#2513, #2532 and #2550 were each judged case by case). `scripts/known-flakes.json`
lists the exact test name, its cargo invocation prefix, the issue and an expiry.
`scripts/known_flakes.py` runs in CI and refuses an entry without an issue, a name
or invocation that no longer exists in the compiled inventory, a duplicate, an
unknown field and an expiry more than 30 days out. A gate that fails only on
registered, unexpired flakes may be completed under DEC-2553.1; every other
failure is a failure. The driver reads the register from `origin/master`
(`--flakes-ref`), so a PR cannot waive its own failure by adding the entry. An
expired entry is simply inactive: it waives nothing at resume time, and it does
not fail the check of every pull request that runs after its date. The check
refuses an expired entry only in a change that touches the register and in the
nightly `master` run, where `ci.yml` passes the event and the merge base. An
unreadable diff there is treated as touching it. The register never skips or
selects a test.

<a id="dec-2553-3"></a>

**DEC-2553.3. A rebase whose own patch is unchanged needs no new full gate.**
Of 91 code-conflict rebases in 2026-10-17..30, 18 left the pull request's own
added and removed lines identical (two sides adding adjacent lines in
`integration.rs`, `deploy.rs`, `schemas/*`, `ignored-test-owners.json`), and none
of the 21 pull requests with such a rebase was ejected by the merge group for
anything a local gate could see. `scripts/gate_scope.py` compares, per file, the
multiset of `+`/`-` lines of `git diff --no-renames -U0` for the pair the last
full gate passed on and for the rebased pair. The patch is unchanged only if every
file's multiset is equal, neither diff touches a manifest, the lockfile, the
toolchain file, `.cargo/`, `.github/`, a live runner or what it sources, every ref
resolves, each head descends from its base and no patch is binary. A dropped
master line shows as a new `-` line, so a resolution that edits anything is not
unchanged. Such a rebase still runs the decision and raw-in-messages checks, `fmt`,
warning-free `clippy` on the rebased tree, the pull-request CI run and the
resulting-head review; the merge group still runs everything (DEC-1835.1). This
generalises DEC-2000.1 from "the conflicts are documentation" to "the patch is
unchanged" and amends DEC-1838.1's list of heads that take the full gate. What the
rule cannot see is the same lines landing where master changed their meaning; that
is the interaction every unrebased pull request already carries to the merge group
(DECISIONS 502), and a miss costs one ejection, against an observed 1.8 % rate of
live failures after a full local gate (5 of 271 merge-group runs).
*Amended by [DEC-3177.1](#dec-3177-1): the live runners' reads that a patch must
not touch are the one list `gate_rerun.RUNNER_INPUTS`.*


<a id="dec-2584-1"></a>

**DEC-2584.1. A missing-only live audit gets one serial continuation inside the
same gate, through the ordinary resume path.** Waiting for a new gate-lock slot
and hand-writing a continuation repeats work and makes the union harder to
verify (#2584). After every first-pass worker and its owned-fixture cleanup has
finished, the driver validates all receipts and partitions before deciding to
continue. Missing invocation receipts or an interrupted libtest stream may
leave names unproven. Here **missed means no valid receipt**, as in DEC-2553.1:
even a printed `ok` in an invalid invocation is unproven and reruns; partial
output is never promoted into proof. Before forwarding an observed `FAILED`,
the proxy atomically writes an invalid provisional receipt containing that
failure. A proxy killed before its final receipt therefore cannot erase failure
evidence; the provisional receipt proves no `ok` names. A `FAILED` in the first
pass forbids the automatic continuation, including a registered flake. Disagreement, malformed
evidence, identity mismatch, memory-sampling or cleanup failure also forbids it.
Before creating an owned TLS fixture, its helper records a cleanup-pending
marker in the shard's evidence directory, removed only after successful fixture
removal. The shared resume loader refuses any remaining marker by name, for
both automatic continuation and manual `--resume`; missing test results cannot
hide unproven cleanup. Manual resume retains DEC-2553.2's separate flake rules.

On eligible loss the first pass's evidence is preserved unchanged under
`original/`; the existing `--resume` path writes the final output at the
requested root. One worker executes one shard per engine serially, under the
same invocation and lock. The final summary records both run ids, the original
summary path, rerun names by suite and invocation occurrence, the conservative
meaning of missed, and elapsed time and minimum available memory across both
passes. Its normal receipts and inherited snapshot remain manually resumable.
A failure or another loss in the continuation fails the gate; no second
automatic continuation is allowed. With no loss there is no continuation and
the summary shape is unchanged. The ordinary combined audit must still prove
DEC-2357.1's exact union; this changes neither test membership nor FAILED retry
policy.

<a id="dec-2412-1"></a>

**DEC-2412.1. A persisted format's fingerprint is a hash of its generated JSON Schema.**
The three formats that carry a hand-incremented number (the saved plan, the ledger
snapshot, the published schema set) get a second identity that no one maintains:
`pbps_model::fingerprint` hashes the JSON Schema that `schemars` generates from the
types, so a change to a format moves it without anyone remembering to, and no source
literal exists for two pull requests to collide on. This entry is the mechanism only;
no version constant, writer or reader changes with it, and the increment rule, the
recorded fingerprint and the per-release numbers follow in #2412's later pull
requests. Choices that decide what the fingerprint can and cannot see:

- **Both serde contracts are hashed.** `try_from` and `into` and the hand-written
  codecs describe one shape for the reader and another for the writer; hashing only
  one would let a change to the other pass.
- **Documentation is ignored for the persisted formats and kept for the published
  schemas.** A doc comment describes code, not a file, so it must not move the
  fingerprint of a plan. The published documents are content an editor shows and
  DECISIONS 465 already counts a changed description, so `pbps-cli` hashes them
  with their descriptions and without the two stamps.
- **The hashed form is canonical.** Keys, `required` and string-enum values are
  sorted, the branches of a tagged enum (`oneOf`) are sorted, and the unit variants
  of an enum are merged into one `enum` whether or not one of them is documented,
  because schemars writes those two ways. The order of an untagged enum (`anyOf`) is
  kept, since serde tries its variants in order.
- **Definitions are inlined**, so renaming a Rust type does not move the fingerprint.
  Only a type that contains itself keeps a name.
- **Wire strings say so.** Types that cross JSON as one string are `string` in the
  schema, by derive where they use `try_from`/`into` and by `string_json_schema!`
  where `Serialize` is hand-written. `Selector`, `Column` and `ValueSource` have
  hand-written codecs and take their schema from a mirror of the wire shape, tied to
  the codec by a test that compares the keys or the output.
- **Presence is not nullability.** `serde` demands the key of a field with a custom
  deserializer unless it has a default, whatever its type, and `schemars` cannot see
  inside the deserializer, so a required-but-nullable field (`required_option`) read
  as optional and dropping the requirement left the fingerprint unmoved. Such a field
  carries `crate::presence`'s pair, `schemars(required, schema_with = ..)`: `required`
  alone would also drop `null` from the type. A test reads the model's sources and
  fails any `deserialize_with` field without a default or the marker, so a new use
  cannot drift; a fixture and the real plan and snapshot pin the schema to the codec.
- **What it cannot see** is a change of meaning that keeps the shape (a string that
  now means something else, a checksum algorithm), and anything behind
  `#[schemars(with = "serde_json::Value")]`. The first is the pinned plan checksum's
  job in the increment-rule test; for the second, a test fails if a covered format
  gains an opaque field.

The fingerprint is measured by mutation, not asserted: fixture formats with a field
added, removed, renamed, retyped, made optional or defaulted, a serde tag renamed or
removed, and a variant added, removed or renamed each move it, and doc comments,
field order, helper code and type names do not. The same edits applied to every site
of a fixture schema, and to a sample of the sites of the real plan and snapshot
schemas, move the hash.


<a id="dec-2620-1"></a>

**DEC-2620.1. Both canonical live runners finish their cargo invocations after
ordinary test failures and exit with the first failing status.** Under shell
`errexit`, one failed test command prevented every later command from producing
receipts, making DEC-2357.1's union incomplete (#2620). A shared sourced,
shell-local `cargo` wrapper runs `command cargo`, records the first nonzero
status, and lets the runner reach its remaining direct cargo commands. This
preserves the sharded driver's PATH proxy and each invocation's real failure
receipt. The runner exits with the recorded status; a later success cannot hide
an earlier failure. A status of 128 or higher exits immediately: interrupted or
killed cargo work must not launch another invocation. All wrapped call sites
are direct commands, outside pipelines, substitutions and conditions. Setup
and the TLS helper retain `set -euo pipefail` handling. The sharded proxy uses
one interruption check for both cargo listing and execution (negative signal
wait statuses become 128 plus the signal). Execution saves its loss receipt
first; an interrupted listing produces no test proof. Incomplete reports stay
invalid; the ordinary audit and continuation proof still decide their disposition.
Test arguments, output, CI step semantics and DEC-2584.1's first-pass FAILED
policy are unchanged.

<a id="dec-2651-1"></a>

**DEC-2651.1. An unregistered failure independent of the PR gets one explicit
targeted rerun per name per head.** DEC-2553.1/.2 required a register PR before
a new environmental failure could be completed, but that register PR's full
gate could meet another new flake (#2651). `--resume` accepts an explicit
`--rerun-unregistered <names-file>` with an issue for every name, the PR where
the evidence is recorded, a reviewed complete module/fixture scope and isolated
pass proofs on both the current `origin/master` and the exact PR tree and inputs.
The `proof` entry point records the exact cargo name or whole Python check it
actually executed; a failed, incomplete, stale or mismatched proof is refused.
Git checks every declared scope against the PR's merge-base diff, with renames
expanded to deletion and addition. The defining source and its module subtree
are always included; the operator must review and list external modules and
fixtures too. Unknown scope cannot be vouched independent. Changes to shared
gate/build inputs refuse the exception conservatively. Missing, unreadable,
empty or extra evidence is a refusal, never an empty retry set.

Only the unregistered failed selectors in the previous output may consume this
exception. Existing valid `ok` receipts are carried, missing names retain their
ordinary obligation, and the combined union must still equal `--list`. Before
execution an exclusive claim is persisted in the common Git directory, keyed
by head tree and selector, so a sibling resume from the original output or
another worktree cannot obtain another attempt. A killed attempt consumes the
allowance as well. The manifest and summary retain the evidence and attempt
history across resume chains. A failed or unproven targeted attempt requires a
fix and a new full gate, even if the name subsequently becomes registered.
The ordinary register follows in a separate PR; the exception does not add or
waive a register entry itself.

`--suite python` records each non-live Python step from CI's lint and quick jobs
as one check with the same identity, failure history and resume protocol. It
reruns a whole failed check once, carries successful checks, and fails on its
second failure. Python interpreter identity joins the inputs digest. This
amends DEC-2553.1/.2 only for explicit, evidenced failures; registered-flake
limits, the exact union audit and DEC-2584.1's missing-only automatic
continuation stay in force. See `docs/GATE-RERUN.md` for the evidence schema.


<a id="dec-2700-1"></a>

**DEC-2700.1. Attribute a HEADGREEN ejection to its merge-group level before
judging our PR's interaction.** The
[ci-before-merge ruleset](https://github.com/pongbiphang/pbps/rules/22340053)
uses `HEADGREEN`, superseding the `ALLGREEN` choice recorded in DECISIONS 502
following leon's 2026-10-31 change. Required checks must pass on the combined
group head, which includes every entry in that group; lower entries can merge
with it without a green run at every individual level. The live ruleset owns
configurable queue capacity and timeout limits.

An ejection therefore requires the failing group ref/SHA, queue level and the
entry defining that cumulative tree, whether that entry was ours, and whether
our head was included. Read the failing job and attribute its cause before
classifying an interaction with our PR or deciding to rebase, fix or re-queue.
A later entry can include our changes, so identifying another entry does not
alone establish independence either. This changes failure attribution, not
current-head PR admission, required checks, or the existing infrastructure and
conflict dispositions. AGENTS.md and TEST-EXECUTION.md apply the same rule;
the earlier decision remains historical provenance.

<a id="dec-2698-1"></a>

**DEC-2698.1. The canonical non-live Cargo step is one whole resumable check.**
Following leon's option A on 2026-11-06, extend DEC-2651.1 to the workspace /
all-target Cargo command in CI's quick job at whole-step granularity, as for
a Python check. A failure such as #2680's ordinary recovery unit test has no
live receipt; an isolated single-name rerun cannot complete that gate. The
whole step is short enough that per-test inventories and a Cargo runner
adapter would add machinery without a useful reduction in gate cost.

`--suite cargo` records `quick/cargo-test` as one obligation and one verdict.
The command comes from quick, with the local full gate's `--no-fail-fast` and
CI's snapshot policy. Combining it with live suites retains their valid
receipts; rerunning the failed Cargo check repeats all tests within that step.
The installed local full-gate wrappers call this receipt path, rather than a
bare Cargo command. Other gate steps remain independently required.

Admission reuses the strict evidence parser, tracked scope normalizer,
complete failing-module/fixture independence review, current-master and PR
pass proofs, and the common-Git attempt ledger. Both isolated proofs execute
the whole step on their recorded tree and inputs. Every observed failure must
be independent; unknown or touched scope refuses the attempt. The selector
names the whole step, while its source is a tracked failing Rust source file.
Temporary-directory settings join the shared input digest. A failed or
interrupted attempt consumes the allowance, including through an older output,
another worktree or later registration. It needs a fix and a new full gate.
The final check union is exact; neither an old unstructured unit log nor a
passing subset can replace the original whole-check receipt. Live/Python
policy, register expiry and the existing per-head limits remain unchanged.

<a id="dec-2749-1"></a>

**DEC-2749.1. Isolated live proofs inherit image defaults from the proved tree,
while caller overrides remain inputs.** The live runners export their pinned
PostgreSQL scratch images and SQL Server dev image inside the runner process;
the gate's caller environment therefore lacks them. A direct isolated proof
could either fail for a missing image or obtain a different input digest by
exporting it (#2749). After recording the unchanged caller input digest, `proof`
supplies these three defaults only to its live-test child, reading the literal
SHA-256 pin and expected default export from the clean `--worktree` runner
scripts. An absent, unreadable, duplicate or unrecognized definition refuses
with the variable and script, rather than executing an incomplete proof.
Runner scripts are never sourced, since that would provision fixtures and run
other tests. Explicit caller overrides still change the digest and retain the
runners' nonempty-value precedence; an empty override uses the tree default
but remains a caller input. Excluding the image names outright would lose
that distinction. Python and whole-Cargo proofs retain their existing environment.

<a id="dec-2860-1"></a>

**DEC-2860.1. The merge group runs `flow_pg` in four shares, and the split
stays round-robin.** The longest job of a merge-group run was always one of the
three `live-pg (flow-N)` shares, which looked like an uneven split (#2860). It
is not: over twelve consecutive merge-group runs the three test steps averaged
55, 48 and 52 minutes, each share was the slowest in some run, and one share
ranged from 38 to 65 minutes. Locally measured weights predict the round-robin
shares within 8% of each other. The spread is the hosted runner, so a split by
measured weight would add a checked-in data file and a refresh duty and move
nothing; it was built and discarded. A fourth share cuts each share's work by
a quarter whatever the runner does. After it, `resolver-mssql` and
`live-pg (dialect)`, at 35 to 43 minutes, bound the run together with the
slowest share. The rule that assigns each listed test to exactly one share
(DEC-2434.1) is unchanged; only the share count is.

*Amended by [DEC-3226.1](#dec-3226-1): the share count is now eight. The
round-robin split and the refusal of measured weights stand.*

<a id="dec-2864-1"></a>

**DEC-2864.1. The live PostgreSQL fixtures run with `fsync`, `synchronous_commit`
and `full_page_writes` off; the product's own scratch containers do not.** A
`flow_pg` case creates and drops a database and commits through many short
connections, so the suite waits on commits (#2864). Seventy cases (`type_refs::`,
`deploy::`, `retained2354::`, serial) on one head and machine, against private
PostgreSQL 18, 16 and scratch fixtures, alternated the default settings with the
three off: 1,249 s and 1,296 s default, 1,083 s and 1,049 s off, 16% less wall
time at a load average of 37 to 45, all 70 passing every time. A fixture's data
is disposable, so no durability is asked of it. The settings are applied after
the server is ready, by `scripts/live-pg-nondurable.sh` (`ALTER SYSTEM` and a
reload, then a read-back), not as `-c` server arguments: a GitHub Actions
`services:` container accepts no server arguments, and one mechanism for the
local runner and for CI cannot drift. `fsync` and `full_page_writes` reload on
SIGHUP and `synchronous_commit` is per session, so no restart is needed, and the
script persists them in the data directory. It fails when a value did not take
effect; an unreadable or empty answer is a failure, not "off". It is applied to
every fixture server of `scripts/live-tests-pg.sh` and of the `live-pg` job,
the supplied scratch included. The `viewer`, `compatibility`, `live-transport`
and release-qualification fixtures keep the defaults: each runs one case or a
few statements and gains nothing. The containers the product itself starts
(`--dev docker://` and the resolver's Docker scratch) are shipped behaviour,
not test set-up, and are untouched; `pg_settings` rows the resolver compares
(`compatibility.rs`) include none of the three, and the capture's environment
check reads `pg_conf_load_time()` only to see a reload inside one capture, which
this script does before any test. Crash risk: with `fsync` off a server killed
uncleanly can lose its cluster, so a fixture a test kills must be one the test
started and removes; no suite restarts or kills a shared fixture (the
`docker kill` calls in the Docker scratch tests target containers those tests
started). A clean restart keeps the settings.

<a id="dec-2859-1"></a>

**DEC-2859.1. The local gate's scope follows the changed paths, by an
allow-list; the live runners and everything they read keep the full gate.**
A pull request that changed only a test of the PostgreSQL runner still waited
for the single gate slot and ran both live suites (#2859). `scripts/local_gate_scope.py`
now prints `non-live` or `full` and its reason for a base and a head, over
the diff against the merge base with renames counted on both sides. The listing is
read with plumbing (`git diff-tree -r --no-renames -z --ignore-submodules=none`),
so `diff.ignoreSubmodules`, `submodule.<name>.ignore` and `diff.relative` cannot
hide a submodule pointer or make a path relative to the working directory. `non-live`
is the Python checks, `fmt`, `clippy` and `cargo test --workspace --all-targets
--no-fail-fast`, with no live suite. It exits 0 only for `non-live`.

*Why an allow-list.* The rule names three classes no live run reads:
documentation, `.github/`, and a top-level file of `scripts/` that the live
closure does not name. Any other path is `full`, so a new top-level file, a
crate, a manifest, a lockfile, the toolchain, `schemas/`, `deny.toml` or a
directory the rule never heard of takes the full gate without a line of code.
An unreadable ref, a head with no merge base, an empty diff and a directory
that is not a repository are `full` too (unknown is not unaffected, as in
`ci_release_scope.py`). A deny-list would fail the other way: each new input
would be free until someone remembered it.

*Why the live inputs keep the full gate.* Measured from `live-tests.sh`,
`live-tests-pg.sh`, `live-shards.py` and the Rust tests they start. A live run
reads: the two runners, `live-test-status.sh`, `live-transport.py`,
`check-live-fixture.py`, `compatibility-matrix.json` (by admission and by
`include_str!` in `support/compatibility.rs`), `resolver-mssql-fixtures.sh`,
`install-pg-partman.sh`, `scripts/fixtures/pg-history695/` (copied into the
containers), `gate_rerun.py` and `known_flakes.py` (imported by the driver), and
`schemas/envelope.schema.json` (read by ignored tests in `flow.rs` and
`flow_pg.rs`). #2835 and #2847 both came from edits to `live-tests-pg.sh`, so
they stay `full`. A test of a script (`*_test.py`) is a Python check, not an
input: `live_test_runners_test.py` is freed, `live-tests-pg.sh` is not. A drift
test walks the runners and fails when they name a `scripts/` file the rule
frees, so a new helper cannot slip in.

*What no live run reads.* `.github/`: the driver reads `ci.yml` only to derive
the Python and Cargo suites (`gate_rerun.python_checks`, `cargo_check`), never
for `shard mssql` or `shard pg`, and no Rust test reads it. The Python checks
that parse `ci.yml` run in the non-live gate. `known-flakes.json`: the driver
reads the register from `--flakes-ref`, default `origin/master`, so the head's
copy is never read by its own live run (DEC-2553.2). Docs: two Rust tests read a doc
at run time (`docs/STATUS.md`, `docs/ORDERING.md`), each through an ordinary
`#[test]` the non-live gate runs, so the predicate that would fail live fails
there first. A doc compiled into a test binary is different: `docs/measurements/`
reaches `flow_pg` by `include_str!` (`partition_moves/manifest.rs`), so it keeps
`full`, like every `include_str!` or `include_bytes!` target outside `crates/`
(`scripts/compatibility-matrix.json`, `schemas/`, `Cargo.toml`). A `*.md` under
`crates/` is a crate file, not documentation. A symlink or a submodule (mode
120000 or 160000 on either side of the diff) is `full` under any name.

*What the rule does not prove.* That no live test is affected by a freed path.
It proves only that none of the measured readers can be. A path built from
variables in a Rust test is invisible to the scan. The merge group still runs
every job (DEC-1835.1), so a miss costs one ejection, as for DEC-2553.3. The
rule's own files (`local_gate_scope.py`, `gate_scope.py`, `ci_release_scope.py`)
are `full`, so a change to the rule is not judged by the changed rule. The
docs-only push rule (DEC-1838.1) and the unchanged-patch rule (DEC-2553.3) are
unchanged; `non-live` is the gate for a head that is neither.

*Numbers.* Replayed over the 70 pull requests merged 2026-11-07..14, each at
its own head against the first parent of its merge commit: 6 are `non-live`
(#2769, #2821, #2848, #2834 and the two documentation-only #2824, #2844) and 64
are `full`. Of the six scripts-only pull requests the issue names, #2771
(`live-shards.py`) and #2836 (`live-tests-pg.sh`, `install-pg-partman.sh`) keep
the full gate. The verdict's JSON line goes in the pull-request body, as
`gate_scope.py`'s does, and the primary agent reruns it before enqueueing.

<a id="dec-2858-1"></a>

**DEC-2858.1. A live test keeps its state directory where the next live test
finds it, and look-alike containers carry `--rm`.** Four `pbps-scratch-*`
containers outlived the gates that made them (#2858). A live test that starts a
real `TestScratch` kept its run records in a private `<TMPDIR>/pbps-test-scratch-<hex>`.
When the process was killed the record and the container survived, the
resolver's sweep left the container to its journal (DEC-2471.1), and `pbps test
--cleanup` reconciles only the default directory, so nothing opened the private
one again. The tests that start a look-alike container the sweep must refuse
(no labels, a label without a token, a token that is not the name's) removed it
only in a guard that a kill skips.

`Dir::live` of the `test_scratch` live tests now makes its directory under
`$XDG_STATE_HOME/pbps/live-test-runs/` (or `~/.local/state/pbps/live-test-runs/`),
next to the default `test-runs`, whatever `TMPDIR` a gate uses. Before it makes
its own, it reconciles every other directory there with the production
`reconcile`, which proves an owner dead by pid, start tick and boot id, and
removes the directory when no record is left. A directory is swept only when its
maker is provably gone: each claims itself with its process identity
(`maker.json`) before it is used, and a claim that is missing, unreadable or of
a process still running is not judged. Without that, one live test process could
sweep the directory of another that has rewritten a record to look dead on
purpose (`kill` in the live tests does), and the run whose lock is held stays as
`reconcile` already leaves it. A live test's own directory is removed when it
ends only if no record is left in it: a failed `finish` leaves its run for the
next live test. A cleanup that cannot be confirmed is printed and retried by the
next run; it does not fail the test that found it. Only a path that is not
there is an empty scan: an unreadable root, directory or claim is unknown, is
reported, and keeps what it could not read. The product
cleanup contract, DEC-2471.1 and the sweep's verdicts are unchanged.

The two look-alike tests start their containers with `docker run --detach --rm`
and assert `HostConfig.AutoRemove`, so the runtime removes each when its `sleep`
ends even if the test was killed, at the latest after the sleep's 600 seconds.

*What this does not cover.* A live test whose cleanup is a `Made` guard around
containers it started itself with `docker run` still leaves them when it is
killed, unless they are among the two look-alike tests above. This decision
neither measured nor changed those.

<a id="dec-2412-2"></a>

**DEC-2412.2. A saved plan and a ledger snapshot record the build that wrote them next
to their number, and a reader refuses another build's.** DEC-2412.1 made the
fingerprint; this entry records it and reads it back, for the two formats that are
files and rows: the saved plan and the ledger snapshot (the state file of `plan --base`
is the same snapshot). The published schema set follows in #2412's next pull request.

- **Where.** `format_fingerprint: Option<String>` (64 lowercase hex, absent when
  `None`) directly after `version`, in `SavedPlan` and in `StateSnapshot`. A plan's is
  inside its checksum like every field, so the approver's checksum names the build.
  One `stamp()` per type sets the number and the value together, and `new()`,
  `recording_data_work` and the re-stamp of a failed attempt call it. A test reads
  every Rust source and fails any other line that writes `CURRENT_VERSION` to a
  `version` field.
- **What is recorded.** One function per artifact returns it, and the writer, the
  reader and the rule test call nothing else. A snapshot records the fingerprint of its
  shape. A plan records one value folding the shape with `state_checksum` of a fixed
  sample table, so an algorithm that changes while the shape stays (the case
  DEC-2412.1 could not see, and the one the old literal pin guarded) is also another
  build. The literal is gone from the tests. A snapshot folds nothing in: it stores no
  checksum of its own contents, and `plan_checksum` is the applied plan's, only compared
  for equality.
- **What a reader does.** The check is `pbps_model::format::Format::check`, asked on the
  raw envelope before the strict parse (a file from another build usually holds a field
  this build lacks, and would be refused for that field instead of its cause). The same
  number is three results: equal is accepted, different is refused, and **absent is
  refused** with "no fingerprint recorded", since otherwise deleting the field would skip
  the check. An older or a newer number keeps today's diagnostic byte for byte, and the
  value is not generated for it. Remedies reuse the sentences each artifact already
  had: a plan is recomputed with `pbps plan --db ... --out ...` on this build and
  reviewed again, a row is re-recorded with `pbps baseline --reason ...`, a state file
  is taken again from a database this build recorded. Messages show the first 12 digits.
- **The ledger.** A mismatching row is `Unreadable::UnsupportedVersion { detail }`, so
  nothing in the published envelope changes. The timeline's projected path has only the
  number and stays number-only: a row from another build is still listed, its counts
  being what its writer computed, and no ledger column or migration is added.
- **Numbers.** Plan 82 to 83 and state 51 to 52, once, because the field is an addition
  an older build would reject as an unknown field instead of a newer plan. They are the
  last numbers moved by a change. A later change to either format moves the fingerprint
  and writes no number, no history line and no archive. The set stays 117.
- **The rule, with no release.** The number is a label and nothing is asserted about it;
  builds are told apart by the fingerprint. A record of what the last release froze
  (`crates/pbps-model/src/released_formats.json`, `{"released": null}` today, written
  only by the release step and read with one `include_str!`) gives the rule its meaning
  afterwards: a pure function of the current number, the current recorded value and the
  frozen record. An unchanged value keeps the frozen number and a changed one makes it
  frozen plus one, both ways, so a bump that changes nothing fails as well as a change
  that forgot its bump. #1159 owns the reset of the numbers to 1 and the public contract.
- **Cost.** The shape fingerprint is generated once per process on first use, which a
  plan writer and a reader at this number pay. Measured on `f39a56a05`: about 150 ms for
  the plan and 17 ms for the snapshot in the dev profile (the tests'), 109 ms and
  13 ms with `schemars`, `serde_json`, `indexmap`, `hashbrown` and `serde` at
  `opt-level = 3`, and about 47 ms and 4 ms in the release profile. The dev profile was
  not tuned: the generic code is instantiated in `pbps-model`, whose profile is not
  named in `Cargo.toml`, so the override did not reach 50 ms.
- **What it costs a developer.** Before the first release, a ledger row, plan or state
  file written by a build with another format is refused until it is re-recorded or
  recomputed, where the old additive range kept an older row readable. The first release
  promises no compatibility (STATUS) and the refusal says what to run. Rows written
  before this change are at an older number and stay readable.

Superseded by DEC-3406.1 (#3406): rows written before version 52 are refused by their number; they no longer stay readable, and the sentence that answers a row or state file another build wrote is DEC-3406.1's.

*Amended by [DEC-3439.2](#dec-3439-2): a plan's identity also folds a hand-moved
number for what `apply` trusts `plan` to have refused.*

<a id="dec-2412-3"></a>

**DEC-2412.3. The published schema set follows the same rule as the plan and the
snapshot, per-change archives end, and a release is one documented procedure and
one test (#2412).** DEC-2412.1 made the fingerprints and DEC-2412.2 recorded them
for the two formats that are files and rows. This entry does the published set, the
literal assertions and the release step, and closes #2412. It amends DECISIONS 465
and the practice of DEC-1734.1 and SPEC 14.2 item 6, which said the set's number
moves once per merged change and that every number has an archive.

- **The rule.** `integration::schema_set_fingerprint()` is the set's value, and one
  test hands it with `SCHEMA_VERSION` and the last release's frozen record to
  `format::check_increment`, the function the plan and the state use. With no release
  the number is a label and nothing is asserted. After a release an unchanged value
  keeps the frozen number and a changed one makes it frozen plus one, both ways. The
  function exists only in test builds: no artifact records the set's value (see
  choice 1), so the binary never needs it.
- **Choice 1: no fingerprint in the published documents.** The value is computed from
  the documents, without the two stamps. A stamp would change every published byte,
  move the set to 118 and add the last per-change archive, to tell a reader of a file
  on disk which build wrote it, which no reader of those files asks. No published
  byte changes with this entry, `schemas/*.json` stay as they are, and the set stays
  117.
- **Choice 2: the old archives stay, and none is added.** The numbered directories
  under `published-schemas/` are history: three tests read one each as golden input,
  the envelope corpus reads them all, and #1159 decided to retain their identities.
  Deleting 13 MB to save a rule nobody breaks would also drown the diff. They are
  never edited. A release's archive goes under `published-schemas/released/<n>/`,
  apart from them, because after the reset to 1 the old numbers 2 to 9 would name two
  different sets.
- **Choice 3: the wire-rule corpus floor stays one constant.**
  `FIRST_SET_UNDER_THE_WIRE_RULE` is the first archived set whose envelope schema every
  emitted envelope must still validate against (DEC-1038.1). DEC-1734.1 raised it "to
  its own set" for a breaking envelope change, and there are no longer sets of one's
  own. Such a change now raises the constant to the highest existing archive that
  still validates the new envelope, or adds one `envelope.schema.json` under
  `published-schemas/wire/<n>/`, `n` being a number no other directory uses. The floor
  moved twice (89 and 103), so the case is rare, and the first change that takes the
  second way also teaches `envelope_archives.rs` to read that directory. A released
  set's envelope joins the corpus with no floor: `envelope_archives.rs` reads every
  `published-schemas/released/<n>/envelope.schema.json`, so every emitted envelope
  must keep validating against it while the wire version is unchanged, and a
  released directory with no readable envelope fails the test. This replaces that
  sentence of DEC-1734.1 and nothing else in it.
- **Choice 4: the release step is a procedure and one test target.** No new `pbps`
  command, because a command widens the surface for something done once per release,
  and no script, because the three fingerprints come out of this binary's types and a
  script would have to start the binary to learn them. The module
  `integration::release_formats` has a `check` mode that every `cargo test` runs and a
  `freeze` mode a release runs by hand with `PBPS_FREEZE_FORMATS=<tag>`; unset it does
  nothing. The variable and not an `#[ignore]`d test, because `cargo test` takes no
  flag for one test and an ignored test needs an inventory entry that a release would
  have to keep in step; the value is the tag, so a freeze cannot be accidental or
  anonymous. `check` holds the record to its archive and to this build; `freeze`
  writes `released_formats.json` and the set's archive. It reuses an archive that is
  already this set, which a second release finds when the documents did not change
  between two releases, and refuses one that is another set. A freeze checks everything,
  then writes once. Before it writes anything it holds each format to the record it
  replaces with the same increment rule, so a freeze cannot hide a missed increment by
  recording it, and it checks the new record and the archive's stamps before the record
  is replaced, in one step through a temporary file and a rename. A failed freeze leaves
  the record's bytes as they were and the archive directory absent or complete. The
  record has exactly two legal shapes, `{"released": null}` and a release; a missing key
  is damage. The procedure is `docs/RELEASE-FORMATS.md`.
- **What retired.** `a_published_version_keeps_its_archived_schema_contract` made
  every change add an archive, and
  `the_archived_set_at_the_current_number_has_the_binarys_fingerprint` tied that rule
  to the fingerprint. Before a release their protection is deliberately gone: a
  changed document moves the fingerprint and nothing is asserted about the number
  (DEC-2412.2, point 5 of the issue). `the_checked_in_schemas_are_what_this_binary_produces`
  stays, so a document changed without regenerating `schemas/*.json` still fails.
  After a release the rule above and the `check` mode carry the rest.
- **The rule for a later change.** Before the first release a change that moves a
  persisted or published format writes **no number, no archive and no history
  comment**. It adds a DEC entry in its topic file and regenerates `schemas/*.json`
  when it changes a published document. After a release the first changing pull
  request of a cycle writes `released + 1` once, and the rule test says so if it does
  not. A second concurrent pull request writes the same line, which merges without a
  conflict while nobody puts a comment beside it. Tests assert no literal format
  number: a source test fails a comparison of a format constant with a literal,
  except a historical boundary listed with its reason (the oldest readable state
  number and the number at which `object_deps` began). It does not find a `version`
  field against a literal, because the text does not say which format the field
  belongs to and a guess would flag other formats' numbers once #1159 resets the
  three to 1; such a test fails by itself when the number moves. The history
  comments stay as written and take no new line.
- **Later hardening, not done here (O12).** After a release, a ledger row or plan at
  the number the release froze but with another fingerprint was written by a build
  from before the release. The reader checks only the current number, so it reads
  that row as it does today. Checking an older number against the frozen record would
  refuse it, and belongs with the release that makes it possible.
- **Not done.** No number moves, no published byte changes, and no freeze is run: #1159
  owns the reset to 1, the removal of `OLDEST_READABLE_VERSION`'s legacy path and the
  first freeze.

Superseded by DEC-3406.2 (#3406): choices 2 and 3 no longer hold. The numbered
archives, `FIRST_SET_UNDER_THE_WIRE_RULE` and the `wire/<n>/` way are gone; the
envelope corpus is the released sets.

Superseded by DEC-3406.1 (#3406): neither historical boundary exists any more, and the state's legacy path went with #3406, not #1159.

<a id="dec-3088-1"></a>

**DEC-3088.1. A proof of a fixture-backed SQL Server test starts the resolver
fixtures itself, for the test process alone.** In a shard, `live-tests.sh`
sources `scripts/resolver-mssql-fixtures.sh`, which exports `PBPS_TEST_DB`,
`PBPS_TEST_MSSQL_SCRATCH_DB` and `PBPS_TEST_RESOLVER_MSSQL_IMAGE` inside the
runner process. An isolated proof had none of them; an operator who started the
fixtures and exported them changed the inputs digest, so `--resume` refused two
passing proofs (#3088, seen on #3082). `proof --resolver-mssql-fixtures` records
the caller's digest as before, then sources that script from the proved worktree
and runs the one named test in the same shell, as DEC-2749.1 does for the image
defaults. Ownership follows the driver's fixture rule: names and ports come from
the shard-zero assignment with the prefix `pbps-proof<pid>-`, and a caller's
prefix or names get the process id too, so the script, which reuses a container
of its names, never shares one with a concurrent proof;
an existing container refuses the proof, and both containers are removed after a pass, a failure, an
interruption or a failed start. An inherited `NAME` is dropped, because the
script would take it for the primary's name. A script that fails or is missing
runs no test, and the proof records `FAILED`.

*Why not leave the connection variables out of the digest.* A proof would then
accept whatever server the caller pointed at, which no shard does: a shard
overwrites all three. The image would also need a rule of its own, omitted when
it equals the tree's pin and kept otherwise. The digest and the checks of
`gate_rerun.proof` stay as they were: a caller who exports any of the three still
gets a different digest, and the image is the one the proved tree pins. Because
each proof now reads that script from its own tree, `--rerun-unregistered`
counts it among the shared gate inputs: a PR that changes it cannot present a
`master` pass from one server and a head pass from another.

*Limits.* The flag covers the resolver fixtures, not the Express server that
`live-tests.sh` starts on shard zero nor the PostgreSQL runner's fixtures. A
proof does not repeat a runner's start-up retry (DEC-2875.1); a server that
crashes while starting fails the proof, which can be recorded again.

*Amended by [DEC-3105.1](#dec-3105-1): the flag is now `--fixtures
resolver-mssql`, one value beside the PostgreSQL and SQL Server runners' own
fixtures, which removes the first limit; the runners' sets repeat the start-up
retry, and the files their set-up reads are shared gate inputs.*

<a id="dec-3096-1"></a>

**DEC-3096.1. The ORM guide's test reads the page itself, and the page stays documentation for the gate scope.**
`docs/ORM.md` tells users how to keep drizzle-kit and Prisma away from pbps's ledger by naming the ledger's tables. A flow test in `crates/pbps-cli/tests/flow_sqlite.rs` reads the page at run time, bootstraps its example and checks those names against the tables pbps creates. It reads the page rather than a copy of its blocks, because the page is what users copy: a copy in the test would pass while the page went stale.

That makes the page the third doc a Rust test reads at run time, beside `docs/STATUS.md` and `docs/ORDERING.md`. The reasoning of DEC-2859.1 holds for it unchanged. The reader is an ordinary `#[test]`, which needs no container and which the non-live gate runs, so a change to the page that breaks it fails there first. The page therefore stays in the documentation class, and the drift test in `scripts/local_gate_scope_test.py` lists it among the known doc reads.

<a id="dec-3106-1"></a>

**DEC-3106.1. Independence proofs of different trees name no Cargo directory in
common.** DEC-2651.1 compares a pass on `origin/master` with a pass on the PR
head, but two worktrees that build into one directory can run one executable.
Cargo names a workspace artifact alike in both and judges freshness by file
times, so the tree built second reads as already built. Measured on Cargo 1.100
with two worktrees whose sources differ: after the head's build, `master`
reported `Finished` with nothing compiled and ran the head's test (#3106).

`proof` (version 2) records the canonical directories that `cargo metadata`
reports in the proved worktree under the proof's environment, and
`--rerun-unregistered` refuses a `master` and a head pass of different trees
whose directories intersect. A proof without them, or of version 1, is refused.

- *Both directories Cargo reports.* Since Cargo 1.91, `build.build-dir` holds
  the test executables. Two separate target directories with one build directory
  reproduced the wrong run, so comparing target directories alone is not enough.
  An older Cargo reports no build directory.
- *Asked of Cargo, then resolved.* The environment would miss an unset variable,
  a `target` symlink and `.cargo/config`.
- *Every proof kind.* A whole Python check can build and run test binaries:
  `ignored_test_inventory.py` does.
- *Checked where the two proofs meet.* One `proof` call sees only its own tree.
- *Not a binary hash.* Equal binaries are legitimate when the trees differ only
  outside the crates.

*Limit.* Only the two proofs are compared. A directory that the gate or a
discarded proof built another tree into is not detected; `docs/GATE-RERUN.md`
asks for clean ones.

<a id="dec-3105-1"></a>

**DEC-3105.1. A proof starts a live test's fixtures through the proved tree's own
set-up, chosen by one option.** After DEC-3088.1, a PostgreSQL live test or a SQL
Server Express test still had no usable isolated proof: without the runner's
variables it failed, and exporting them changed the inputs digest (#3105).
`proof --fixtures pg|mssql|mssql-express|resolver-mssql` names the set. The
driver assigns shard-zero names and ports to that set's containers, owns them as
DEC-3088.1 says, and runs the proved tree's runner, which starts, admits and
configures them and exports the variables as in a gate shard, then runs the one
test in their place. The inputs digest stays the caller's environment.

- *An entry in each runner, `--proof-command <command>`.* The set-up of both
  live runners is written in the runners, before their first test. At that
  boundary each one execs the command given after the marker. *Why not start the
  containers from the driver:* that is a second copy of the images, readiness
  waits, extension installs, admission and exports, and a proof would drift from
  a shard. *Why not move the set-up into sourced scripts:* it moves most of both
  runners and the pins that `proof_environment`, CI's checks and their tests
  read, to reach the same boundary. *Why not intercept the runner's first
  `cargo` call:* the boundary would be implicit, and the driver would have to
  abort the runner to end it. *Why an argument and not a variable:* an inherited
  variable could turn a gate shard into a run of nothing.
- *A runner without the entry is refused.* It would take the command for extra
  libtest arguments and go on through its suite instead of running the one test.
  The driver looks for the entry in the proved commit first, so a tree older
  than this cannot be proved on a runner's fixtures.
- *Which shard.* Only shard zero starts Express, so `mssql-express` stands for
  shard zero and `mssql` for another shard, which unsets
  `PBPS_TEST_EXPRESS_DB`. `pg` has one form. `resolver-mssql` sources only the
  resolver script, as CI's `resolver-mssql` job does.
- *Express is checked, the other suites are not.* A test in `EXPRESS_TESTS` is
  refused without `mssql-express`: the driver already holds that list to keep
  those tests on shard zero. It holds none of which tests need PostgreSQL or SQL
  Server, and one derived from the runners' `cargo` selections would be a second
  command list. It is not needed for soundness: a test without its connection
  variable panics, so the proof records `FAILED` and is refused. The one
  variable a test skips on, `PBPS_TEST_DEV_IMAGE`, reaches every proof
  (DEC-2749.1).
- *Shared gate inputs.* A proof now runs more of its own tree, so
  `--rerun-unregistered` also refuses a PR that edits what that set-up reads:
  the status and start-up helpers, fixture admission and its matrix, the
  PostgreSQL extension, durability and history-fixture files (`SHARED_INPUTS`).
  A test fails when the runners come to name a script the list lacks.
  *Amended by [DEC-3177.1](#dec-3177-1): that list now includes
  `RUNNER_INPUTS`, which adds the TLS driver and the flake judge.*

*Limit.* A proof starts its set's servers only. The TLS cases that
`live-transport.py` runs build their own fixtures and are not served by this
option.

<a id="dec-3177-1"></a>

**DEC-3177.1. What the live runners read is one list, and the rules that need it
take it whole.** `gate_scope.py`'s `BLOCKED` and `gate_rerun.SHARED_INPUTS` each
spelled those files by hand, and only the second was checked against the
runners. `BLOCKED` lacked `install-pg-partman.sh` and
`compatibility-matrix.json`, so a rebased pull request that edited either one
could read as `unchanged` and skip a full gate that DEC-2553.3 asks of it
(#3177). `gate_rerun.RUNNER_INPUTS` now names every
file under `scripts/` that the two runners lead to: what they source, execute or
copy into a fixture, and what those scripts import or read. One test derives that
set from the runners and fails on a read the list lacks and on an entry nothing
reads. A file the walk reaches that no live run reads from the head is excluded
there, with the reason.

- *Two rules, one base.* The rules keep their own meanings. `SHARED_INPUTS` (a
  targeted rerun compares two servers) is the manifests, toolchain, Cargo
  configuration and `ci.yml`, plus the list. `BLOCKED` (a rebase of this patch
  needs a full gate) is wider: all of `.github/`, any manifest, every
  `scripts/live[-_]*` and fixture whether or not a runner reads it,
  `gate_scope.py` and the flake register, plus the list.
- *In `gate_rerun.py`, not a new module.* Both rules and the driver already treat
  that file as a gate input, so no new file has to join three lists.
- *Two files join the rerun's shared inputs.* `live-transport.py`, which shard
  zero runs, and `known_flakes.py`, which judges a resume, are reads of a live
  run that DEC-3105.1's set-up walk did not reach.
- *`local_gate_scope.py` is not derived from it.* Its allow-list already held
  every entry, and it answers a wider question (crates, schemas and compiled-in
  documents) with a reason per class. A test requires each entry to keep the full
  gate.
- *Unchanged.* As DEC-2553.3 says, `gate_scope.py` judges the pull request's two
  patches. A change that master alone made to a live input is not in either one,
  and stays the interaction the merge group tests.

*Limit.* The walk matches names written in the scripts, so a name assembled from
variables is invisible to it.

<a id="dec-3226-1"></a>

**DEC-3226.1. The merge group runs `flow_pg` in eight round-robin shares, the
two slow self-tests run in `quick` rather than `lint`, and a `live-pg` job
stops after 60 minutes.** Entries whose checks all passed were removed from the
merge queue for exceeding its 90-minute limit (#3226): 6 of the 30 entries
from 2026-11-30 to 2026-12-02. This amends DEC-2860.1's share count only.
Figures and run numbers are in
[CI-PERFORMANCE](../CI-PERFORMANCE.md#the-merge-queues-time-limit).

- *What spent the time.* The organisation's plan runs at most 20 jobs at once,
  and one run had 27 ready as soon as `lint` ended. With two merge groups in
  flight, long jobs waited 19 to 30 minutes for a runner; that explains four of
  the six removals. The other two had their run created late by GitHub. A flow
  job took 41 to 78 minutes, nearly all of it tests, and the same tests
  ran at 0.60 to 1.35 times the median speed depending on the runner. A lone
  run already took 68 to 87 minutes.
- *Eight shares.* Each share's work halves whatever the runner does. After
  that, `resolver-mssql` and `live-pg (dialect)` bound the run, so further
  shares would only add jobs to the 20. Six leaves about two minutes in a
  simulation of the second of two concurrent groups. DEC-2434.1's assignment is
  unchanged, and the policy test requires all eight selectors.
- *The self-tests.* `live_test_runners_test.py` and
  `live_shards_resume_test.py` were about six of `lint`'s eight minutes, and
  every other job waits for `lint`, which is there so that nothing expensive
  starts for a commit that does not compile (DEC-1370.1). They run in `quick`
  before its toolchain step, so their environment is the one they had, and the
  local gate still runs them: it reads both jobs. The price: a failure in
  either no longer holds back the engine jobs, and it skips the rest of
  `quick`. `ci-gate` fails either way.
- *The time limit.* It saves no time. It makes a hung share fail by name, where
  the queue would remove the entry with no failed job. It counts from the job's
  start, not from the enqueue, so after a long wait for a runner the queue can
  still expire first.

Rejected:

- *Shares balanced by measured weight.* At equal runner speed round-robin is
  within 6% of even, at four shares and at eight; DEC-2860.1's reason stands.
- *Starting `live-pg` without waiting for `lint`.* It gives up DEC-1370.1's
  rule for what is left of `lint`.
- *One shared build for the flow shares.* Compilation is one to two minutes of
  a share.
- *More test threads against one server.* The suites are serial on purpose
  (DEC-1370.1).
- *Two worker processes per runner, each with its own servers.* It would add no
  jobs, but its speed on a hosted runner is not measured.
- *Only raising the queue's limit.* It leaves the run as slow.

*Limit.* The runs are still bounded by the 20 jobs. The expected times with
eight shares are simulated, not measured, and the simulation leaves out pull
request and nightly jobs. The flow list keeps growing, so the margin shrinks.

<a id="dec-3235-1"></a>

**DEC-3235.1. Development and test builds compile every dependency at
`opt-level = 1`, and CI's Rust cache is keyed by the profiles (#3235).**
`[profile.dev.package."*"] opt-level = 1` in the root `Cargo.toml`. `test` and
`live-test` inherit it; `release` is untouched. Workspace crates stay at level
0 (1 under `live-test`), with debug assertions and overflow checks. The two
SCRAM crates keep level 3 ([DEC-2113.1](#dec-2113-1)): a named package wins
over `"*"`. This is the decision DEC-2113.1 left open.

- *Why.* A `flow_pg` test spends a third to a half of its time as CPU in the
  `pbps` processes it starts. Sampled in one `plan --db`, about half of that
  CPU is in dependencies (maps, JSON, YAML, schema generation, hashing) and in
  their generic code. On a sample of every 16th `flow_pg` test this setting
  took 26% off the wall time; `live-test` took 35%.
- *Why not `live-test` for the flow shares.* A merge-group share restores its
  dependencies from the cache and compiles the workspace. Optimizing the
  workspace too added 374 s to that build on four pinned CPUs, most of what it
  gains. This setting adds nothing to it.
- *Why level 1.* Level 3 for every dependency was measured slower than level 1
  (15% off, against 24%, on the same six tests) and costs more to build.
- *Why not a list of hot crates.* Eight of them at level 1 gave 17%. A list
  also has to be kept.
- *The cache key.* The cache action hashes the member manifests, `Cargo.lock`,
  `.cargo/config.toml`, the toolchain file and the Rust environment variables.
  It does not hash the root manifest, and it never saves again over a full
  match. A profile changed with the key left alone would restore dependencies
  compiled the old way in every job and rebuild them on every run, with no
  failure to show for it. So every cache step's `prefix-key` carries a digest
  of the profile settings, and the CI event policy test computes it from the
  manifest and refuses a stale or missing value. Comments and spacing do not
  move it.
- *The price.* A cold dependency build takes about twice the CPU (600 to 1,175
  CPU-seconds measured for the `flow_pg` test binary). Every cache is cold
  after a profile change until a `master` run saves it: merge groups and pull
  requests never save ([DEC-1836.1](#dec-1836-1)).
  `resolver-localdb` and `resolver-pg-windows` restore no compiled
  dependencies at all, so they pay the cold build on every run. What it adds
  to them, and what the optimized dependencies give back in their tests, is
  not measured.

Rejected: `.cargo/config.toml` for the setting, which the cache action does
hash. It would split the profiles over two files, and a later profile edit in
`Cargo.toml` would meet the same trap unguarded.

*Limit.* Nothing was measured on a hosted runner, on the SQL Server `flow`
suite, or with `fsync` off as CI runs PostgreSQL. The figures are in
[CI performance](../CI-PERFORMANCE.md#dependencies-at-opt-level-1).

<a id="dec-2861-1"></a>

**DEC-2861.1. The merge group is the gate; a local full gate is run in two
named cases (#2861).** Every push but a docs-only one, which runs the two decision checks,
runs the round gate: the two decision checks, the two
raw-in-messages checks, `fmt`, warning-free `clippy`, and the tests that pin
the change, live ones included when it is engine-facing. The merge group runs
the complete suites. The pull request's run is a subset: it omits the jobs
named in `PR_OMITTED` in `.github/workflows/ci.yml`, the live suites among them
([DEC-1835.1](#dec-1835-1)), so for an engine-facing change those results are
still outstanding when the pull request is queued. A local full gate is no longer required before ready, before
a ready-phase push or before a rebase.
*Amended by [DEC-3622.2](#dec-3622-2): `git push` runs every part of the round gate
but the tests that pin the change, and more of CI's `lint` job.*

*What it replaces.* DEC-1838.1 and DEC-2415.1 ran the full gate on every head
that could be queued. A full gate took one to three hours and waited three to
six hours for the single slot on the shared machine, to repeat what the merge
group runs in about fifty minutes on the head that actually merges. This
supersedes that requirement in both entries, and with it the reason for
DEC-2553.3: a rebase with an unchanged patch has no full gate left to skip.
DEC-2357.1, DEC-2553.1, DEC-2553.2, DEC-2651.1 and DEC-2859.1 keep describing
a full gate when one is run.

*Measured before deciding.* One session worked this way from 2026-11-15, at
the maintainer's word, while every other session kept the full gate. Counted
from the merge-group runs created from 2026-11-15 to 2026-12-03:

| | Without a local full gate | With it |
|---|---:|---:|
| Pull requests that entered the queue | 131 | 88 |
| Green on the first entry | 121 (92%) | 82 (93%) |
| Failed merge-group runs | 12 of 146 | 5 of 97 |

The 12, by the failed job and step of each run:

| Failures | What failed | A local full gate |
|---:|---|---|
| 5 | A service container did not start (`Initialize containers`, `wait for SQL Server`); no test ran (#2916, #3006, #3007, #3029, #3033) | does not stop it |
| 3 | `test (windows-latest)` (#2960, #3174, #3167); merged later with the head unchanged | runs on Linux and never runs that job |
| 1 | Compile errors against a pull request merged just ahead (#3061) | sees the branch alone |
| 1 | A test step of `resolver-mssql` (#3012); merged on the next entry with the head unchanged; its cause was not read | unknown |
| 2 | Live flow tests failing on the pull request's own defect (#2837, #3103) | **would have caught it** |

**Two confirmed catches, three at most: about one and a half to two and a half
per hundred pull requests.** Each cost one failed merge-group run of about an
hour, the rebuild of the entry behind it, and a fix round.

*Limits of the count.* A few of the 131, from 2026-11-30 on, did run a local
full gate and are not marked. The five failures of the other group were not
classified. An earlier count of 270 local gates estimated four to six catches
per hundred pull requests as an upper bound; the trial came in under it.

*The sweep.* #2837 moved a format version, and a live test forged a row as
`CURRENT_VERSION - 1`. The same assumption had been fixed in two offline tests
one commit earlier and the live copy was not searched for. So a pull request
that moves a format version finds every test that derives a version from the
current one and runs those; that is a search, not a gate.

*The price.* A change that breaks something its own tests do not run is found
in the merge group. With `HEADGREEN` the entries behind it are rebuilt, so the
owner takes such an entry out of the queue at once.

*When a local full gate is still run.* Two cases, each read from the queue and
none from a forecast:

1. To reproduce a merge-group failure.
2. On the fixed head, before re-queueing a pull request that left the queue for
   its own defect, ejected or taken out by its owner. The round gate has by
   then been shown not to cover it, and a second failure holds the queue again.

Both runs include the command of the job that failed, whatever the path scope
says: a workflow-only edit can break a live job and scope as `non-live`, and
the fixed head has to run the corrected command, not only the reproduction.
A job that cannot run on the local platform takes its fixed-head result from
the pull request's run where it runs there (`test (windows-latest)`). One the
pull request's run omits (`release-windows`) has no result before re-entry;
the pull request records the failed run and the local checks that did run, and
the new merge group verifies the fix, by the step that failed having run
there and not by the job's colour, which a skipped step leaves green. The same holds in the round gate for
whatever changed that cannot be run locally at all, a job of another platform
or a step that needs the Actions context: the pull request names it, with what
was checked locally, as first run by the merge group.

A third case was tried and withdrawn: a full gate when the diff touches a "live
input", defined through `KEEP_FULL` in `scripts/local_gate_scope.py`. Four
review rounds each found a path the definition got wrong (a measurement
appendix, a path in no class, the scope rules, a compatibility script the pull
request's run already executes), because the list answers another question:
what must not narrow a gate already being run. The round gate carries the
property instead, with no list: where the pull request's run does not
execute what changed, a file or a single step of a workflow, whatever does
execute it is run locally: the omitted job's command or a script only local
runs use. That runs the
changed file and nothing else; in the trial none of the twelve failures came
from such a file.

The round gate adds, for each engine whose crate the diff touches or a golden
file of whose emitted SQL it changes, that engine's whole live suite: the
suites of the engines touched, not the full gate.
*Amended by [DEC-2861.2](#dec-2861-2): the round gate no longer runs an engine's
whole live suite.*

An earlier wording let an agent run a full gate "when the change is wide
enough that you expect an ejection". The maintainer asked for a criterion two
sessions would apply alike, and the size of a change is not one: a wide change
inside the crates the pull request's run tests is covered there. Rejected for
the same reason: a threshold of changed lines or crates.

Rejected: dropping the full gate only for changes confined to one engine
crate. Neither of the two catches would have been spared by it, and it keeps
the slot and its wait for every shared-crate change.

<a id="dec-3297-1"></a>

**DEC-3297.1. A review finding is scored by a table, and the score decides its
fate and the end of the draft phase (#3297).** The agent that handles a review
answers questions of fact about each finding: its impact, the highest of six
rows (a wrong result with no error 9, a valid plan refused 7, performance that
grows with the user's data or lies on every `plan` or `apply` 6, misleading
output 5, a fixed small cost 4, tidiness 2), and four adjustments (no input a
user can make today reaches it −3, a second unusual condition −1, this pull
request introduced it +1, no remedy +1). `scripts/review_round.py` computes the
score from the answers. A finding scored 6 or more is fixed in the pull
request; one scored 4 or 5 becomes a `deferred-review` issue; one scored 3 or
less gets one line in the round record and no issue. The draft phase stops
after three consecutive completed reviews of the pushed head with no P0, no P1
and no finding scored 6 or more, or at the first with no findings. The ready
phase counts the same way.

*What it replaces.* The three fix cases (a valid plan refused, a wrong
recording, a concurrent case SPEC §7.6 promises to catch) are the two highest
impacts of the table, and score 6 or more unless nothing can reach them yet.
Every other P1–P3 used to open an issue.

*Measured before deciding.* On 2026-12-04, 145 `deferred-review` issues were
open, of 300 open issues in all, and 51 of them had been opened in seven days:
the number followed the count of review rounds, not the worth of the findings.
And the stop condition looked at the priority alone: #3271 met it after three
rounds of its second draft pass while the reviews went on finding real gaps in
newly written text for eight rounds more.

*Why a table.* The handling agent gains from a low score, since the loop ends
sooner and nothing is fixed, so it must not choose the number. Three things
hold it: the answers are facts that can be shown wrong; the script, not the
agent, computes the tier, refuses a record with an answer or a tier's evidence
missing and counts the reviews in a row that left nothing to fix; and the
reviewer answers the same questions
("Review guidelines" in `AGENTS.md`), the higher score standing unless the
agent writes which answer is wrong. Performance has two rows at the
maintainer's word: a cost that grows with the data is fixed in the pull
request, a fixed small one is not.

*A scorer, not a referee.* The script first also said whether a phase might
stop. Three review rounds of its own pull request then found seventeen things,
and from the second round they were one class: each rule of the loop it
learned (the two phases, their order, the design-issue answer of the
seven-round rule, the single review after a rebase) showed the next one it did
not know, and it grew from 198 lines to 314. The maintainer cut it back to
what an agent could bend: the score, the tier, the evidence and the count.
Which rounds belong to a phase and what the count means there stay in
`AGENTS.md`, which already says them correctly. The cost is that no machine
checks the stop itself.

*Fewer issues.* Besides the third tier: an open issue that already covers a
finding gets a comment, not a sibling; and a pull request's findings scored 4
or 5 share one issue.

*Limits.* The base scores and adjustments are the maintainer's first setting,
checked against six findings of #3287 and #3271, five of which it sends where
they went; they are to be adjusted from use. Whether the reviewer gives the
answer line reliably is not measured: a finding without one is scored on the
agent's answers alone. A reviewer sees one commit and not the earlier rounds,
so the instruction not to repeat a finding reduces repeats and does not end
them.

*A malformed record, not a dishonest one.* The record is written by the agent
the score holds. The script refuses what it can see is not a record: a missing
answer or evidence, a value of the wrong type, a reference that is a
placeholder, a commit that is not a full id, a key given twice in one object.
It cannot see that the commit named fixes the finding, that an answer is true,
or that the rounds listed are all there were, and no check of form reaches
that. What a reader checks is the table the script prints, posted beside the
reviewer's own comment. After seven draft rounds of the script's pull request,
five of them about ever narrower well-formed records that are wrong, the
maintainer ended that line here: a further finding of the kind is answered
with this paragraph unless it hides a finding from the printed table.

Rejected: a score the agent picks with a written reason, which is the number
it gains from lowering. Rejected: one threshold for performance, which either
fixes every extra query in the pull request or defers a scan of every table.

<a id="dec-3450-1"></a>

**DEC-3450.1. The score has a deduction for an input that is rare in itself
(#3450).** DEC-3297.1 had one deduction for how likely a finding is to be met,
"it needs a second unusual condition" (−1). It did not separate a finding that
any user meets with an ordinary input plus one unusual condition from one whose
input is rare as a whole. On 2026-12-10 two findings of #3405 scored 7 and 6 and
were fixed in the pull request, though each needed three things together: a
stored trigger text the reader does not parse, a trigger body that writes its
own view unserved, and a plan that adds a matching trigger. The maintainer
asked for a deduction for such inputs. There is now a fifth adjustment,
**rare-input** (−2): does reaching the finding need an input that is rare in
itself, that is two or more independent unusual conditions together, or a
state the product's own commands do not produce? The reviewer and the author
answer it like the others, and the higher score stands where they differ.

*It is a separate answer.* Second-condition says the finding needs something
beyond the plain input; rare-input says the whole combination is rare. Each is
answered on its own terms and both may be yes (a finding then loses 3).

*The input is named.* A yes names the conditions, each in a few words
(`rare_input_named` in the record, `rare-input=yes` with the input in the
reviewer's finding). `scripts/review_round.py` refuses a yes without it. A
name is a fact that can be shown wrong, as every other answer is; a bare yes
would be the number the agent gains from lowering, which DEC-3297.1 rejected.
The record the script prints shows the name beside the label, "rare input
(the input)", taken from the answers that stand (the higher score's), because
the posted record is what a reader checks the deduction against (#3451, review
1). The name is evidence, so it is printed as a Markdown code span, whose text
is literal: a stored `<!-- generated -->` marker, a tag or an entity is not
hidden or decoded by the rendering (review 2). The span's fence is longer than
any backtick run in the name, and a name that starts or ends with a backtick is
padded; whitespace is collapsed and a pipe escaped for the table. The other
free-text cells stay as they were: a smaller scope than parsing code spans in
the scorer, which would change how every old title prints.

*Never for silent loss with no way back.* A yes is refused for impact A with
no remedy: data lost or changed with no error and no way to recover it is
fixed however rare the input. The script refuses the combination. A P0 is still
always fixed, and a P1 still resets the count whatever it scores.

*Old records.* `rare_input` is the one answer a record may leave out, and a
missing key is read as "no", so a record written before the question existed
prints the scores it always did. The cost: a new record that forgets the key
also reads as "no", where every other omission is refused. The reviewer's
answer line carries the question, which is where a reader sees the omission.

*Worked.* A finding of impact B (7), with a second unusual condition (−1),
rare in its input (−2), introduced by the change (+1) scores 5 and is deferred
to an issue; without the rare-input answer it scores 7 and is fixed.

Rejected: folding the case into second-condition with a larger deduction,
which gives a finding with an ordinary input and one unusual condition the
same loss as one whose combination nobody produces. Rejected: a deduction the
agent applies without naming the input, for the reason above.

<a id="dec-3164-1"></a>

**DEC-3164.1. `proof` builds into a directory named after the proved tree, and
`--rerun-unregistered` refuses a proof recorded anywhere else.** DEC-3106.1
compared the master and head proofs of one pair. A directory that a third run
built another tree into passed, because only the pair was looked at: a pair
refused for sharing a directory, then the head proof recorded again elsewhere,
leaves the master proof in the formerly shared one (#3164).

`proof` now sets `CARGO_TARGET_DIR` for its child to
`<target directory Cargo reports>/pbps-proof/<tree>`, and nothing else. `<tree>`
is the tree id that `tree_identity` has already checked to be hexadecimal, so it
needs no escaping. The target is asked of Cargo under the caller's environment,
so an operator's `CARGO_TARGET_DIR` or `target` link becomes the base and no
longer the directory. The proof records the directories Cargo reports under the
child's environment. `gate_rerun.py` refuses a proof of which any recorded
directory has no `pbps-proof/<its own tree>` component pair, and says to record
it again with the current `proof`. The shared-directory check of DEC-3106.1
stays, as a second line behind it.

- *Why documentation alone was not enough.* PR #3163 told the operator to use
  "a directory no other tree has built into" and left it there. What that leaves
  open is a check that passes when it should refuse, with a pass of the wrong
  binary recorded and no error, and the realistic route above reaches it by
  recording only the proof that was refused.
- *Why the name, not a comparison.* A rule over the two proofs can only refuse
  what they show. A directory derived from the tree cannot have another tree in
  it unless someone built there by hand, and the recorded name makes that the
  operator's choice to defend, not a gap in the check.
- *Every kind that runs Cargo.* An exact test, `--cargo-check` and a whole
  Python check, which builds the workspace through `ignored_test_inventory.py`.
- *Which setting is refused.* `proof` refuses, before any child runs, a caller
  with a configured build directory: `CARGO_BUILD_BUILD_DIR` in the
  environment, or a `cargo metadata` under the caller's environment that
  reports a `build_directory` which, resolved, differs from its
  `target_directory` (a `build.build-dir` in any configuration file). The
  message says that `proof` needs the build directory to follow the target and
  names the setting to remove. A Cargo before 1.91 reports no build directory
  and ignores the variable, but one exported is refused all the same, which is
  simpler and says so. A build directory configured to the target's own path
  passes that check, does not follow the new target (measured on Cargo 1.100),
  and is refused by the check below.
- *Why refuse and not set it.* Cargo reads `CARGO_TARGET_DIR` as a literal path
  but a build directory as a template, in which a brace opens a variable. Each
  spelling handed back to it (the target's text, a resolved path, the build
  directory's own link) failed on some input in review rounds 3 to 6 and 8, and
  the next one would too. The maintainer chose to stop meeting spellings and
  refuse the class (2026-12-12). CI and the local gates configure no build
  directory, so no gate is refused. With the target the only setting, a build
  directory follows it (Cargo 1.91+), and `cargo metadata` under the child's
  environment must report every directory under `pbps-proof/<tree>`, which also
  refuses a link that redirects it (the recorded `cargo_directories` use the
  resolved path).
- *The inputs digest.* It is taken from the caller's environment before the
  target is set, as `CARGO_TARGET_DIR` already was left out of it.
- *The version moves to 3.* The proof keeps its fields, but a version 2 proof
  may have been built in a directory shared by both trees, and one whose
  directory happens to match the new name would pass the path check, so only the
  recorder that isolates writes 3 and `gate_rerun.py` refuses any other version
  with the message above.

*Following, checked.* Before any child runs, `proof` asks Cargo under the child's environment and requires its build directory, where one is reported, to equal its target. A build directory configured to a base that already ends in `pbps-proof/<tree>` stays there while the target moves one level deeper, and both would pass the suffix check alone.

*Cost.* A tree builds cold the first time it is proved under a base, which the
shared sccache softens. Later proofs of the same tree reuse its directory. The
guarantee is separation from other trees, not from earlier runs of the same
tree, which build the same binary. The `pbps-proof/<tree>` directories are left
in place and the operator removes them. *Limit.* Cargo's `--target-dir`, `--config` and
`--manifest-path` stay refused, since they would build outside what is recorded;
a proof edited by hand is not defended against, as before.

<a id="dec-3406-1"></a>

**DEC-3406.1. Before the first release a reader reads the current format of its
build and refuses anything else by name; the state reader's legacy path is gone
(#3406).** `pbps` is unreleased: the workspace is `0.0.0`, there is no tag, and no
plan, ledger or declaration file exists outside the test suites. The machinery that
reads what only an earlier development build could have written was scheduled to go
at the first tagged release (DECISIONS 145), and every pull request that touched it
paid for it meanwhile. The maintainer decided on 2026-12-10 to remove it now. Until
the first release:

- a reader reads the current format of the build and refuses anything else by name;
- no migration path, archive or frozen implementation is kept for an artifact only
  an earlier development build could have written;
- a change of plan order, plan bytes or checksum is acceptable where the new order is
  valid.

This entry records that rule and its first part, the state reader. The other parts of
#3406 add their own entries in their topic files.

- **What went.** `state::OLDEST_READABLE_VERSION` and the comment that argued, version
  by version, why each of 6 to 51 stayed readable; `state::OBJECT_DEPS_VERSION`, the
  reader of a row from before `object_deps` and its duplicate-member walk, and
  `ObjectEdges::from_legacy`, which converted `module_deps`; the state tests and
  fixtures whose subject was reading an older number; and `state export`'s own
  version refusal (`state.export-version`), which only an older row the reader had
  admitted could reach.
- **The refusal.** `check_version_number` admits `CURRENT_VERSION` only. A row or
  state file at any other number is `Unreadable::UnsupportedVersion`, with the
  sentence a row below 6 already had in its first half: it names both numbers and
  says an older or a newer pbps recorded it. A newer one is read by upgrading. An
  older one is told two things the earlier "re-record it with `pbps baseline`" ran
  together: reading it takes a pbps of the format it was recorded in (any build of
  that format, not the one that wrote it), and `pbps baseline --reason ...`
  records the database as it stands so that work goes on, without making that entry
  or file readable (`state show` of it is refused afterwards as before). The build
  check's refusal of a row at this number ends with the same sentence
  (`format::RECORD_AGAIN`). Every reader asks the number before anything else
  about the row: `read_json` before the build check and the strict parse, and the
  timeline's projected path through `check_readable_version`. So `plan`, `apply`,
  `status`, `verify`, `revert`, `state list`, `show`, `diff` and `export` name such a
  row unreadable by its number, and none reads it as "no ledger" or "no state". `state
  list` still carries the row with its own columns (DECISIONS 218).
- **Where the remedy is closed.** `baseline` reads no ledger entry before it records,
  with one exception: while the identity files hold a table rebuild (`rebuild-table`,
  DEC-2298.12), `baseline` and `snapshot` read the newest entry to learn which side of
  the rebuild the database holds (`engine::installation_ids`). The approval stays in
  the files after it is applied, so this is every project that has ever approved one.
  There the unreadable entry stops the record, and the refusal says so after the
  entry's own words: neither command records while the newest entry is one this build
  does not read, and recording takes a pbps that reads the entry, or a new
  environment. It names no single way out because the entries differ: a newer one is
  read by upgrading, as its own words say, and telling that user to bootstrap instead
  would contradict them. The entry is not read as absent, and no part of it is read
  to answer the question: either would be the legacy reader this entry removes.
  Without that sentence the refusal named `baseline` as how to go on from the refusal
  `baseline` had just printed.
- **The recorder.** `StateSnapshot::check_recordable` asks the same number before a
  row is written, with the data-work rule, and both recorders call it
  (`ledger::flow::record` and the SQLite `record`). The `version < 34` clause that
  left `validate_data_work` had been the only number a recorder asked, and only of a
  data-work entry; without a check a snapshot held at another number would be
  recorded and then refused by every reader. No command builds such a snapshot:
  `stamp` writes the number and a read admits only it. The check makes the row
  unwritable instead of relying on that. It asks the fingerprint as well: at this
  number a reader refuses a row that holds another build's, or none, so a recorder
  that wrote one would leave the same unread newest entry. `stamp` writes the
  fingerprint with the number, and the refusal names no reader's remedy, since
  nothing was recorded.
- **The build check.** `Format::check` still answers only at the current number and
  passes any other. That branch stays correct: the number check now refuses every
  other number first, so for the state the branch is never what decides, and for the
  plan the plan reader's own number check does the same. The fingerprint check of
  #2412 is unchanged; it is what refuses another development build's row at the same
  number.
- **What stays.** The format numbers do not move, and the reset to 1 stays a step of
  the first freeze (#1159). Fields that default when absent and are skipped when
  empty stay: the current format writes them that way. The tests that pin bytes an
  older build wrote (the name-compatibility fixtures, the value-source fixture) still
  pin them; they no longer read them back, and assert instead that this build refuses
  them and reads the same state at its own number.

Rejected: keeping the legacy path until the release, which is the cost the decision
removes. Rejected: reading an older row as a state with no edges or no declarations,
which is "absent" standing in for "unreadable".

<a id="dec-3439-2"></a>

**DEC-3439.2. A saved plan's identity folds a hand-moved number for what `apply`
trusts `plan` to have refused.** (#3439, PR 1b.) DEC-3439.1 made `plan` refuse a row
delete beside a change to the schema of what references the rows. PR 1b then removed
PostgreSQL's pre-delete simulation of the keys and columns such a plan changes. A plan
written before the refusal went through neither check, and its shape and checksums
were this build's, so DEC-2412.2's identity admitted it.

- **What.** `PLAN_RULES` in `pbps-model/src/plan.rs`, a number folded into
  `format_identity` beside the shape and the checksum sample. Each value is listed
  where it is defined, with the refusal it stands for.
- **When it moves.** By one, in the pull request that removes a check `apply` made
  because `plan` now refuses what reached it. A refusal added while `apply` still
  checks does not move it.
- **What a reader does.** Nothing new. A plan under another number has another
  identity, and `Format::check` refuses it as another build's, with that refusal's
  remedy: plan again on this build.

**Why not the alternatives.**
- **Compute it.** What moved is a promise between two commands, not anything a file
  holds or an algorithm computes. A digest of the refusals' names would move with
  every new refusal, whether or not `apply` stopped checking. A digest of the
  apply-time checks would also move when one is only reworded.
- **Refuse the combination again at `apply`.** A saved plan carries no declared
  schema, so `apply` cannot ask DEC-3439.1's question. Each engine's pre-flight would
  need its own refusal, which is the per-engine code this issue removes.
- **Leave it.** Before the first release no user holds such a plan. After it, a
  format number moves only when the fingerprint does (`check_increment`), so the
  same gap would open across releases.

**Cost.** Moving the number by hand is a step that review must catch, like a rule
identifier in DEC-2012.1. The doc comment on `PLAN_RULES` is where a reviewer meets
the rule.

**Pinned by** `a_plan_written_under_other_plan_rules_is_another_builds` and
`the_recorded_identity_folds_in_the_state_checksum_of_the_fixed_sample`
(`pbps-model`, `plan` tests).

<a id="dec-2861-2"></a>

**DEC-2861.2. No push runs an engine's whole live suite; the merge group does.**
The round gate runs the live tests that pin the change, chosen by name or module,
whichever crate the diff touches. This removes the one paragraph of
[DEC-2861.1](#dec-2861-1) that asked for the whole live suite of each engine whose
crate, or whose golden SQL, the diff changes. Its two cases for a local full gate
stand, and so does the rule that a changed file or step the pull request's run
does not execute is run locally.

*Why it went.* DEC-2861.1 removed the full gate because it repeated what the merge
group runs, and kept this part of it. The part turned out to cost what the whole
had. Counted on the 300 pull requests merged from 2026-11-19 to 2026-12-22, as the
time from the last draft review record to ready, where both could be read:

| Created | Touches `pbps-pg` or `pbps-mssql` | Pull requests | Median | Third quartile |
|---|---|---:|---:|---:|
| Before 2026-12-04, most sessions running the full gate | yes | 20 | 2.9 h | 3.7 h |
| | no | 51 | 0.0 h | 3.0 h |
| From 2026-12-04, under DEC-2861.1 | yes | 43 | 3.9 h | 8.2 h |
| | no | 68 | 0.0 h | 0.0 h |

DEC-2861.1 freed every other pull request of the wait and left it on these. Nine
whole PostgreSQL runs with a recorded time, on a rootless Podman host, took 2.6 to
5.4 hours, median 3.4, and ended with the four or five failures that host always
has. The merge group runs the same tests, in a run with a median of 53 minutes.

*What it caught.* One confirmed case was found in the records of the 43: on #3568
the whole suite found ten failures of the branch after a clean draft round. The
search was by text, so another could have been missed. In the 132 merge groups of
the same period, three failed in a live test step. Two (#3503, #3511) were defects
of pull requests that touch no engine crate, which the rule never covered; the
third (#3550) had run the whole suites and failed on a Docker scratch recovery
test. The trial in DEC-2861.1 asked for no whole suite, engine crates included,
and put the catches at two or three in 131.

*The price.* A failure such as #3568's is now met in the merge group: about an
hour, the rebuild of the entries behind it, and then the local full gate that
DEC-2861.1 asks for on the fixed head. That is paid by the pull requests that
fail; the hours before ready were paid by every one that touches an engine crate.
`master` is held to the same tests as before.

*Limits.* The wait also holds whatever else was done between the two moments, and
the engine pull requests after 2026-12-04 were larger (median 1,961 changed lines
against 1,397), so not all of the difference between the periods is the rule's.

Rejected: dispatching the workflow on the branch before queueing. It runs the
merge group's jobs twice, and both runs share the account's limit of concurrent
jobs, so it would delay the queue it is meant to protect.

<a id="dec-2415-2"></a>

**DEC-2415.2. An agent does not wait for the merge queue, and may build on a
queued head.** This amends the two-issue limit of [DEC-2415.1](#dec-2415-1). A pull
request in the queue is not one of the two, and an issue may be cut from its head
before it merges.

*Why.* An entry spends a median of 1.1 hours in the queue (the same 300 pull
requests) and nothing in that time needs its author unless it fails. From
2026-11-11 to 2026-12-22, 387 of 417 finished merge groups passed (93%). Counting
the entry as an issue in hand, and refusing to build on its head, turned the
queue's latency into idle time for whatever depends on it.

*Why the head of a queued pull request and no other.* It has finished both review
phases and its own CI run, so what can still change it is a failed group or a
conflict. A head in review usually changes again, which is why DEC-2415.1 refuses
it, and that stands. One level only: with two, a failure at the bottom moves both
branches above it.

*Why the dependent pull request opens after the merge, against `master`.* The queue
merges with a merge commit, so the queued head becomes part of `master` and is the
merge base of the branch cut from it: the diff is the issue's own and nothing is
rebased. Opened earlier it would either show the other pull request's changes or
take that branch as its base, and then need the retargeting of
[DEC-1228.1](#dec-1228-1).

*The price.* A pull request that leaves the queue unmerged is counted again, so an
agent can then hold three issues or more. Nothing is dropped for that: the issue in
progress pauses until the pull request is queued again, and no new one starts until
one issue is in hand. A branch built on the pull request is moved to its new head.
That move happens before the branch has a pull request, so the resulting-head review
of a rebase does not apply to it; its own pull request takes the whole review loop.

<a id="dec-3622-1"></a>

**DEC-3622.1. AGENTS.md is a map; the rules of a stage are in the stage's file.**
`AGENTS.md` keeps what holds at every stage, the reviewer's questions, the product
guardrails, and a table saying which file to read before which step. The rules for
issues, checks, reviews and merging moved, unchanged but for what
[DEC-3622.2](#dec-3622-2) changes, to `issues.md`,
`checks.md`, `review.md` and `merge.md` in `docs/workflow/`. Earlier entries that
say "AGENTS.md" for one of those rules mean the file it moved to.

*Why.* Every session and every subagent loads the whole of `AGENTS.md` at its
start, whatever it was started for. It had reached 507 lines, in 57 commits since
2026-09-20, and a rule for deleting a branch weighed as much as one for not
pushing to `master`. It is now a little over a hundred.

"Review guidelines" stays, although it is one stage's: Codex takes the
instructions for a review from that section of this file.

*The price.* A rule in another file is read only by an agent that follows the
table. So the rules that are costly to miss are in both places, in one line each.

Rejected: importing the four files from `CLAUDE.md`, which loads them all again;
and `.claude/rules/`, which one of the two agents used here does not read.

<a id="dec-3622-2"></a>

**DEC-3622.2. `git push` runs the quick checks CI starts with.** A clone turns it on
once, with `git config core.hooksPath .githooks`. `scripts/pre_push.py` then runs
the steps of the `lint` job that the changed paths need, and refuses the push if
one fails, if the working tree is not the commit, before the steps or after them,
or if the target is `master`.

- **The steps are read from `ci.yml`**, so there is no second list to keep. A step
  the script cannot read, down to a shell operator or a step's own `env:`, is an
  error and not a gap, and fails the script's test in that same job. CI refuses a warning
  through `RUSTFLAGS`; the hook tells `clippy` instead, since another `RUSTFLAGS`
  would rebuild every dependency each time a push and an ordinary build take turns.
- **`lint` gains one check**, `scripts/check_ignored_test_owners.py`: an `#[ignore]`
  test with no owner. The inventory in `quick` says so too, but only after it has
  compiled every test. This lists the tests from the sources, by the module reader
  the inventory already had for predicting the Windows build, and runs the inventory's
  own validation on them, all of it that needs no compiled list. It also counts: an `#[ignore]` written in a file and not met
  on the walk of the modules is an error, so a shape the reader does not know cannot
  pass for a test that is not there. The inventory stays the authority: the source
  list has 3,132 of the 3,182 registered cases, and the rest are made by macros it
  does not read.
- **A hook of Git, not of one agent**, because more than one kind of agent, and
  people, push here.

*Measured.* Of the last 22 failed pull request runs, 7 fail the hook on the branch
as it was pushed: 5 for an ignored test with no owner, 2 for
`local_gate_scope_test.py`. Three more failed in `lint` (`clippy` twice) only once
merged with `master`, which the hook does not see; the other 12 were tests and
checkouts. The check of owners passes on `master` and on seven merged heads of the
last 300. On a shared 12-core machine under load a push took about 10 seconds for
documentation, 45 to 105 with `clippy` up to date, and under 5 minutes with
nothing compiled.

*Limits.* The check of owners reads Rust by hand, and can refuse what it reads wrongly,
such as a test with the word `ignore` inside another attribute; #3625 has the design
that leaves those to the inventory. A hook has to be turned on, and `--no-verify`
passes it. Its steps are those of a Linux job, so it stays off on native Windows.
It saves a round with CI and proves nothing; CI and the merge group decide.

Rejected: running the tests that pin a change as well. Only the author knows which
they are, and a push would take as long as they do.

Rejected: looking for the names of new ignored tests in the changed files. It was
written first. It mistook a test left out of the Windows build for one with no
owner, and each fix for what it missed (a lost entry, one server of two, the same
name in two modules) was another case and not a rule.
