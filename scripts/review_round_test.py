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


def finding(impact, priority="P2", **answers):
    """A finding with its tier's evidence already given."""
    made = {"title": f"an {impact} finding", "priority": priority, "impact": impact}
    made.update(fixed_in="abc1234", issue="#1", reason="SPEC 7.6 chose this")
    made.update(answers)
    return made


def round_(*findings, reviewed=HEAD):
    return {"reviewed": reviewed, "findings": list(findings)}


def record(*rounds, head=HEAD):
    return {"head": head, "rounds": list(rounds)}


class Score(unittest.TestCase):
    def test_the_worked_findings_of_the_issue_score_as_it_says(self):
        for answers, expected in (
            # Another writer between the baseline read and the transaction.
            (dict(impact="A", second_condition=True, introduced=True), 9),
            # A dropped unique index takes a survivor's place and the check passes.
            (dict(impact="A", unreachable=True, introduced=True), 7),
            # A rebuild refused though the order that shows is unchanged.
            (dict(impact="B", unreachable=True, introduced=True), 5),
            # A rehearsal scans every table with foreign keys four times.
            (dict(impact="D1", introduced=True), 7),
            # A gap in a newly written rule.
            (dict(impact="C", introduced=True), 6),
            # Retiring a script nothing uses.
            (dict(impact="E"), 2),
        ):
            self.assertEqual(rr.computed(answers), expected, answers)

    def test_performance_that_grows_with_the_data_is_fixed_and_a_fixed_cost_is_not(self):
        self.assertEqual(rr.tier({"priority": "P2"}, rr.computed({"impact": "D1"})), "fix")
        self.assertEqual(rr.tier({"priority": "P2"}, rr.computed({"impact": "D2"})), "issue")

    def test_the_score_stays_between_one_and_ten(self):
        self.assertEqual(rr.computed(dict(impact="A", introduced=True, no_remedy=True)), 10)
        self.assertEqual(rr.computed(dict(impact="E", unreachable=True, second_condition=True)), 1)

    def test_an_answer_the_table_has_no_row_for_is_refused(self):
        with self.assertRaises(rr.Invalid):
            rr.computed({"impact": "Z"})
        with self.assertRaises(rr.Invalid):
            rr.computed({})
        with self.assertRaises(rr.Invalid):
            rr.computed({"impact": "A", "introduced": "no"})

    def test_a_p0_is_fixed_whatever_it_scores_and_a_p1_goes_by_its_score(self):
        self.assertEqual(rr.tier({"priority": "P0"}, 1), "fix")
        self.assertEqual(rr.tier({"priority": "P1"}, 1), "note")
        self.assertEqual(rr.tier({"priority": "P1"}, 5), "issue")
        self.assertEqual(rr.tier({"priority": "P1"}, 6), "fix")
        self.assertEqual(rr.tier({"priority": "P2"}, 5), "issue")
        self.assertEqual(rr.tier({"priority": "P3"}, 3), "note")
        self.assertEqual(rr.tier({"priority": "P3"}, 6), "fix")


class Reviewer(unittest.TestCase):
    def test_the_higher_of_the_two_scores_stands(self):
        lower = finding("C", reviewer={"impact": "E"})
        self.assertEqual(rr.score(lower), (5, None))
        higher = finding("E", reviewer={"impact": "A"})
        value, fault = rr.score(higher)
        self.assertEqual(value, 9)
        self.assertIn("no stated disagreement", fault)

    def test_a_stated_disagreement_lets_the_lower_score_stand_and_is_shown(self):
        argued = finding("E", reviewer={"impact": "A"}, disagreement="no data is written here")
        self.assertEqual(rr.score(argued), (2, None))
        self.assertIn("no data is written here", rr.table(round_(argued)))
        blank = finding("E", reviewer={"impact": "A"}, disagreement="  ")
        self.assertIsNotNone(rr.score(blank)[1])


class Evidence(unittest.TestCase):
    def test_each_tier_is_refused_without_its_own_evidence(self):
        for impact, field, said in (
            ("A", "fixed_in", "names no fixing commit"),
            ("D2", "issue", "names no issue"),
            ("E", "reason", "gives no reason"),
        ):
            made = finding(impact)
            self.assertEqual(rr.judged(round_(made))[1], [], impact)
            made[field] = ""
            faults = rr.judged(round_(made))[1]
            self.assertEqual(len(faults), 1, faults)
            self.assertIn(said, faults[0])

    def test_evidence_of_another_tier_does_not_serve(self):
        made = finding("A")
        del made["fixed_in"]
        self.assertIn("names no fixing commit", rr.judged(round_(made))[1][0])


class Stop(unittest.TestCase):
    def test_three_quiet_reviews_of_the_head_stop_the_draft(self):
        quiet = round_(finding("D2"), finding("E"))
        self.assertTrue(rr.may_stop(record(quiet, quiet, quiet))[0])
        stop, why = rr.may_stop(record(quiet, quiet))
        self.assertFalse(stop)
        self.assertIn("2 of 3", why)

    def test_one_review_with_no_findings_stops_it(self):
        self.assertTrue(rr.may_stop(record(round_(finding("A")), round_()))[0])
        self.assertFalse(rr.may_stop(record(round_(reviewed="b" * 40)))[0])

    def test_a_score_of_six_a_p1_or_another_commit_in_any_of_the_three_does_not(self):
        quiet = round_(finding("D2"))
        for loud in (
            round_(finding("C", introduced=True)),
            round_(finding("E", priority="P1")),
            round_(finding("D2"), reviewed="b" * 40),
        ):
            for rounds in ((loud, quiet, quiet), (quiet, loud, quiet), (quiet, quiet, loud)):
                self.assertFalse(rr.may_stop(record(*rounds))[0], rounds)
        # And it counts again from the round after.
        loud = round_(finding("A"))
        self.assertTrue(rr.may_stop(record(loud, quiet, quiet, quiet))[0])

    def test_a_round_with_a_fault_does_not_count(self):
        faulty = finding("D2")
        faulty["issue"] = ""
        quiet = round_(finding("D2"))
        self.assertFalse(rr.may_stop(record(quiet, quiet, round_(faulty)))[0])

    def test_no_review_is_not_a_reason_to_stop(self):
        self.assertFalse(rr.may_stop(record())[0])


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

    def test_an_incomplete_record_exits_two_and_names_the_fault(self):
        made = finding("A")
        made["fixed_in"] = ""
        ran = self.run_on(record(round_(made)))
        self.assertEqual(ran.returncode, 2)
        self.assertIn("round 1: an A finding: scored 9 (fix) and names no fixing commit", ran.stderr)
        self.assertIn("Draft may stop: no", ran.stdout)

    def test_a_missing_or_unreadable_file_is_a_usage_error_not_a_verdict(self):
        ran = subprocess.run(
            [sys.executable, str(SCRIPT), "/nonexistent/rounds.json"],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(ran.returncode, 1)
        self.assertNotIn("Draft may stop", ran.stdout)
        self.assertEqual(
            subprocess.run([sys.executable, str(SCRIPT)], capture_output=True, check=False).returncode, 1
        )


if __name__ == "__main__":
    unittest.main()
