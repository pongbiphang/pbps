# Taking and running issues

Read before taking an issue, starting a second one, or sizing a pull request.
[AGENTS.md](../../AGENTS.md) is the map.

## Taking an issue

- List open issues **and** open PRs first.
  - Confirm the issue is open and no PR carries it.
  - Name the other issues that touch the same code.
- Comment on the issue to claim it **before** starting.
- If it is a duplicate, blocked, wrong or already fixed, say so on the issue
  and stop.
- Treat the issue as the specification. Fix what it says, at the size it says.
- Fetch first. Work in a git worktree, never in the main checkout. Cut it from
  the latest `origin/master`, or from a queued head as "The issue loop" allows.
  Remove the worktree after merge.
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
    `git rebase --onto <new head> <old head>` before going on.
    ["Rebasing"](merge.md#rebasing) does not apply to that move: the branch has
    no PR and no review to renew. Its PR goes through the whole review loop when
    it opens.
- Take a next issue only when the user asked for a continuous or multi-wave
  loop.
- The nightly `master` run is not a gate. Read a red one before calling it a
  regression:
  - A test failing on its merits is the next task.
  - An engine startup crash is not; re-run it on the same tree to tell which.
- When a merge touches `Cargo.toml`, `Cargo.lock`, `deny.toml` or the audit
  workflow, wait for the dependency audit on `master`. A red audit is the next
  task.
