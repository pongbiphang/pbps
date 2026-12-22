# AGENTS.md

The map for coding agents in this repo, and the rules that hold at every stage.
The detail of a stage is in its file under `docs/workflow/`; reasons live in
`docs/`. Put a new rule in the file of its stage, not here (DEC-3622.1).

## What this is

`pbps` (PongBiphang Schema) is declarative database schema version control.
Users declare the desired schema in YAML; the tool diffs it against the database,
generates change scripts and applies them behind a risk gate. Humans supply
rename and drop intent, and git records it. Every change is risk-classified,
saved plans are pinned by checksum, and state lives in the database itself.

## Read the file before you start

| Before you | Read |
|---|---|
| take an issue, start a second one, size a PR | [docs/workflow/issues.md](docs/workflow/issues.md) |
| run a check, or push | [docs/workflow/checks.md](docs/workflow/checks.md) |
| ask for a review, or answer one | [docs/workflow/review.md](docs/workflow/review.md) |
| approve CI, enqueue, rebase, delete a branch | [docs/workflow/merge.md](docs/workflow/merge.md) |
| change the data model, or add a kind of change | [docs/SPEC.md](docs/SPEC.md), the design |
| add a kind of change, a sort class or a reordering pass | [docs/ORDERING.md](docs/ORDERING.md), how a plan's order is decided |
| change a crate's role, a dependency, the model, or the dialect and driver boundaries | [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) |
| add an engine, or an optional engine capability | [docs/ADDING-AN-ENGINE.md](docs/ADDING-AN-ENGINE.md), [docs/ADDING-A-FEATURE.md](docs/ADDING-A-FEATURE.md) |
| make or question a non-obvious choice | [docs/DECISIONS.md](docs/DECISIONS.md) and `docs/decisions/`; `docs/ADR-*.md` |
| fix a bug | [docs/PITFALLS.md](docs/PITFALLS.md): bugs shipped or nearly shipped, and their shapes |
| ask what exists, or what is open | [docs/STATUS.md](docs/STATUS.md) |

A decision entry is `DEC-<issue>.<k>`, added at the end of its topic file and
nowhere else. Never renumber: code comments cite them. Entries 1–543 are closed;
look them up in `docs/decisions/legacy-index.md`.

## At every stage

- Write code, comments, docs, commits, issues and PR bodies in English.
- Work in a worktree, never in the main checkout. Cut it from a fresh
  `origin/master`, or from a queued head as `docs/workflow/issues.md` allows.
- Claim the issue before starting it, and fix what it says at the size it says.
- Once per clone, run `git config core.hooksPath .githooks`: `git push` then runs
  the quick checks CI starts with, and refuses what CI would.
- Open the PR as a draft. Do not approve its CI run during the review loop.
- Always fix a P0. Every other finding is scored by the table, not by judgement.
- Subagents never enqueue and never merge. Never push to `master`, bypass the
  ruleset, or pass `--delete-branch` to `gh pr merge`.
- Never run two live suites against the same containers at once.
- Keep the notes of background work (CI watches, check-ins) accurate, and stop
  the work when it is done.

## Review guidelines

For the reviewer. End every finding with one line of answers, so that its worth
is computed and not argued (DEC-3297.1):

    Answers: impact=<A|B|C|D1|D2|E>; unreachable=<yes|no>; second-condition=<yes|no>; rare-input=<yes|no>; introduced=<yes|no>; no-remedy=<yes|no>

- **impact**: the highest row that applies of the table in
  [docs/workflow/review.md](docs/workflow/review.md#rounds).
- **unreachable**: can no input a user can make today reach it, because the
  feature is not wired to any command yet? Say which command you checked.
- **second-condition**: does it need a second unusual condition, such as a
  concurrent writer, a hand-edited file or a failure in the middle?
- **rare-input**: does reaching it need an input that is rare in itself: two or
  more independent unusual conditions together, or a state the product's own
  commands do not produce? On a yes, name the conditions, each in a few words;
  `scripts/review_round.py` refuses a yes without them, and a yes for impact A
  with no remedy: silent loss with no way back is fixed however rare. It is
  separate from second-condition; both may be yes.
- **introduced**: did this change introduce it?
- **no-remedy**: is the user left with no way to get the right outcome?
- Answer from what you verified in the code or measured on the engine; say which.
- Do not repeat a finding from an earlier commit of this change unless its code
  has changed. If you repeat one, say so.
- Keep the priority badge as you would give it. The answers do not replace it.

## How to be right here

- **Measure against a real engine before believing yourself.** Run any question
  about what SQL Server or PostgreSQL does on that engine.
- **Revert each fix and watch its new test fail** before keeping the fix. Restore
  from a copy, never with `git checkout` on a file with uncommitted work.
- **Sweep every call site for the shape you just fixed** before pushing.
- **When you remove the reason for an ordering or check**, update every caller
  that relied on it.
- **Treat absent, empty and unreadable as three different things.** Never let an
  error or a hidden object read as "nothing there".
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

- Comments explain **why**, especially why not the obvious approach.
- Name tests after the property (`column_order_does_not_affect_equality`, not
  `test_eq`), and give every test module **negative cases**.
- Use conventional commits; explain the trade-offs in the body.
- Use **LF everywhere** (see `.gitattributes`).
- For the loader's format rules, follow [SPEC §4.3](docs/SPEC.md#43-format-rules)
  and [YAML and file-format traps](docs/PITFALLS.md#yaml-and-file-format-traps).
