# AGENTS.md

Rules for coding agents in this repo. Reasons live in `docs/`.

## What this is

`pbps` (PongBiphang Schema) is declarative database schema version control.
Users declare the desired schema in YAML. The tool diffs it against the
database, generates change scripts, and applies them behind a risk gate:

- humans supply rename and drop intent, and git records it;
- every change is risk-classified;
- saved plans are pinned by checksum;
- state lives in the database itself.

Read before changing things:

- [docs/SPEC.md](docs/SPEC.md): the design. Read before changing the data
  model or adding a kind of change.
- [docs/DECISIONS.md](docs/DECISIONS.md): every non-obvious choice, and the
  topic files in `docs/decisions/`.
  - Add a new entry as `DEC-<issue>.<k>` at the end of its topic file, and add
    no row anywhere else.
  - Never renumber. Code comments cite these identifiers.
  - Look up the closed entries 1–543 in `docs/decisions/legacy-index.md`.
- [docs/PITFALLS.md](docs/PITFALLS.md): bugs shipped or nearly shipped, and
  the shapes they belong to.
- [docs/STATUS.md](docs/STATUS.md): phase, command surface, open items.
- [docs/ORDERING.md](docs/ORDERING.md): how a plan's order is decided. Read
  before adding a kind of change, a sort class or a reordering pass.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): crate boundaries and
  inviolable constraints. Read before changing crate responsibilities,
  dependencies, the model, or the dialect and driver boundaries.
- [docs/ADDING-AN-ENGINE.md](docs/ADDING-AN-ENGINE.md): step-by-step checklist
  for wiring a new engine, what checks each step, and what must be audited by
  hand.
- [docs/ADDING-A-FEATURE.md](docs/ADDING-A-FEATURE.md): step-by-step checklist
  for adding an optional engine capability, and what checks each step.
- `docs/ADR-*.md`: standalone decision records.

## Working here

- Write code, comments, docs, commit messages, issues and PR bodies in English.
- Fetch first. Cut every worktree from the latest `origin/master`, or from a
  queued head as "The issue loop" allows.
- Keep the notes of recurring background work (CI watches, check-ins)
  accurate. Stop the work when it is done.

## Taking an issue

- List open issues **and** open PRs first.
  - Confirm the issue is open and no PR carries it.
  - Name the other issues that touch the same code.
- Comment on the issue to claim it **before** starting.
- If it is a duplicate, blocked, wrong or already fixed, say so on the issue
  and stop.
- Treat the issue as the specification. Fix what it says, at the size it says.
- Work in a git worktree, never in the main checkout. Remove the worktree after
  merge.
- Record the issue and the hot files it will change (format versions,
  `schema_diff.rs` and the modules under `schema_diff/`, `plan.rs`, decision
  topic files) on the coordination board
  (`~/pbps-workers/board.md`) before starting. Do not start an issue whose hot
  files overlap one in progress; ask the coordinating session (DEC-2415.1).
  Overlap with a queued PR is no obstacle to an issue built on its head.
- Use one branch per issue, cut from `origin/master` (or from a queued head, as
  "The issue loop" allows), named `fix/issue-<n>-<slug>`.
- Push the issue branch without asking. Never push to `master` or to another
  issue's branch.
- Open the PR as a **draft**, with `Closes #<n>` in the body. Taking the issue
  is permission to open it. A PR that carries only part of an issue says
  `Part of #<n>`.
- Post `@codex review` as soon as the draft is open.

## PR size and design

- Keep production code at most 1,000 changed lines (additions plus deletions).
  - Up to about 1,200 is fine; state the reason in the PR body.
  - Past that, look for the missing general solution first. It usually makes
    the PR smaller.
  - Only when no generalisation exists, split along a real seam into several
    PRs of the same issue.
  - Never move scope to a follow-up issue to fit.
- Keep tests at about 1,000 changed lines. More is fine; state why.
- Measure with `python3 scripts/pr-size.py` and put both counts in the PR body.
  - Tests are `#[cfg(test)]` modules, `tests.rs`, `tests/`, fixtures, golden
    data and `scripts/*_test.py`.
  - `docs/` and Markdown count toward neither budget.
- Prefer modular, general solutions over code that handles each case
  separately.
  - Use one when an existing mechanism already fits, or when a pattern appears
    a third time.
  - Do not build a framework for a single case.

## Local checks

- **The merge group is the gate** (DEC-2861.1). It runs every job on the
  combined head, and no local run has to repeat it.
- Every push runs the **round gate**. All green, then push:
  - the two decision checks and the two raw-in-messages checks;
  - `fmt` and warning-free `clippy`;
  - the tests that pin the change or the round's fixes, live ones included
    when it is engine-facing. Choose them by name or module: an engine's whole
    live suite is the merge group's to run, whichever crate the diff touches
    (DEC-2861.2).
  - where the PR run does not execute what changed (a file, or one step of
    a workflow whose other jobs do run), whatever does execute it, run
    locally: the command of the omitted job or step, or the script itself
    where only a local run uses it (`scripts/live-tests-pg.sh`). Nothing
    else runs it before the queue. What cannot be run locally at all (a job of
    another platform such as `release-windows`, a step that needs the
    Actions context) is named in the PR body, with what was checked locally,
    as first run by the merge group.
  - A change that breaks something it did not touch is found by the PR run
    or, for the jobs the PR run omits, only by the merge group.
- A docs-only push runs only the two decision checks.
- **Sweep before a format version moves.** A PR that moves a format version
  finds every test that derives a version from the current one, the live
  suites included, and runs those.
- Before marking the PR ready, confirm the head merges cleanly with
  `origin/master`. Rebase a conflicting head first.
- The **full gate** is what CI runs:
  - every step of the `lint` and `quick` jobs in `.github/workflows/ci.yml`:
    the Python checks, `cargo fmt --all --check`, warning-free
    `cargo clippy --workspace --all-targets`, and
    `cargo test --workspace --all-targets --no-fail-fast`;
  - then `scripts/live-tests.sh` and `scripts/live-tests-pg.sh`, run directly
    or through the sharded driver (DEC-2357.1).
- **A local full gate is run in two cases, and in no other:**
  - to reproduce a merge-group failure;
  - on the fixed head, before re-queueing a PR that left the queue for its
    own defect, whether the queue ejected it or its owner took it out.
  - Both runs include the command of the job that failed, whatever the path
    scope says. Where that job cannot run on the local platform, its result
    on the fixed head comes from the PR run if the job runs there; if the PR
    run omits it, the PR records the failed run and the local checks that
    did run, and the new merge group is what verifies the fix: read that the
    step that failed ran there, since a green job can have skipped it, and
    record the fix as unverified if it did not.
  - The size of a change and an expected ejection are not cases.
  - The scoping, resume and rerun rules below are for such a run. The flake
    register's own rules (an open issue, the expiry) hold for every PR.
- **Scope the full gate by path** (DEC-2859.1). Run
  `python3 scripts/local_gate_scope.py --base origin/master --head HEAD` before
  a full gate.
  - `non-live` (exit 0) means every changed path is documentation, a workflow
    or a script no live run reads. Run the Python checks, `fmt`, `clippy` and
    `cargo test --workspace --all-targets --no-fail-fast`, and no live suite.
  - `full` (exit 1) is everything else: crates, manifests, live runners and
    their inputs, a path in no named class, and any ref the script cannot
    read. Run the full gate.
  - Put the JSON line in the PR body. The primary agent reruns it before
    enqueueing. The merge group still runs every job.
- **Complete a stopped gate; do not repeat it** (DEC-2553.1). When a sharded
  run stops on an infrastructure fault, or fails only on tests registered in
  `scripts/known-flakes.json` (DEC-2553.2), finish it on the same head with
  `scripts/live-shards.py --resume <previous-output>`.
  - It reruns only the names with no `ok` receipt, and the combined receipts
    must still equal `--list` exactly.
  - It refuses a different head tree or inputs digest, an unreadable or
    partial previous output, and any `FAILED` test that is not a registered,
    unexpired flake. Such a failure needs a fix and a new full gate.
  - A resume of a resume is supported: resume the latest output, which carries
    the whole chain, and a flake still counts at most twice per head across it.
  - Record both outputs' `summary.json` paths and the head tree in the PR.
- An unregistered failure may use `--resume ... --rerun-unregistered <names-file>`
  once per name per head (DEC-2651.1). Record isolated passes on `origin/master`
  and the PR tree, the complete module/fixture scope, and a tracking issue in
  the PR. Refuse a name whose scope the diff touches. A failed or interrupted
  targeted attempt requires a fix and a new full gate. Non-live Python checks
  use the same rule as whole checks with `--suite python`; see
  [the evidence format](docs/GATE-RERUN.md). Follow up with an ordinary register PR.
- Register a flake only for an open issue, with an expiry at most 30 days out.
  The register is read from `origin/master`, so an entry waives nothing in the
  PR that adds it. An expired entry is inactive; the check refuses it only in
  a PR that touches the register and in the nightly run.
- Use the Python version CI pins.
- A new `#[ignore]` test discovered on its owner's platform can use a covered
  target/module rule without a registry edit. Cross-platform discovery needs an
  exact legacy entry or an owner that runs on the discovering platform.
  For an uncovered module, add a unique rule to `scripts/ignored-test-rules.json`.
  Python-driven and child-helper owners retain legacy exact entries; see
  `docs/TEST-EXECUTION.md`.
- Never run two live suites against the same containers at once. Each makes
  the other fail, and the failure reads like a product bug.

## The review loop

- Push the round's fixes, check that the PR head is the commit you pushed, then
  post `@codex review` once. Never post it per commit.
- Always fix a P0 before the loop advances.
- **Score every finding by the table** (DEC-3297.1). Answer the questions of
  fact; `scripts/review_round.py` computes the score. Do not choose a number.
  - **Impact**, the highest that applies:

    | | Impact | Base |
    |---|---|---:|
    | A | A wrong result with no error: data lost or changed, a wrong recording, a check that passes when it should refuse, a security boundary crossed | 9 |
    | B | A valid plan or command refused, or a refusal the SPEC promises that is not made | 7 |
    | C | Wrong or misleading output, message or documented rule, with the right outcome still reachable | 5 |
    | D1 | Performance: a cost that grows with the user's data or schema, or one on the path every `plan` or `apply` takes | 6 |
    | D2 | A fixed small cost: one more query, a slower test, a rarely taken path | 4 |
    | E | Tidiness: naming, comments, test structure, dead code | 2 |

  - **Adjustments**, each a yes or no: no input a user can make today reaches
    it (−3); it needs a second unusual condition (−1); reaching it needs an
    input that is rare in itself (−2); this PR introduced it (+1); the user is
    left with no remedy (+1). The score stays within 1–10.
  - Where the reviewer answered the same questions, the higher score stands.
    Lower it only by writing which of the reviewer's answers is wrong, and
    why, in the round record.
- **The score decides what happens to the finding:**
  - **6 or more:** fix it in the PR.
  - **4 or 5:** open `gh issue create --label deferred-review` titled
    `review: ...`. Link the thread and name the fix and its test. Change
    nothing in the repo for it, and add no DECISIONS entry.
  - **3 or less:** open no issue. Write one line in the round record: the SPEC
    section or DECISIONS entry that made the choice, or why it is not worth
    doing.
  - The badge decides nothing here, except that a P0 is always fixed. In the
    counts below, a P1 resets the count whatever its tier.
- **Keep deferred issues few.**
  - Search the open issues first. A finding one already covers gets a comment
    there with the link, not a new issue.
  - Collect a PR's findings scored 4 or 5 in one issue, as a checklist.
- Triage your own findings the same way. Those scored below 6 never become
  extra scope on this PR.
- **Post the script's output as the round's record**, one PR comment per
  round. Give it the rounds of the current phase.
  - It refuses a record with an answer or a tier's evidence missing.
  - It prints how many reviews of the pushed head in a row left nothing to
    fix. It is a scorer, not a referee: read that count against the phase
    rules below, and do not claim a count it has not printed.
- On each fixed thread, reply "Fixed in `<sha>`. <what changed>. <which test
  pins it>." and nothing else.
- Resolve every thread you replied on, fixed or deferred alike.
- **Past seven completed review rounds (draft and ready together) without
  reaching the merge group, stop and classify.**
  - If the recent findings are one class (one mechanism on ever narrower
    inputs, or fixes that spawn their neighbours), stop patching.
  - Open a design issue: the problem, the root cause, the design and where it
    belongs, the cases it absorbs, and its acceptance tests.
  - Tell the maintainer. Answer the class's findings with that issue.
  - Still fix every P0. A class finding scored 6 or more is answered with the
    design issue only after the maintainer agrees (as #1366 was for #1346);
    the record names the issue and where they agreed.
  - Findings outside the class follow their scores.
- **Draft phase.** Stop after three consecutive completed reviews with no P0,
  no P1 and no finding scored 6 or more, or at the first completed review with
  no findings. Stop there: a fourth round is not allowed.
  - A P0, a P1 or a score of 6 or more resets the count.
  - Count a review only if its `Reviewed commit:` is the pushed head.
  - Never push a docs-only commit to move the count.
- **On stopping.** Kill the watch and post no more `@codex review`. Mark the
  PR ready.
  - Marking ready triggers the required code review. Wait for it.
  - A security review is optional. Its findings follow the same triage; its
    completion is not a gate.
- **Ready phase.**
  - A completed code review with no findings qualifies the PR for CI at once.
  - Otherwise obtain three consecutive completed code reviews with no P0, no
    P1 and no finding scored 6 or more. A P2 or P3 scored below 6 goes to its
    tier and does not reset the count.
  - The latest counted review must name the current pushed head.
  - A P0, a P1 or a score of 6 or more resets the count. Address it under the
    finding rules, move the PR back to draft, and resume the loop.
- Never add "one more round". More review is a new instruction.

## Review guidelines

For the reviewer. End every finding with one line of answers, so that its
worth is computed and not argued (DEC-3297.1):

    Answers: impact=<A|B|C|D1|D2|E>; unreachable=<yes|no>; second-condition=<yes|no>; rare-input=<yes|no>; introduced=<yes|no>; no-remedy=<yes|no>

- **impact** is the highest row of the table in "The review loop" that
  applies.
- **unreachable**: can no input a user can make today reach it, because the
  feature is not wired to any command yet? Say which command you checked.
- **second-condition**: does it need a second unusual condition, such as a
  concurrent writer, a hand-edited file or a failure in the middle?
- **rare-input**: does reaching it need an input that is rare in itself: two
  or more independent unusual conditions together, or a state the product's
  own commands do not produce? On a yes, name the input: the conditions, each
  in a few words. A yes without it is refused by `scripts/review_round.py`, and
  so is a yes for impact A with no remedy: silent loss with no way back is
  fixed however rare. It is separate from second-condition and both may be yes.
- **introduced**: did this change introduce it?
- **no-remedy**: is the user left with no way to get the right outcome?
- Answer from what you verified in the code or measured on the engine, and
  say which.
- Do not raise a finding you raised on an earlier commit of this change unless
  the code it concerns has changed. If you repeat one, say so.
- Keep the priority badge as you would give it. The answers do not replace it.

## CI and the merge queue

- **CI on a PR runs only when approved** (DEC-1017.1).
  - Every push starts a run that stops at `approval` (the `ci-approval`
    environment); the next push cancels it.
  - Do not approve during the review loop.
  - The primary agent approves exactly one run: the one on the current head,
    once the ready phase qualifies it, or once a rebase's resulting-head review
    does, or directly after a docs-only rebase.
  - Approve with `gh api repos/{owner}/{repo}/actions/runs/<run-id>/pending_deployments
    -X POST -F 'environment_ids[]=<id>' -f state=approved -f comment='review
    qualified'`, taking the id from `GET .../pending_deployments` on that run.
  - Merge-group, `master` and dispatched runs start by themselves.
- The PR run omits the jobs named in `PR_OMITTED` in
  `.github/workflows/ci.yml` (the live suites among them); the merge group
  runs them with every other job (DEC-1835.1). `master` runs
  nightly, not per merge (DEC-1836.1).
- The [ci-before-merge ruleset](https://github.com/pongbiphang/pbps/rules/22340053)
  uses `HEADGREEN`: required checks must pass on the combined merge-group head;
  entries below it can merge with that head without green runs at every level
  (DEC-2700.1). Read the ruleset for current queue limits.
- Wait for `ci-gate` by reading the run, not `check-runs`, which lists only the
  jobs created so far.
- Retry a transient failure with `gh run rerun <run-id>` (`--failed` for the
  failed jobs). Never use `gh workflow run ci.yml` for a PR: a dispatched run
  belongs to no PR, so the required check stays unsatisfied (DECISIONS 206).
- On red CI, fix it, push, and return to the loop as a draft.
- After an actual PR base edit (DEC-1457.1):
  - Refresh OPEN state, base, head, diff and review evidence.
  - When fresh CI is needed, add the `ci-retest` label (remove and re-add it if
    present). Check the reviewed head and intended base before and after.
  - Select the new PR-associated run. Its merge SHA must have the intended base
    and the reviewed head as parents, and every job must use it.
  - Require the complete PR job set and actual required-check admission. Never
    pick a run because it is newest or green, and never approve merely because
    a label was added.
- Before enqueueing, the primary agent independently verifies:
  - the issue-to-diff match and the architecture;
  - the round gate's evidence in the PR body: what ran, on which head;
  - where a local full gate is required, its scope (the
    `local_gate_scope.py` line, rerun) and its result on that head (for a
    resumed gate, both `summary.json` files and the head tree);
  - review counts and heads, and thread dispositions;
  - dependency order and required CI checks.
- Subagents never enqueue and never merge.
- Enqueue with `gh pr merge --merge`. Never pass `--delete-branch`: deleting
  the head before the merge closes the PR and drops it from the queue.
- A queued PR is not a merged one. Wait for the merge before cleanup.
- When a merge-group run that tested our head fails and the entry is still
  queued, read the failing job at once. If the failure is our PR's own
  defect, take the PR out of the queue yourself, so that it does not hold the
  entries behind it.
- If the queue ejects the PR, first identify the failing group ref/SHA and
  queue level/entry, whether that entry was ours, and whether its tested tree
  included our head (DEC-2700.1). **Read the failing job before re-queueing**;
  attribute the failure before calling it our PR's interaction, then say which
  case it was:
  - Once attributed to our PR, a reproducing failure or a test failing on
    its merits is a real interaction. Rebase and fix it (below); do not re-queue.
  - An infrastructure fault (the engine startup crashes `ci.yml` and
    docs/PITFALLS.md record) is transient. Re-queue.
  - A conflict is a rebase case.
  - A first failure in a merge-group-only job is read the same way.
- Never bypass the ruleset.
- Report at each merge:
  - the draft and ready review counts;
  - the qualifying route;
  - the merge commit;
  - every finding deferred to an issue.

## Rebasing

- Do not rebase because `master` moved. The queue builds the PR against
  current `master` and everything ahead of it (DECISIONS 502).
- Rebase onto current `master` only for:
  - a **conflict**, which the queue ejects;
  - an **interaction the merge group confirmed**: `master` changed something
    the branch calls.
- To finish a rebase:
  1. Fix what the rebase broke.
  2. Run the round gate, with the tests of what the rebase touched.
  3. Push with `git push --force-with-lease`.
  4. Obtain a completed code review whose `Reviewed commit:` is the resulting
     head.
  - Findings follow the same rules and scores.
  - After a P0, a P1 or a finding scored 6 or more, address it under those
    rules and get another review of the pushed head, whether or not the head
    moved: a P1 scored below 6 is deferred with no commit and still needs it.
  - Once a review of the pushed head has no P0, no P1 and no finding scored 6
    or more, approve the run on that head. The draft and ready three-review
    gates are not repeated.
- **Docs-only rebase** (DEC-2000.1): when every resolved conflict is in
  documentation and `git range-diff` shows the branch's own commits differ only
  in documentation:
  1. Run the two decision checks.
  2. Push with `--force-with-lease`.
  3. Approve the CI run on the resulting head.
  - No new review is needed.
  - A rebase for a merge-group interaction is never docs-only.

## Deleting a merged head branch

Follow DEC-1473.1 and DEC-1475.1; they define the evidence below.

- Confirm the PR merged; an ejected PR also leaves the queue.
- Record the operation window's start, then the parent ref, head and base.
- Scan every PR (`state=all`, all pages).
  - Record the closed ones that used the branch as their base.
  - Then list every open PR based on the branch, with its head and the diff
    expected after the parent's changes.
- For each open dependent, while the branch still exists:
  1. Change its base to the parent's base.
  2. Verify it is OPEN, has that base, has its recorded head, and shows the
     expected diff.
- Re-list dependents right before deletion. A new one passes the same checks.
- An unreadable or incomplete result is not an empty set. Keep the branch when
  any check fails.
- Delete only the owned remote head. Record the request and confirmation times;
  the window ends at confirmed deletion.
- After deletion:
  1. Scan all PRs again and re-read the recorded dependents by ID.
  2. Audit every base and state transition in the window for all of those PRs,
     whatever their age.
  - Snapshots, creation or update times cannot exclude an association in
    between.
  - Missing anchors, hidden history or ambiguous ordering stop cleanup. Do not
    wait or poll for a better snapshot.
- If a PR was associated with the branch in the window:
  - Preserve a closure only when it is proven deliberate, independent and
    strictly before the deletion request, and unchanged through the final read.
  - Otherwise it is a failed closeout, even if it is now closed.
  - Recover the exact owned ref with an atomic missing-ref lease.
  - Reopen only a PR proven closed by this deletion, or one a collaborator
    explicitly names.
  - Retarget and verify, then retry.
  - An unknown closure cause authorizes no PR mutation.
- Remove the local branch and worktree only after the window check passes.
- Each retargeted dependent still needs its own review and current-head CI
  before enqueueing (DEC-1228.1, DEC-1458.1).

## The issue loop

- Hold at most two issues per agent: one waiting on a gate or a review, and
  one in progress (DEC-2415.1).
- **Do not wait for the merge queue** (DEC-2415.2). A queued PR is not counted
  in the two, so the next issue can start as soon as the PR is queued.
  - Keep watching it. If it leaves the queue unmerged, it is counted again and
    comes first: pause the issue in progress until the PR is queued again. The
    count may pass two that way; drop nothing for it, and start no issue until
    it is back to one. Take several such PRs in the order they were queued.
- Start an issue beside another only when the two are independent, or when it
  is built on the head of a queued PR. Never build on any other unmerged head.
- **Building on a queued head** (DEC-2415.2):
  - Cut the branch from that head, and only from the head of a PR that is
    itself based on `master` and in the queue: one level, no chain.
  - Open its PR, against `master`, only after the queued PR has merged. The
    queue merges with a merge commit, so the diff is then the issue's own and
    no rebase is needed.
  - If the queued PR gets a new head, move the branch onto it with
    `git rebase --onto <new head> <old head>` before going on. "Rebasing" does
    not apply to that move: the branch has no PR and no review to renew. Its PR
    goes through the whole review loop when it opens.
- Take a next issue only when the user asked for a continuous or multi-wave
  loop.
- The nightly `master` run is not a gate. Read a red one before calling it a
  regression:
  - A test failing on its merits is the next task.
  - An engine startup crash is not; re-run it on the same tree to tell which.
- When a merge touches `Cargo.toml`, `Cargo.lock`, `deny.toml` or the audit
  workflow, wait for the dependency audit on `master`. A red audit is the next
  task.

## How to be right here

- **Measure against a real engine before believing yourself.** Run any
  question about what SQL Server or PostgreSQL does on that engine.
- **Revert each fix and watch its new test fail** before keeping the fix.
  Restore from a copy, never with `git checkout` on a file with uncommitted
  work.
- **Sweep every call site for the shape you just fixed** before pushing.
- **When you remove the reason for an ordering or check**, update every caller
  that relied on it.
- **Treat absent, empty and unreadable as three different things.** Never let
  an error or a hidden object read as "nothing there".
- Make a failure *unrepresentable* rather than handling it.

## Product guardrails (SPEC 14.3)

Refuse these shortcuts and point here. Each bypasses the typed plan, the
checksum, recorded human intent, or the git audit trail.

- **No `push`.** `plan` then `apply --plan` stays two steps.
- **Rename suggestions, never rename decisions.** No non-interactive flag
  supplies identity intent.
- **`revert`, not rollback.** Apply a historical state as a new forward plan
  through the ordinary gate.
- **No policy SaaS.** Policies and reports are files or stdout, air-gapped.
- **One source of truth for the declarations.** No ORM-model loaders.
- **No plugin execution engine.** Nothing runs between "plan approved" and
  "statements executed".

## Writing conventions

- Write comments that explain **why**, especially why not the obvious approach.
- Name tests after the property (`column_order_does_not_affect_equality`, not
  `test_eq`).
- Give every test module **negative cases**.
- Use conventional commits; explain the trade-offs in the body.
- Use **LF everywhere** (see `.gitattributes`).
- Follow [SPEC §4.3](docs/SPEC.md#43-format-rules) and
  [YAML and file-format traps](docs/PITFALLS.md#yaml-and-file-format-traps)
  for the loader's format rules.
