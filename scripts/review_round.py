#!/usr/bin/env python3
"""Score review findings by a table, and say whether the phase may stop.

The agent that handles a review gains from a low score: the loop ends sooner and
nothing is fixed. So it does not choose a number. It answers questions of fact
about each finding, and this script turns the answers into the score, the tier
and the stop verdict (DEC-3297.1). A wrong answer can be pointed at; a low
number cannot.

Input: a JSON file of every round so far.

    {"head": "<pushed head>",
     "rounds": [{"phase": "draft|ready", "reviewed": "<commit>", "findings": [{
         "title": "...", "priority": "P0|P1|P2|P3",
         "impact": "A|B|C|D1|D2|E",
         "unreachable": false, "second_condition": false,
         "introduced": true, "no_remedy": false,
         "reviewer": {"impact": "...", ...},      # the reviewer's answers
         "disagreement": "which answer is wrong, and why",
         "fixed_in": "<commit>", "issue": "#123", "reason": "...",
         "design_issue": "#456", "maintainer_agreed": "where they said so"}]}]}

Every answer is given: one left out is not a "no". Output: the last round's
record table and the verdict for its phase. Exit 0 when the record is
complete, 2 when it is not (each fault named, and the verdict is "no"), 1 on a
usage error.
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
FIX_FROM = 6    # fixed in the PR, and resets the count
ISSUE_FROM = 4  # a deferred-review issue; below it, one line in the record
PRIORITIES = ("P0", "P1", "P2", "P3")
ALWAYS_FIXED = "P0"
# A P1 resets the count whatever it scores; its tier is still the score's.
RESETS = ("P0", "P1")
STREAK = 3
PHASES = {"draft": "Draft may stop", "ready": "Ready phase qualifies"}


class Invalid(Exception):
    """An answer the table has no row for, or one not given."""


def text(value):
    """Whether `value` is evidence: a string with something in it. `None` and a
    number are not, though `str` would make them look so."""
    return isinstance(value, str) and bool(value.strip())


def computed(answers):
    """The score the table gives these answers, held between 1 and 10."""
    if not isinstance(answers, dict):
        raise Invalid("the answers are not an object")
    impact = answers.get("impact")
    if impact not in BASE:
        raise Invalid(f"impact {impact!r} is not one of {', '.join(BASE)}")
    score = BASE[impact]
    for question, by in ADJUST.items():
        # An unanswered question is not a verified "no".
        if question not in answers:
            raise Invalid(f"{question} is not answered")
        value = answers[question]
        if not isinstance(value, bool):
            raise Invalid(f"{question} must be true or false, not {value!r}")
        score += by if value else 0
    return max(1, min(10, score))


def score(finding):
    """The finding's score, and the answers that gave it.

    The reviewer answers the same questions, and the higher score stands. The
    handling agent lowers it only by saying which answer is wrong.
    """
    own = computed(finding)
    reviewer = finding.get("reviewer")
    if reviewer is None:
        return own, finding
    theirs = computed(reviewer)
    if own >= theirs or text(finding.get("disagreement")):
        return own, finding
    return theirs, reviewer


def tier(finding, value):
    if finding.get("priority") == ALWAYS_FIXED or value >= FIX_FROM:
        return "fix"
    return "issue" if value >= ISSUE_FROM else "note"


def deferred_to_design(finding):
    """Whether a finding to fix is answered with a design issue instead, which
    the seven-round rule allows once the maintainer agrees, and never for a P0."""
    return (
        finding.get("priority") != ALWAYS_FIXED
        and text(finding.get("design_issue"))
        and text(finding.get("maintainer_agreed"))
    )


# What each tier has to show before the round is complete.
EVIDENCE = {
    "fix": ("fixed_in", "names no fixing commit"),
    "issue": ("issue", "names no issue"),
    "note": ("reason", "gives no reason"),
}


def judged(round_):
    """Each finding of a round as (finding, score, tier, answers), with the
    faults found in the round."""
    rows, faults = [], []
    if not isinstance(round_, dict):
        return rows, ["the round is not an object"]
    if round_.get("phase") not in PHASES:
        faults.append(f"phase {round_.get('phase')!r} is not one of {', '.join(PHASES)}")
    if not text(round_.get("reviewed")):
        faults.append("names no reviewed commit")
    findings = round_.get("findings")
    if not isinstance(findings, list):
        # A review with nothing found says so with an empty list.
        return rows, faults + ["gives no list of findings"]
    for finding in findings:
        if not isinstance(finding, dict):
            faults.append("a finding is not an object")
            continue
        title = finding.get("title") if text(finding.get("title")) else "(untitled)"
        if finding.get("priority") not in PRIORITIES:
            faults.append(f"{title}: priority {finding.get('priority')!r} is not one of P0 to P3")
            continue
        try:
            value, answers = score(finding)
        except Invalid as error:
            faults.append(f"{title}: {error}")
            continue
        where = tier(finding, value)
        field, missing = EVIDENCE[where]
        shown = text(finding.get(field)) or (where == "fix" and deferred_to_design(finding))
        if not shown:
            faults.append(f"{title}: scored {value} ({where}) and {missing}")
        rows.append((finding, value, where, answers))
    return rows, faults


def quiet(round_, head):
    """Whether a round counts toward stopping: on the head, nothing to fix."""
    if not isinstance(round_, dict) or round_.get("reviewed") != head:
        return False
    rows, faults = judged(round_)
    return not faults and all(
        where != "fix" and finding.get("priority") not in RESETS
        for finding, _, where, _ in rows
    )


def verdict(record):
    """The phase of the last round, whether it may stop, and why."""
    head, rounds = record.get("head"), record.get("rounds")
    if not isinstance(rounds, list) or not rounds:
        return "draft", False, "no completed review"
    last = rounds[-1] if isinstance(rounds[-1], dict) else {}
    phase = last.get("phase") if last.get("phase") in PHASES else "draft"
    if not text(head):
        return phase, False, "the record names no pushed head"
    if any(judged(round_)[1] for round_ in rounds):
        return phase, False, "the record is incomplete"
    if not last["findings"] and last["reviewed"] == head:
        return phase, True, "the last review of the head has no findings"
    # Only the rounds of this phase, back to where it began.
    counted = 0
    for round_ in reversed(rounds):
        if round_["phase"] != phase or not quiet(round_, head):
            break
        counted += 1
    why = f"consecutive {phase} reviews of the head with no P0, no P1 and nothing to fix"
    if counted >= STREAK:
        return phase, True, f"{STREAK} {why}"
    return phase, False, f"{counted} of {STREAK} {why}"


def table(round_):
    """The round's record, as the PR comment carries it."""
    rows, _ = judged(round_)
    lines = [
        f"**Reviewed commit:** {round_.get('reviewed')}",
        "",
        "| # | Priority | Finding | Answers | Score | Disposition |",
        "| --- | --- | --- | --- | ---: | --- |",
    ]
    for at, (finding, value, where, answers) in enumerate(rows, 1):
        said = [answers["impact"]] + [q.replace("_", " ") for q in ADJUST if answers[q]]
        if answers is not finding:
            said.append("the reviewer's")
        if where == "fix" and not text(finding.get("fixed_in")) and deferred_to_design(finding):
            shown = (
                f"Answered with the design issue {finding['design_issue']}; "
                f"the maintainer agreed: {finding['maintainer_agreed']}"
            )
        else:
            field, missing = EVIDENCE[where]
            given = finding.get(field)
            shown = {
                "fix": f"Fixed in `{given}`.",
                "issue": f"Deferred: {given}.",
                "note": f"Not taken up: {given}",
            }[where] if text(given) else f"INCOMPLETE: {missing}."
        if answers is finding and finding.get("reviewer") is not None and text(
            finding.get("disagreement")
        ):
            shown += f" Against the reviewer's answers: {finding['disagreement']}"
        title = finding.get("title") if text(finding.get("title")) else "(untitled)"
        lines.append(
            f"| {at} | {finding['priority']} | {title} | {', '.join(said)} | {value} | {shown} |"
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
    if not isinstance(record, dict):
        print(f"review_round: {argv[1]} is not a JSON object", file=sys.stderr)
        return 1
    rounds = record.get("rounds")
    rounds = rounds if isinstance(rounds, list) else []
    faults = [f"round {at}: {fault}" for at, r in enumerate(rounds, 1) for fault in judged(r)[1]]
    if not text(record.get("head")):
        faults.append("the record names no pushed head")
    if rounds and isinstance(rounds[-1], dict):
        print(table(rounds[-1]))
        print()
    phase, stop, why = verdict(record)
    print(f"{PHASES[phase]}: {'yes' if stop else 'no'} ({why}).")
    for fault in faults:
        print(f"review_round: {fault}", file=sys.stderr)
    return 2 if faults else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
