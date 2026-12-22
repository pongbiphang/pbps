# The review loop

Read before asking for a review or answering one. What the reviewer is asked is in
"Review guidelines" in [AGENTS.md](../../AGENTS.md#review-guidelines).

## Rounds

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
