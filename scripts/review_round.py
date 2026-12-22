#!/usr/bin/env python3
"""Score review findings by a table, and count the reviews with nothing to fix.

The agent that handles a review gains from a low score: the loop ends sooner and
nothing is fixed. So it does not choose a number. It answers questions of fact
about each finding, and this script turns the answers into the score and the
tier (DEC-3297.1). A wrong answer can be pointed at; a low number cannot.

It is a scorer, not a referee. It does not know the phases of the review loop,
their order, or how many quiet reviews each needs: docs/workflow/review.md says
that, and the agent reads the count printed here against it. Give it the rounds of the
current phase only.

Input: a JSON file.

    {"head": "<pushed head, full id>",
     "rounds": [{"reviewed": "<commit, full id>", "findings": [{
         "title": "...", "priority": "P0|P1|P2|P3",
         "impact": "A|B|C|D1|D2|E",
         "unreachable": false, "second_condition": false,
         "rare_input": false, "rare_input_named": "the conditions, each in a few words",
         "introduced": true, "no_remedy": false,
         "reviewer": {"impact": "...", ...},      # the reviewer's answers
         "disagreement": "which answer is wrong, and why",
         "fixed_in": "<commit, 7 to 40 hex digits>", "issue": "#123", "reason": "...",
         "design_issue": "#456", "maintainer_agreed": "where they said so"}]}]}

Every answer and a title are given: an answer left out is not a "no", except `rare_input`,
which a record written before that question existed does not have and which then scores as
"no". A "yes" to it names the input in `rare_input_named`, and is refused for impact A with
no remedy. Output: the last round's
record table, and the number of consecutive reviews of the pushed head, ending
with the last, that left nothing to fix. Exit 0 when the record is complete, 2
when it is not (each fault named, and no count is given), 1 on a usage error.
"""

import json
import re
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
ADJUST = {
    "unreachable": -3,
    "second_condition": -1,
    "rare_input": -2,  # the input is rare in itself (DEC-3450.1)
    "introduced": 1,
    "no_remedy": 1,
}
# Answers a record may leave out, read as "no": records written before the
# question was asked have none, and must score as they always did.
OPTIONAL = ("rare_input",)
FIX_FROM = 6    # fixed in the PR, and resets the count
ISSUE_FROM = 4  # a deferred-review issue; below it, one line in the record
PRIORITIES = ("P0", "P1", "P2", "P3")
ALWAYS_FIXED = "P0"
# A P1 resets the count whatever it scores; its tier is still the score's.
RESETS = ("P0", "P1")


class Invalid(Exception):
    """An answer the table has no row for, or one not given."""


def text(value):
    """Whether `value` is evidence: a string with something in it. `None` and a
    number are not, though `str` would make them look so."""
    return isinstance(value, str) and bool(value.strip())


def commit(value):
    """Whether `value` is a full commit id. An abbreviation would not compare
    equal to the head it names, and a ref such as HEAD names no one commit."""
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{40}", value) is not None


def among(value, known):
    """Whether `value` is one of the `known` names. A list or an object is not,
    and must not reach a dictionary lookup, which cannot hash it."""
    return isinstance(value, str) and value in known


def cell(value):
    """Free text as one cell of a Markdown table: a pipe or a line break in a
    title would otherwise shift or split the row that records the disposition."""
    return " ".join(str(value).replace("|", "\\|").split())


def evidence(name):
    """The named input as a Markdown code span, which shows it as written.

    The input is evidence: a stored `<!-- generated -->` marker, a tag or an
    entity must reach the reader as typed, and in a code span they do (the text
    of a span is literal). The fence is one backtick longer than the longest
    run in the name, so no run inside it can close the span, and a name that
    starts or ends with a backtick is padded with a space on each side, which
    CommonMark strips. Whitespace is collapsed and a pipe escaped as `cell()`
    does; the table reads `\\|` inside a span as a pipe."""
    flat = " ".join(str(name).split())
    longest = max((len(run) for run in re.findall("`+", flat)), default=0)
    fence = "`" * (longest + 1)
    pad = " " if flat.startswith("`") or flat.endswith("`") else ""
    body = flat.replace("|", "\\|")
    return f"{fence}{pad}{body}{pad}{fence}"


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
        if question not in answers and question not in OPTIONAL:
            raise Invalid(f"{question} is not answered")
        value = answers.get(question, False)
        if not isinstance(value, bool):
            raise Invalid(f"{question} must be true or false, not {value!r}")
        score += by if value else 0
    if answers.get("rare_input"):
        # Rarity is a reason to defer a finding, never to leave one that
        # silently loses data with no way back; and a "yes" is only as good as
        # the input it names, which a reader can then show wrong.
        if impact == "A" and answers["no_remedy"]:
            raise Invalid("rare_input is refused for impact A with no remedy: it is fixed however rare")
        if not text(answers.get("rare_input_named")):
            raise Invalid("rare_input is yes and names no input in rare_input_named")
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
    """Whether a finding to fix names a design issue and the maintainer's
    agreement instead of a fixing commit. Whether the seven-round rule allows
    that here is the maintainer's judgement, not the script's; a P0 never."""
    return (
        finding.get("priority") != ALWAYS_FIXED
        and numbered(finding.get("design_issue"))
        and text(finding.get("maintainer_agreed"))
    )


def abbreviated(value):
    """A commit as a reply names it: seven or more hex digits, not a word."""
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{7,40}", value) is not None


def numbered(value):
    """An issue by its number, as `#123`: `TODO` names none."""
    return isinstance(value, str) and re.fullmatch(r"#[1-9][0-9]*", value) is not None


# What each tier has to show before the round is complete, and its form. The
# script cannot know that a commit fixes the finding; it can refuse a
# placeholder where the reference belongs.
EVIDENCE = {
    "fix": ("fixed_in", "names no fixing commit", abbreviated),
    "issue": ("issue", "names no issue by its number", numbered),
    "note": ("reason", "gives no reason", text),
}


def judged(round_):
    """Each finding of a round as (finding, score, tier, answers), with the
    faults found in the round."""
    rows, faults = [], []
    if not isinstance(round_, dict):
        return rows, ["the round is not an object"]
    if not commit(round_.get("reviewed")):
        faults.append("names no reviewed commit by its full id")
    findings = round_.get("findings")
    if not isinstance(findings, list):
        # A review with nothing found says so with an empty list.
        return rows, faults + ["gives no list of findings"]
    for finding in findings:
        if not isinstance(finding, dict):
            faults.append("a finding is not an object")
            continue
        title = finding.get("title") if text(finding.get("title")) else "(untitled)"
        if not text(finding.get("title")):
            # A disposition must be tied to the finding it disposes of.
            faults.append("a finding has no title")
            continue
        if not among(finding.get("priority"), PRIORITIES):
            faults.append(f"{title}: priority {finding.get('priority')!r} is not one of P0 to P3")
            continue
        try:
            value, answers = score(finding)
        except Invalid as error:
            faults.append(f"{title}: {error}")
            continue
        where = tier(finding, value)
        field, missing, formed = EVIDENCE[where]
        if not formed(finding.get(field)) and not (where == "fix" and deferred_to_design(finding)):
            faults.append(f"{title}: scored {value} ({where}) and {missing}")
        rows.append((finding, value, where, answers))
    return rows, faults


def faults_of(record):
    """Everything that makes the record incomplete, in the order of its rounds."""
    rounds = record.get("rounds")
    if not isinstance(rounds, list):
        # Absent is not empty: a misspelled key must not read as "no rounds yet".
        return ["the record gives no list of rounds"]
    faults = [
        f"round {at}: {fault}" for at, round_ in enumerate(rounds, 1) for fault in judged(round_)[1]
    ]
    if not commit(record.get("head")):
        faults.append("the record names no pushed head by its full commit id")
    return faults


def quiet(round_, head):
    """Whether a round left nothing to fix: it reviewed the head, and holds no
    P0, no P1 and no finding scored to be fixed."""
    return round_["reviewed"] == head and not any(
        where == "fix" or finding["priority"] in RESETS for finding, _, where, _ in judged(round_)[0]
    )


def streak(record):
    """How many reviews in a row, ending with the last, were quiet. Only for a
    record with no fault."""
    counted = 0
    for round_ in reversed(record["rounds"]):
        if not quiet(round_, record["head"]):
            break
        counted += 1
    return counted


def table(round_):
    """The round's record, as the PR comment carries it."""
    rows, _ = judged(round_)
    lines = [
        f"**Reviewed commit:** {cell(round_.get('reviewed'))}",
        "",
        "| # | Priority | Finding | Answers | Score | Disposition |",
        "| --- | --- | --- | --- | ---: | --- |",
    ]
    for row, (finding, value, where, answers) in enumerate(rows, 1):
        said = [answers["impact"]] + [q.replace("_", " ") for q in ADJUST if answers.get(q)]
        if answers.get("rare_input"):
            # The record is what a reader checks the deduction against: show the
            # input of the answers that stand, as a code span (it is free text).
            at = said.index("rare input")
            said[at] += f" ({evidence(answers['rare_input_named'])})"
        if answers is not finding:
            said.append("the reviewer's")
        field, missing, formed = EVIDENCE[where]
        given = finding.get(field)
        if formed(given):
            shown = {
                "fix": f"Fixed in `{given}`.",
                "issue": f"Deferred: {given}.",
                "note": f"Not taken up: {given}",
            }[where]
        elif where == "fix" and deferred_to_design(finding):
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
        lines.append(
            f"| {row} | {finding['priority']} | {cell(finding['title'])} | {', '.join(said)} | {value} "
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


def once(pairs):
    """An object's members, refusing a key given twice.

    `json` keeps the last of two, so a second `"findings": []` would hide the
    findings before it and the record would read as a quiet round.
    """
    members = {}
    for key, value in pairs:
        if key in members:
            raise ValueError(f"the key {key!r} is given twice in one object")
        members[key] = value
    return members


def main(argv):
    if len(argv) != 2:
        print(__doc__, file=sys.stderr)
        return 1
    try:
        with open(argv[1], encoding="utf-8") as source:
            record = json.load(source, object_pairs_hook=once)
    except (OSError, ValueError) as error:
        print(f"review_round: cannot read {argv[1]}: {error}", file=sys.stderr)
        return 1
    if not isinstance(record, dict):
        print(f"review_round: {argv[1]} is not a JSON object", file=sys.stderr)
        return 1
    rounds = record.get("rounds")
    faults = faults_of(record)
    if isinstance(rounds, list) and rounds and isinstance(rounds[-1], dict):
        print(table(rounds[-1]))
        print()
    if faults:
        # No count from a record that cannot be trusted.
        print("The record is incomplete: no count is given.")
    else:
        print(
            "Consecutive reviews of the pushed head with no P0, no P1 and nothing to fix: "
            f"{streak(record)}."
        )
    for fault in faults:
        print(f"review_round: {fault}", file=sys.stderr)
    return 2 if faults else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
