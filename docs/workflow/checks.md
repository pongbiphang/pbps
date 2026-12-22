# Local checks

Read before running a check or pushing. [AGENTS.md](../../AGENTS.md) is the map.

## The gates

- **The merge group is the gate** (DEC-2861.1). It runs every job on the
  combined head, and no local run has to repeat it.
- Every push runs the **round gate**, all green:
  - `git push` runs the mechanical part itself (DEC-3622.2): the steps of CI's
    `lint` job that the changed paths need, `fmt`, warning-free `clippy` and the
    owners of new `#[ignore]` tests among them.
    - Enable it once per clone: `git config core.hooksPath .githooks`. It needs
      Python 3.12 or later, Node with npm, and the Rust toolchain.
    - The steps are those of a Linux job, and WSL2 runs them. None has been run on
      native Windows: leave the hook off there, and run `fmt`, `clippy`, the two
      decision checks and the two raw-in-messages checks by hand.
    - Do not run those steps by hand as well. `git push --dry-run` runs them
      without pushing. Give either command a timeout of ten minutes.
    - Read that they ran: `pre-push: <n> of the <m> steps`. With nothing to push,
      because the remote branch is already at `HEAD`, either command runs none of
      them and still succeeds.
    - Fix what it refuses. Use `--no-verify` only for a refusal shown to be
      wrong, with nothing else refused, and say so in the PR body.
  - before it, run the tests that pin the change or the round's fixes, live ones
    included when it is engine-facing. Choose them by name or module: an engine's
    whole live suite is the merge group's to run, whichever crate the diff
    touches (DEC-2861.2).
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
- A docs-only push runs only the two decision checks, which the hook does.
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
  [the evidence format](../GATE-RERUN.md). Follow up with an ordinary register PR.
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
