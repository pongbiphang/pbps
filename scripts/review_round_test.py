#!/usr/bin/env python3
"""Tests for scripts/review_round.py. Run: python3 scripts/review_round_test.py"""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import review_round as rr  # noqa: E402

SCRIPT = Path(__file__).with_name("review_round.py")
HEAD = "a" * 40
NO = dict(unreachable=False, second_condition=False, introduced=False, no_remedy=False)


def answers(impact, **yes):
    """Every question answered, "no" unless said otherwise."""
    return dict(NO, impact=impact, **yes)


def finding(impact, priority="P2", **more):
    """A finding with every answer and its tier's evidence already given."""
    made = answers(impact)
    made.update(title=f"an {impact} finding", priority=priority)
    made.update(fixed_in="abc1234", issue="#1", reason="SPEC 7.6 chose this")
    made.update(more)
    return made


def round_(*findings, reviewed=HEAD, phase="draft"):
    return {"phase": phase, "reviewed": reviewed, "findings": list(findings)}


def record(*rounds, head=HEAD):
    return {"head": head, "rounds": list(rounds)}


def stops(*rounds, head=HEAD):
    return rr.verdict(record(*rounds, head=head))[1]


class Score(unittest.TestCase):
    def test_the_worked_findings_of_the_issue_score_as_it_says(self):
        for given, expected in (
            # Another writer between the baseline read and the transaction.
            (answers("A", second_condition=True, introduced=True), 9),
            # A dropped unique index takes a survivor's place and the check passes.
            (answers("A", unreachable=True, introduced=True), 7),
            # A rebuild refused though the order that shows is unchanged.
            (answers("B", unreachable=True, introduced=True), 5),
            # A rehearsal scans every table with foreign keys four times.
            (answers("D1", introduced=True), 7),
            # A gap in a newly written rule.
            (answers("C", introduced=True), 6),
            # Retiring a script nothing uses.
            (answers("E"), 2),
        ):
            self.assertEqual(rr.computed(given), expected, given)

    def test_performance_that_grows_with_the_data_is_fixed_and_a_fixed_cost_is_not(self):
        self.assertEqual(rr.tier({"priority": "P2"}, rr.computed(answers("D1"))), "fix")
        self.assertEqual(rr.tier({"priority": "P2"}, rr.computed(answers("D2"))), "issue")

    def test_the_score_stays_between_one_and_ten(self):
        self.assertEqual(rr.computed(answers("A", introduced=True, no_remedy=True)), 10)
        self.assertEqual(rr.computed(answers("E", unreachable=True, second_condition=True)), 1)

    def test_an_answer_the_table_has_no_row_for_is_refused(self):
        for bad in (answers("Z"), {}, answers("A", introduced="no"), None, "A"):
            with self.assertRaises(rr.Invalid, msg=bad):
                rr.computed(bad)

    def test_a_question_left_out_is_not_a_no(self):
        # Left out, `introduced` would turn a 6 to fix into a 5 to defer.
        for question in rr.ADJUST:
            given = answers("C", introduced=True)
            del given[question]
            with self.assertRaises(rr.Invalid, msg=question):
                rr.computed(given)

    def test_a_p0_is_fixed_whatever_it_scores_and_a_p1_goes_by_its_score(self):
        self.assertEqual(rr.tier({"priority": "P0"}, 1), "fix")
        self.assertEqual(rr.tier({"priority": "P1"}, 1), "note")
        self.assertEqual(rr.tier({"priority": "P1"}, 5), "issue")
        self.assertEqual(rr.tier({"priority": "P1"}, 6), "fix")
        self.assertEqual(rr.tier({"priority": "P2"}, 5), "issue")
        self.assertEqual(rr.tier({"priority": "P3"}, 3), "note")
        self.assertEqual(rr.tier({"priority": "P3"}, 6), "fix")


class Reviewer(unittest.TestCase):
    def test_the_higher_of_the_two_scores_stands_and_is_no_fault(self):
        self.assertEqual(rr.score(finding("C", reviewer=answers("E")))[0], 5)
        higher = finding("E", reviewer=answers("A"))
        value, used = rr.score(higher)
        self.assertEqual(value, 9)
        self.assertIs(used, higher["reviewer"])
        # Accepting it needs no dispute: the fixing commit completes the record.
        self.assertEqual(rr.judged(round_(higher))[1], [])
        self.assertIn("| A, the reviewer's | 9 | Fixed in `abc1234`. |", rr.table(round_(higher)))

    def test_the_higher_score_asks_for_its_own_tiers_evidence(self):
        higher = finding("E", reviewer=answers("A"), fixed_in="")
        self.assertIn("scored 9 (fix) and names no fixing commit", rr.judged(round_(higher))[1][0])

    def test_a_stated_disagreement_lets_the_lower_score_stand_and_is_shown(self):
        argued = finding("E", reviewer=answers("A"), disagreement="no data is written here")
        self.assertEqual(rr.score(argued)[0], 2)
        self.assertIn("no data is written here", rr.table(round_(argued)))

    def test_a_blank_or_null_disagreement_is_none(self):
        for nothing in ("  ", None, 0, ["x"]):
            unargued = finding("E", reviewer=answers("A"), disagreement=nothing)
            self.assertEqual(rr.score(unargued)[0], 9, nothing)

    def test_the_reviewers_answers_are_held_to_the_same_form(self):
        partial = finding("E", reviewer={"impact": "A"})
        self.assertIn("is not answered", rr.judged(round_(partial))[1][0])


class Evidence(unittest.TestCase):
    def test_each_tier_is_refused_without_its_own_evidence(self):
        for impact, field, said in (
            ("A", "fixed_in", "names no fixing commit"),
            ("D2", "issue", "names no issue"),
            ("E", "reason", "gives no reason"),
        ):
            self.assertEqual(rr.judged(round_(finding(impact)))[1], [], impact)
            # Null and a number are not evidence, though `str` would print them.
            for nothing in ("", "  ", None, 0):
                made = finding(impact)
                made[field] = nothing
                faults = rr.judged(round_(made))[1]
                self.assertEqual(len(faults), 1, (impact, nothing, faults))
                self.assertIn(said, faults[0])

    def test_evidence_of_another_tier_does_not_serve(self):
        made = finding("A")
        del made["fixed_in"]
        self.assertIn("names no fixing commit", rr.judged(round_(made))[1][0])

    def test_a_priority_outside_p0_to_p3_is_refused(self):
        for bad in (None, "?", "p1", 1):
            made = finding("E", priority=bad)
            self.assertIn("is not one of P0 to P3", rr.judged(round_(made))[1][0], bad)

    def test_a_design_issue_answers_a_fix_only_with_the_maintainers_agreement(self):
        classed = finding("B", fixed_in="", design_issue="#9", maintainer_agreed="PR comment 12")
        self.assertEqual(rr.judged(round_(classed), 7)[1], [])
        self.assertIn(
            "design issue #9; the maintainer agreed: PR comment 12", rr.table(round_(classed), 7)
        )
        # It still resets the count: the finding is one to fix.
        self.assertFalse(rr.quiet(round_(classed), HEAD, 7))
        for field in ("design_issue", "maintainer_agreed"):
            alone = dict(classed, **{field: None})
            self.assertIn("names no fixing commit", rr.judged(round_(alone), 7)[1][0], field)

    def test_a_design_issue_answers_nothing_before_the_seventh_round(self):
        classed = finding("B", fixed_in="", design_issue="#9", maintainer_agreed="PR comment 12")
        for at in (1, 6):
            self.assertIn("only from round 7 on", rr.judged(round_(classed), at)[1][0], at)
            self.assertIn("INCOMPLETE", rr.table(round_(classed), at))
        # So a first-round finding cannot be waved through and followed by a stop.
        self.assertFalse(stops(round_(classed), round_()))
        quiet = round_(finding("D2"))
        self.assertTrue(stops(*[quiet] * 6, round_(classed), round_()))

    def test_a_p0_is_never_answered_with_a_design_issue(self):
        made = finding("E", "P0", fixed_in="", design_issue="#9", maintainer_agreed="PR comment 12")
        self.assertIn("names no fixing commit", rr.judged(round_(made), 7)[1][0])


class Stop(unittest.TestCase):
    def test_three_quiet_reviews_of_the_head_stop_the_draft(self):
        quiet = round_(finding("D2"), finding("E"))
        self.assertTrue(stops(quiet, quiet, quiet))
        _, stop, why = rr.verdict(record(quiet, quiet))
        self.assertFalse(stop)
        self.assertIn("2 of 3", why)

    def test_one_review_with_no_findings_stops_it(self):
        self.assertTrue(stops(round_(finding("A")), round_()))
        self.assertFalse(stops(round_(reviewed="b" * 40)))

    def test_a_score_of_six_a_p1_or_another_commit_in_any_of_the_three_does_not(self):
        quiet = round_(finding("D2"))
        for loud in (
            round_(finding("C", introduced=True)),
            round_(finding("E", priority="P1")),
            round_(finding("D2"), reviewed="b" * 40),
        ):
            for rounds in ((loud, quiet, quiet), (quiet, loud, quiet), (quiet, quiet, loud)):
                self.assertFalse(stops(*rounds), rounds)
        # And it counts again from the round after.
        self.assertTrue(stops(round_(finding("A")), quiet, quiet, quiet))

    def test_a_fault_in_any_round_withholds_the_stop(self):
        faulty = finding("A", fixed_in="")
        quiet = round_(finding("D2"))
        self.assertFalse(stops(quiet, quiet, round_(faulty)))
        # Even where a later review of the head found nothing.
        _, stop, why = rr.verdict(record(round_(faulty), round_()))
        self.assertFalse(stop)
        self.assertEqual(why, "the record is incomplete")

    def test_no_review_is_not_a_reason_to_stop(self):
        self.assertFalse(stops())

    def test_a_round_that_names_nothing_is_not_a_review_with_no_findings(self):
        # Two absent commits compare equal, and an absent list reads as empty.
        for made in (
            {"rounds": [{}]},
            {"rounds": [{"phase": "draft"}]},
            {"head": None, "rounds": [{"phase": "draft", "reviewed": None, "findings": []}]},
            {"head": HEAD, "rounds": [{"phase": "draft", "reviewed": HEAD}]},
            {"head": HEAD, "rounds": [{"phase": "draft", "reviewed": HEAD, "findings": None}]},
            {"head": HEAD, "rounds": [{"reviewed": HEAD, "findings": []}]},
            {"head": HEAD, "rounds": ["x"]},
            {"head": HEAD, "rounds": "x"},
        ):
            self.assertFalse(rr.verdict(made)[1], made)

    def test_a_round_names_its_commit_its_phase_and_its_findings(self):
        for field, said in (
            ("reviewed", "names no reviewed commit"),
            ("phase", "is not one of draft, ready"),
            ("findings", "gives no list of findings"),
        ):
            made = round_()
            made[field] = None
            self.assertEqual(len(rr.judged(made)[1]), 1, field)
            self.assertIn(said, rr.judged(made)[1][0])

    def test_a_ready_review_that_found_something_to_fix_sends_the_pr_back_to_draft(self):
        quiet = round_(finding("D2"))
        for loud in (finding("A"), finding("E", priority="P1")):
            blocked = round_(loud, phase="ready")
            # A clean ready review straight after it does not erase the draft pass.
            made = record(quiet, quiet, quiet, blocked, round_(phase="ready"))
            self.assertFalse(rr.verdict(made)[1], loud)
            self.assertIn("returns to draft first", rr.faults_of(made)[0])
            self.assertTrue(stops(quiet, quiet, quiet, blocked, round_(), round_(phase="ready")))
        # A ready review with only deferred findings is followed by another.
        mild = round_(finding("D2"), phase="ready")
        self.assertEqual(rr.faults_of(record(quiet, mild, mild)), [])

    def test_a_record_without_a_list_of_rounds_is_incomplete_and_an_empty_one_is_not(self):
        for made in ({"head": HEAD}, {"head": HEAD, "round": []}, {"head": HEAD, "rounds": {}}):
            self.assertEqual(rr.faults_of(made), ["the record gives no list of rounds"], made)
        self.assertEqual(rr.faults_of(record()), [])

    def test_a_value_of_the_wrong_type_is_a_fault_not_a_crash(self):
        for wrong in ([], {}, 1):
            self.assertIn("is not one of", rr.judged(dict(round_(), phase=wrong))[1][0])
            self.assertFalse(rr.verdict(record(dict(round_(), phase=wrong)))[1])
            self.assertIn("impact", rr.judged(round_(dict(finding("A"), impact=wrong)))[1][0])
            self.assertIn("priority", rr.judged(round_(finding("A", priority=wrong)))[1][0])
            unhashable = finding("A", reviewer=dict(answers("A"), impact=wrong))
            self.assertIn("impact", rr.judged(round_(unhashable))[1][0])

    def test_the_ready_phase_counts_its_own_rounds_only(self):
        quiet = round_(finding("D2"))
        ready = round_(finding("D2"), phase="ready")
        phase, stop, why = rr.verdict(record(quiet, quiet, quiet, ready))
        self.assertEqual((phase, stop), ("ready", False))
        self.assertIn("1 of 3 consecutive ready reviews", why)
        self.assertTrue(stops(quiet, quiet, quiet, ready, ready, ready))
        # A ready review with no findings qualifies at once.
        self.assertTrue(stops(quiet, quiet, quiet, round_(phase="ready")))
        # Back in draft after a ready finding, the draft count starts again.
        loud = round_(finding("A"), phase="ready")
        self.assertFalse(stops(quiet, quiet, quiet, loud, quiet, quiet))
        self.assertTrue(stops(quiet, quiet, quiet, loud, quiet, quiet, quiet))


class CommandLine(unittest.TestCase):
    def run_on(self, made):
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as out:
            json.dump(made, out)
        try:
            return subprocess.run(
                [sys.executable, str(SCRIPT), out.name], capture_output=True, text=True, check=False
            )
        finally:
            Path(out.name).unlink()

    def test_it_prints_the_record_and_the_verdict(self):
        quiet = round_(finding("D2", title="one more query"))
        ran = self.run_on(record(quiet, quiet, quiet))
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.assertIn(f"**Reviewed commit:** {HEAD}", ran.stdout)
        self.assertIn("| 1 | P2 | one more query | D2 | 4 | Deferred: #1. |", ran.stdout)
        self.assertIn("Draft may stop: yes", ran.stdout)
        ready = round_(phase="ready")
        self.assertIn("Ready phase qualifies: yes", self.run_on(record(quiet, ready)).stdout)

    def test_a_finding_that_cannot_be_scored_is_not_printed_as_no_findings(self):
        unanswered = finding("A")
        del unanswered["introduced"]
        ran = self.run_on(record(round_(unanswered)))
        self.assertEqual(ran.returncode, 2)
        self.assertNotIn("No findings.", ran.stdout)
        self.assertIn("INCOMPLETE: 1 not scored", ran.stdout)
        self.assertIn("No findings.", self.run_on(record(round_())).stdout)

    def test_free_text_cannot_shift_or_split_the_row(self):
        made = finding("D2", title="A | B\nC", issue="#1 | #2")
        row = rr.table(round_(made)).splitlines()[-1]
        self.assertEqual(row, "| 1 | P2 | A \\| B C | D2 | 4 | Deferred: #1 \\| #2. |")

    def test_a_missing_list_of_rounds_or_a_wrong_type_exits_two_with_a_verdict(self):
        for made in ({"head": HEAD}, record(dict(round_(), phase=[]))):
            ran = self.run_on(made)
            self.assertEqual(ran.returncode, 2, ran.stderr)
            self.assertIn("Draft may stop: no (the record is incomplete).", ran.stdout)
            self.assertNotIn("Traceback", ran.stderr)

    def test_an_incomplete_record_exits_two_and_names_the_fault(self):
        ran = self.run_on(record(round_(finding("A", fixed_in=""))))
        self.assertEqual(ran.returncode, 2)
        self.assertIn("round 1: an A finding: scored 9 (fix) and names no fixing commit", ran.stderr)
        self.assertIn("Draft may stop: no", ran.stdout)

    def test_what_it_prints_never_says_yes_when_it_exits_two(self):
        # stdout is what gets posted; it must not allow what stderr refuses.
        for made in (
            record(round_(finding("A", fixed_in="")), round_()),
            {"rounds": [{}]},
            {"rounds": [{"phase": "draft", "reviewed": None, "findings": []}]},
            record(round_(finding("A", fixed_in=None))),
        ):
            ran = self.run_on(made)
            self.assertEqual(ran.returncode, 2, made)
            self.assertNotIn(": yes", ran.stdout, made)
        self.assertIn("| 9 | INCOMPLETE: names no fixing commit. |", ran.stdout)

    def test_a_missing_or_unreadable_file_is_a_usage_error_not_a_verdict(self):
        ran = subprocess.run(
            [sys.executable, str(SCRIPT), "/nonexistent/rounds.json"],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(ran.returncode, 1)
        self.assertNotIn("may stop", ran.stdout)
        self.assertEqual(
            subprocess.run([sys.executable, str(SCRIPT)], capture_output=True, check=False).returncode, 1
        )
        listed = self.run_on(["not", "a", "record"])
        self.assertEqual(listed.returncode, 1)
        self.assertNotIn("may stop", listed.stdout)


if __name__ == "__main__":
    unittest.main()
