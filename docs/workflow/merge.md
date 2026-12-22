# CI, the merge queue and closing out

Read before approving a CI run, enqueueing, rebasing, or deleting a merged branch.
[AGENTS.md](../../AGENTS.md) is the map.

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
