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


def round_(*findings, reviewed=HEAD):
    return {"reviewed": reviewed, "findings": list(findings)}


def record(*rounds, head=HEAD):
    return {"head": head, "rounds": list(rounds)}


def quiet_run(*rounds, head=HEAD):
    made = record(*rounds, head=head)
    assert rr.faults_of(made) == [], rr.faults_of(made)
    return rr.streak(made)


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
            ("D2", "issue", "names no issue by its number"),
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

    def test_a_placeholder_is_not_a_reference(self):
        for field, impact, placeholders in (
            ("fixed_in", "A", ("pending", "TODO", "abc12", "HEAD", "the next commit", "#12")),
            ("issue", "D2", ("TODO", "pending", "12", "#", "#0", "an issue", "abc1234")),
        ):
            for placeholder in placeholders:
                made = finding(impact, **{field: placeholder})
                self.assertEqual(len(rr.judged(round_(made))[1]), 1, (field, placeholder))
                self.assertIn("INCOMPLETE", rr.table(round_(made)))
        self.assertEqual(rr.judged(round_(finding("A", fixed_in="a" * 40)))[1], [])
        # A P0 with a placeholder is not fixed, and a design issue is a number too.
        self.assertNotEqual(rr.judged(round_(finding("E", "P0", fixed_in="pending")))[1], [])
        loose = finding("B", fixed_in="", design_issue="soon", maintainer_agreed="PR comment 12")
        self.assertIn("names no fixing commit", rr.judged(round_(loose))[1][0])

    def test_a_finding_without_a_title_is_refused(self):
        for nothing in ("", "  ", None, 3):
            faults = rr.judged(round_(finding("E", title=nothing), finding("E", title=nothing)))[1]
            self.assertEqual(faults, ["a finding has no title"] * 2, nothing)
        untitled = finding("E")
        del untitled["title"]
        self.assertEqual(rr.judged(round_(untitled))[1], ["a finding has no title"])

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
        self.assertEqual(rr.judged(round_(classed))[1], [])
        self.assertIn("design issue #9; the maintainer agreed: PR comment 12", rr.table(round_(classed)))
        # It is still a finding to fix: the round is not a quiet one.
        self.assertEqual(quiet_run(round_(classed)), 0)
        for field in ("design_issue", "maintainer_agreed"):
            alone = dict(classed, **{field: None})
            self.assertIn("names no fixing commit", rr.judged(round_(alone))[1][0], field)
            self.assertIn("INCOMPLETE", rr.table(round_(alone)))

    def test_a_p0_is_never_answered_with_a_design_issue(self):
        made = finding("E", "P0", fixed_in="", design_issue="#9", maintainer_agreed="PR comment 12")
        self.assertIn("names no fixing commit", rr.judged(round_(made))[1][0])


class Count(unittest.TestCase):
    def test_it_counts_the_quiet_reviews_of_the_head_back_from_the_last(self):
        quiet = round_(finding("D2"), finding("E"))
        self.assertEqual(quiet_run(), 0)
        self.assertEqual(quiet_run(quiet), 1)
        self.assertEqual(quiet_run(quiet, quiet, quiet), 3)
        self.assertEqual(quiet_run(round_(finding("A")), quiet, quiet), 2)
        self.assertEqual(quiet_run(round_(finding("A")), round_()), 1)

    def test_a_score_of_six_a_p1_or_another_commit_ends_the_run(self):
        quiet = round_(finding("D2"))
        for loud in (
            round_(finding("C", introduced=True)),
            round_(finding("E", priority="P1")),
            round_(finding("E", priority="P0")),
            round_(finding("D2"), reviewed="b" * 40),
            round_(reviewed="b" * 40),
        ):
            self.assertEqual(quiet_run(quiet, quiet, loud), 0, loud)
            self.assertEqual(quiet_run(quiet, loud, quiet), 1, loud)
            self.assertEqual(quiet_run(loud, quiet, quiet), 2, loud)

    def test_a_record_without_a_list_of_rounds_is_incomplete_and_an_empty_one_is_not(self):
        for made in ({"head": HEAD}, {"head": HEAD, "round": []}, {"head": HEAD, "rounds": {}}):
            self.assertEqual(rr.faults_of(made), ["the record gives no list of rounds"], made)
        self.assertEqual(rr.faults_of(record()), [])
        said = ["the record names no pushed head by its full commit id"]
        self.assertEqual(rr.faults_of({"rounds": []}), said)

    def test_a_commit_is_named_by_its_full_id(self):
        # An abbreviation would not equal the head; HEAD names no one commit.
        for loose in (HEAD[:10], "HEAD", "master", HEAD.upper(), HEAD + "0", " " + HEAD):
            self.assertIn("by its full id", rr.judged(round_(reviewed=loose))[1][0], loose)
            self.assertIn("by its full commit id", rr.faults_of(record(head=loose))[0], loose)
        three = round_(reviewed="HEAD")
        self.assertNotEqual(rr.faults_of(record(three, three, three, head="HEAD")), [])

    def test_a_round_names_its_commit_and_its_findings(self):
        for field, said in (
            ("reviewed", "names no reviewed commit by its full id"),
            ("findings", "gives no list of findings"),
        ):
            for nothing in (None, 0, ""):
                made = dict(round_(), **{field: nothing})
                self.assertEqual(len(rr.judged(made)[1]), 1, (field, nothing))
                self.assertIn(said, rr.judged(made)[1][0])
        absent = round_()
        del absent["findings"]
        self.assertIn("gives no list of findings", rr.judged(absent)[1][0])
        self.assertEqual(rr.faults_of(record("x")), ["round 1: the round is not an object"])

    def test_a_value_of_the_wrong_type_is_a_fault_not_a_crash(self):
        for wrong in ([], {}, 1):
            self.assertIn("impact", rr.judged(round_(dict(finding("A"), impact=wrong)))[1][0])
            self.assertIn("priority", rr.judged(round_(finding("A", priority=wrong)))[1][0])
            unhashable = finding("A", reviewer=dict(answers("A"), impact=wrong))
            self.assertIn("impact", rr.judged(round_(unhashable))[1][0])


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

    def test_it_prints_the_record_and_the_count(self):
        quiet = round_(finding("D2", title="one more query"))
        ran = self.run_on(record(round_(finding("A")), quiet, quiet))
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.assertIn(f"**Reviewed commit:** {HEAD}", ran.stdout)
        self.assertIn("| 1 | P2 | one more query | D2 | 4 | Deferred: #1. |", ran.stdout)
        self.assertIn("with no P0, no P1 and nothing to fix: 2.", ran.stdout)
        self.assertIn("nothing to fix: 0.", self.run_on(record()).stdout)

    def test_it_is_a_scorer_and_gives_no_verdict_on_the_phase(self):
        quiet = round_()
        said = self.run_on(record(quiet, quiet, quiet)).stdout
        for word in ("may stop", "qualifies", "yes", "draft", "ready"):
            self.assertNotIn(word, said)

    def test_a_finding_that_cannot_be_scored_is_not_printed_as_no_findings(self):
        unanswered = finding("A")
        del unanswered["introduced"]
        ran = self.run_on(record(round_(unanswered)))
        self.assertEqual(ran.returncode, 2)
        self.assertNotIn("No findings.", ran.stdout)
        self.assertIn("INCOMPLETE: 1 not scored", ran.stdout)
        self.assertIn("No findings.", self.run_on(record(round_())).stdout)

    def test_free_text_cannot_shift_or_split_the_row(self):
        made = finding("E", title="A | B\nC", reason="x | y\nz")
        row = rr.table(round_(made)).splitlines()[-1]
        self.assertEqual(row, "| 1 | P2 | A \\| B C | E | 2 | Not taken up: x \\| y z |")

    def test_an_incomplete_record_exits_two_names_the_fault_and_gives_no_count(self):
        for made, fault in (
            (record(round_(finding("A", fixed_in=""))), "scored 9 (fix) and names no fixing commit"),
            (record(round_(finding("A", fixed_in=None)), round_()), "names no fixing commit"),
            ({"head": HEAD}, "the record gives no list of rounds"),
            ({"rounds": [{}]}, "names no reviewed commit"),
            (record(round_(dict(finding("A"), impact=[]))), "impact"),
        ):
            ran = self.run_on(made)
            self.assertEqual(ran.returncode, 2, made)
            self.assertIn(fault, ran.stderr)
            self.assertIn("The record is incomplete: no count is given.", ran.stdout)
            self.assertNotIn("nothing to fix:", ran.stdout)
            self.assertNotIn("Traceback", ran.stderr)
        self.assertIn(
            "| 9 | INCOMPLETE: names no fixing commit. |",
            self.run_on(record(round_(finding("A", fixed_in=None)))).stdout,
        )

    def test_a_key_given_twice_is_refused_not_read_as_its_last_value(self):
        unfixed = json.dumps(round_(finding("A", priority="P0", fixed_in=None)))
        hidden = unfixed[:-1] + ', "findings": []}'
        # What `json` alone makes of it: a round with nothing found.
        self.assertEqual(json.loads(hidden)["findings"], [])
        for text in (
            f'{{"head": "{HEAD}", "rounds": [{hidden}]}}',
            f'{{"head": "{HEAD}", "rounds": [], "rounds": []}}',
        ):
            with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as out:
                out.write(text)
            try:
                ran = subprocess.run(
                    [sys.executable, str(SCRIPT), out.name],
                    capture_output=True,
                    text=True,
                    check=False,
                )
            finally:
                Path(out.name).unlink()
            self.assertEqual(ran.returncode, 1, text)
            self.assertIn("is given twice in one object", ran.stderr)
            self.assertNotIn("No findings.", ran.stdout)
            self.assertNotIn("nothing to fix:", ran.stdout)
        # Negative: the same key in two objects is not twice in one.
        self.assertEqual(self.run_on(record(round_(), round_())).returncode, 0)

    def test_a_missing_or_unreadable_file_is_a_usage_error_not_a_count(self):
        ran = subprocess.run(
            [sys.executable, str(SCRIPT), "/nonexistent/rounds.json"],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(ran.returncode, 1)
        self.assertEqual(ran.stdout, "")
        self.assertEqual(
            subprocess.run([sys.executable, str(SCRIPT)], capture_output=True, check=False).returncode, 1
        )
        listed = self.run_on(["not", "a", "record"])
        self.assertEqual((listed.returncode, listed.stdout), (1, ""))


if __name__ == "__main__":
    unittest.main()
