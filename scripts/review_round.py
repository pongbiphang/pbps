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
# The seven-round rule: from this round on a class of findings may be answered
# with a design issue the maintainer agreed to.
DESIGN_FROM = 7
PHASES = {"draft": "Draft may stop", "ready": "Ready phase qualifies"}


class Invalid(Exception):
    """An answer the table has no row for, or one not given."""


def text(value):
    """Whether `value` is evidence: a string with something in it. `None` and a
    number are not, though `str` would make them look so."""
    return isinstance(value, str) and bool(value.strip())


def among(value, known):
    """Whether `value` is one of the `known` names. A list or an object is not,
    and must not reach a dictionary lookup, which cannot hash it."""
    return isinstance(value, str) and value in known


def cell(value):
    """Free text as one cell of a Markdown table: a pipe or a line break in a
    title would otherwise shift or split the row that records the disposition."""
    return " ".join(str(value).replace("|", "\\|").split())


def computed(answers):
    """The score the table gives these answers, held between 1 and 10."""
    if not isinstance(answers, dict):
        raise Invalid("the answers are not an object")
    impact = answers.get("impact")
    if not among(impact, BASE):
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


def judged(round_, at=0):
    """Each finding of round number `at` as (finding, score, tier, answers),
    with the faults found in the round."""
    rows, faults = [], []
    if not isinstance(round_, dict):
        return rows, ["the round is not an object"]
    if not among(round_.get("phase"), PHASES):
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
        if not among(finding.get("priority"), PRIORITIES):
            faults.append(f"{title}: priority {finding.get('priority')!r} is not one of P0 to P3")
            continue
        try:
            value, answers = score(finding)
        except Invalid as error:
            faults.append(f"{title}: {error}")
            continue
        where = tier(finding, value)
        field, missing = EVIDENCE[where]
        if not text(finding.get(field)):
            if where != "fix" or not deferred_to_design(finding):
                faults.append(f"{title}: scored {value} ({where}) and {missing}")
            elif at < DESIGN_FROM:
                faults.append(
                    f"{title}: a design issue answers a finding to fix only from round {DESIGN_FROM} on"
                )
        rows.append((finding, value, where, answers))
    return rows, faults


def blocking(round_, at):
    """Whether a round found something that resets the count."""
    return any(
        where == "fix" or finding["priority"] in RESETS
        for finding, _, where, _ in judged(round_, at)[0]
    )


def faults_of(record):
    """Everything that makes the record incomplete, in the order of its rounds."""
    rounds = record.get("rounds")
    if not isinstance(rounds, list):
        # Absent is not empty: a misspelled key must not read as "no rounds yet".
        return ["the record gives no list of rounds"]
    faults = []
    for at, round_ in enumerate(rounds, 1):
        faults += [f"round {at}: {fault}" for fault in judged(round_, at)[1]]
        before = rounds[at - 2] if at > 1 else None
        if (
            isinstance(round_, dict) and round_.get("phase") == "ready"
            and isinstance(before, dict) and before.get("phase") == "ready"
            and blocking(before, at - 1)
        ):
            faults.append(
                f"round {at}: a ready review follows a ready review that found something to "
                "fix; the PR returns to draft first"
            )
    if not text(record.get("head")):
        faults.append("the record names no pushed head")
    return faults


def quiet(round_, head, at=0):
    """Whether a round counts toward stopping: on the head, nothing to fix."""
    if not isinstance(round_, dict) or round_.get("reviewed") != head:
        return False
    return not judged(round_, at)[1] and not blocking(round_, at)


def verdict(record):
    """The phase of the last round, whether it may stop, and why."""
    head, rounds = record.get("head"), record.get("rounds")
    last = rounds[-1] if isinstance(rounds, list) and rounds else None
    known = isinstance(last, dict) and among(last.get("phase"), PHASES)
    phase = last["phase"] if known else "draft"
    if faults_of(record):
        return phase, False, "the record is incomplete"
    if last is None:
        return phase, False, "no completed review"
    if not last["findings"] and last["reviewed"] == head:
        return phase, True, "the last review of the head has no findings"
    # Only the rounds of this phase, back to where it began.
    counted = 0
    for at in range(len(rounds), 0, -1):
        if rounds[at - 1]["phase"] != phase or not quiet(rounds[at - 1], head, at):
            break
        counted += 1
    why = f"consecutive {phase} reviews of the head with no P0, no P1 and nothing to fix"
    if counted >= STREAK:
        return phase, True, f"{STREAK} {why}"
    return phase, False, f"{counted} of {STREAK} {why}"


def table(round_, at=0):
    """The round's record, as the PR comment carries it."""
    rows, _ = judged(round_, at)
    lines = [
        f"**Reviewed commit:** {cell(round_.get('reviewed'))}",
        "",
        "| # | Priority | Finding | Answers | Score | Disposition |",
        "| --- | --- | --- | --- | ---: | --- |",
    ]
    for row, (finding, value, where, answers) in enumerate(rows, 1):
        said = [answers["impact"]] + [q.replace("_", " ") for q in ADJUST if answers[q]]
        if answers is not finding:
            said.append("the reviewer's")
        field, missing = EVIDENCE[where]
        given = finding.get(field)
        if text(given):
            shown = {
                "fix": f"Fixed in `{given}`.",
                "issue": f"Deferred: {given}.",
                "note": f"Not taken up: {given}",
            }[where]
        elif where == "fix" and deferred_to_design(finding) and at >= DESIGN_FROM:
            shown = (
                f"Answered with the design issue {finding['design_issue']}; "
                f"the maintainer agreed: {finding['maintainer_agreed']}"
            )
        else:
            shown = f"INCOMPLETE: {missing}."
        if answers is finding and finding.get("reviewer") is not None and text(
            finding.get("disagreement")
        ):
            shown += f" Against the reviewer's answers: {finding['disagreement']}"
        title = finding.get("title") if text(finding.get("title")) else "(untitled)"
        lines.append(
            f"| {row} | {finding['priority']} | {cell(title)} | {', '.join(said)} | {value} "
            f"| {cell(shown)} |"
        )
    findings = round_.get("findings")
    unscored = len(findings) - len(rows) if isinstance(findings, list) else 1
    if unscored:
        # Never "No findings" for a finding that could not be scored.
        lines.append(f"| | | INCOMPLETE: {unscored} not scored; see the faults. | | | |")
    elif not rows:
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
    faults = faults_of(record)
    if isinstance(rounds, list) and rounds and isinstance(rounds[-1], dict):
        print(table(rounds[-1], len(rounds)))
        print()
    phase, stop, why = verdict(record)
    print(f"{PHASES[phase]}: {'yes' if stop else 'no'} ({why}).")
    for fault in faults:
        print(f"review_round: {fault}", file=sys.stderr)
    return 2 if faults else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
