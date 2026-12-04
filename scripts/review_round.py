#!/usr/bin/env python3
"""Score review findings by a table, and say whether the draft phase may stop.

The agent that handles a review gains from a low score: the loop ends sooner and
nothing is fixed. So it does not choose a number. It answers questions of fact
about each finding, and this script turns the answers into the score, the tier
and the stop verdict (DEC-3297.1). A wrong answer can be pointed at; a low
number cannot.

Input: a JSON file of every round so far.

    {"head": "<pushed head>",
     "rounds": [{"reviewed": "<commit>", "findings": [{
         "title": "...", "priority": "P2",
         "impact": "A|B|C|D1|D2|E",
         "unreachable": false, "second_condition": false,
         "introduced": true, "no_remedy": false,
         "reviewer": {"impact": "...", ...},      # the reviewer's answers
         "disagreement": "which answer is wrong, and why",
         "fixed_in": "<commit>", "issue": "#123", "reason": "..."}]}]}

Output: the last round's record table and the verdict. Exit 0 when the record
is complete, 2 when it is not (each fault named), 1 on a usage error.
"""

import json
import sys

# The highest impact that applies.
BASE = {
    "A": 9,   # a wrong result with no error
    "B": 7,   # a valid plan refused, or a promised refusal not made
    "C": 5,   # wrong or misleading output, the right outcome still reachable
    "D1": 6,  # a cost that grows with the user's data, or on every plan/apply
    "D2": 4,  # a fixed small cost
    "E": 2,   # tidiness
}
ADJUST = {"unreachable": -3, "second_condition": -1, "introduced": 1, "no_remedy": 1}
FIX_FROM = 6    # fixed in the PR, and resets the draft count
ISSUE_FROM = 4  # a deferred-review issue; below it, one line in the record
ALWAYS_FIXED = "P0"
# A P1 resets the draft count whatever it scores; its tier is still the score's.
RESETS = ("P0", "P1")
STREAK = 3


class Invalid(Exception):
    """An answer the table has no row for."""


def computed(answers):
    """The score the table gives these answers, held between 1 and 10."""
    impact = answers.get("impact")
    if impact not in BASE:
        raise Invalid(f"impact {impact!r} is not one of {', '.join(BASE)}")
    score = BASE[impact]
    for question, by in ADJUST.items():
        value = answers.get(question, False)
        if not isinstance(value, bool):
            raise Invalid(f"{question} must be true or false, not {value!r}")
        score += by if value else 0
    return max(1, min(10, score))


def score(finding):
    """The finding's score and any fault in how it was reached.

    The reviewer answers the same questions, and the higher score stands. The
    handling agent lowers it only by saying which answer is wrong.
    """
    own = computed(finding)
    reviewer = finding.get("reviewer")
    if reviewer is None:
        return own, None
    theirs = computed(reviewer)
    if own >= theirs:
        return own, None
    if str(finding.get("disagreement", "")).strip():
        return own, None
    return theirs, f"scored {own} against the reviewer's {theirs} with no stated disagreement"


def tier(finding, value):
    if finding.get("priority") == ALWAYS_FIXED or value >= FIX_FROM:
        return "fix"
    return "issue" if value >= ISSUE_FROM else "note"


# What each tier has to show before the round is complete.
EVIDENCE = {
    "fix": ("fixed_in", "names no fixing commit"),
    "issue": ("issue", "names no issue"),
    "note": ("reason", "gives no reason"),
}


def judged(round_):
    """Each finding of a round as (finding, score, tier), with the faults found."""
    rows, faults = [], []
    for finding in round_.get("findings", []):
        title = finding.get("title", "(untitled)")
        try:
            value, fault = score(finding)
        except Invalid as error:
            faults.append(f"{title}: {error}")
            continue
        if fault:
            faults.append(f"{title}: {fault}")
        where = tier(finding, value)
        field, missing = EVIDENCE[where]
        if not str(finding.get(field, "")).strip():
            faults.append(f"{title}: scored {value} ({where}) and {missing}")
        rows.append((finding, value, where))
    return rows, faults


def quiet(round_, head):
    """Whether a round counts toward stopping: on the head, nothing to fix."""
    if round_.get("reviewed") != head:
        return False
    rows, faults = judged(round_)
    return not faults and all(
        where != "fix" and finding.get("priority") not in RESETS for finding, _, where in rows
    )


def may_stop(record):
    """Whether the draft phase may stop, and why."""
    head, rounds = record.get("head"), record.get("rounds", [])
    if not rounds:
        return False, "no completed review"
    last = rounds[-1]
    if last.get("reviewed") == head and not last.get("findings"):
        return True, "the last review of the head has no findings"
    recent = rounds[-STREAK:]
    if len(recent) == STREAK and all(quiet(r, head) for r in recent):
        return True, f"{STREAK} consecutive reviews of the head with no P0, no P1 and nothing to fix"
    counted = 0
    for round_ in reversed(rounds):
        if not quiet(round_, head):
            break
        counted += 1
    return False, f"{counted} of {STREAK} consecutive reviews of the head with no P0, no P1 and nothing to fix"


def table(round_):
    """The round's record, as the PR comment carries it."""
    rows, _ = judged(round_)
    lines = [
        f"**Reviewed commit:** {round_.get('reviewed')}",
        "",
        "| # | Priority | Finding | Answers | Score | Disposition |",
        "| --- | --- | --- | --- | ---: | --- |",
    ]
    for at, (finding, value, where) in enumerate(rows, 1):
        said = [finding["impact"]] + [q.replace("_", " ") for q in ADJUST if finding.get(q)]
        shown = {
            "fix": f"Fixed in `{finding.get('fixed_in', '?')}`.",
            "issue": f"Deferred: {finding.get('issue', '?')}.",
            "note": f"Not taken up: {finding.get('reason', '?')}",
        }[where]
        if str(finding.get("disagreement", "")).strip():
            shown += f" Against the reviewer's answers: {finding['disagreement']}"
        lines.append(
            f"| {at} | {finding.get('priority', '?')} | {finding.get('title', '(untitled)')} "
            f"| {', '.join(said)} | {value} | {shown} |"
        )
    if not rows:
        lines.append("| | | No findings. | | | |")
    return "\n".join(lines)


def main(argv):
    if len(argv) != 2:
        print(__doc__, file=sys.stderr)
        return 1
    try:
        with open(argv[1], encoding="utf-8") as source:
            record = json.load(source)
    except (OSError, ValueError) as error:
        print(f"review_round: cannot read {argv[1]}: {error}", file=sys.stderr)
        return 1
    rounds = record.get("rounds", [])
    faults = [f"round {at}: {fault}" for at, r in enumerate(rounds, 1) for fault in judged(r)[1]]
    if rounds:
        print(table(rounds[-1]))
        print()
    stop, why = may_stop(record)
    print(f"Draft may stop: {'yes' if stop else 'no'} ({why}).")
    for fault in faults:
        print(f"review_round: {fault}", file=sys.stderr)
    return 2 if faults else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
