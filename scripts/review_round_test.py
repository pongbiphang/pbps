#!/usr/bin/env python3
"""Tests for scripts/review_round.py. Run: python3 scripts/review_round_test.py"""

import json
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

try:
    import markdown_it  # only for the one test that renders the table; CI need not have it
except ImportError:
    markdown_it = None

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
            if question in rr.OPTIONAL:
                continue  # a record from before it was asked: see RareInput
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


def rare(impact, named="a stored text the reader does not parse, with a trigger that writes its own view", **yes):
    """The answers with rare_input yes and the input named."""
    return answers(impact, rare_input=True, rare_input_named=named, **yes)


class RareInput(unittest.TestCase):
    """DEC-3450.1: an input that is rare in itself is worth two points less."""

    def test_the_worked_finding_of_the_issue_is_deferred_with_it_and_fixed_without_it(self):
        # B 7, second condition -1, rare input -2, introduced +1.
        both = rare("B", second_condition=True, introduced=True)
        self.assertEqual(rr.computed(both), 5)
        self.assertEqual(rr.tier({"priority": "P2"}, 5), "issue")
        # The same finding with the plain second condition only.
        plain = answers("B", second_condition=True, introduced=True)
        self.assertEqual(rr.computed(plain), 7)
        self.assertEqual(rr.tier({"priority": "P2"}, 7), "fix")

    def test_it_is_its_own_answer_and_each_of_the_two_may_be_yes_alone(self):
        self.assertEqual(rr.computed(rare("B")), 5)
        self.assertEqual(rr.computed(answers("B", second_condition=True)), 6)
        self.assertEqual(rr.computed(rare("B", second_condition=True)), 4)

    def test_a_no_costs_nothing_and_a_name_given_with_it_is_not_read(self):
        self.assertEqual(rr.computed(answers("B", rare_input=False)), 7)
        self.assertEqual(rr.computed(answers("B", rare_input=False, rare_input_named="x")), 7)

    def test_a_yes_without_the_input_named_is_refused(self):
        for nothing in ("", "  ", None, 0, ["x"]):
            given = answers("B", rare_input=True, rare_input_named=nothing)
            with self.assertRaises(rr.Invalid, msg=nothing):
                rr.computed(given)
        with self.assertRaises(rr.Invalid):
            rr.computed(answers("B", rare_input=True))
        made = finding("B", rare_input=True)
        self.assertIn("names no input", rr.judged(round_(made))[1][0])

    def test_it_is_refused_for_impact_a_with_no_remedy_and_for_that_alone(self):
        with self.assertRaises(rr.Invalid) as refused:
            rr.computed(rare("A", no_remedy=True))
        self.assertIn("impact A with no remedy", str(refused.exception))
        # The combination is refused whatever else is answered.
        for more in (dict(introduced=True), dict(unreachable=True), dict(second_condition=True)):
            with self.assertRaises(rr.Invalid, msg=more):
                rr.computed(rare("A", no_remedy=True, **more))
        # Impact A with a remedy, and a lower impact with none, are allowed.
        self.assertEqual(rr.computed(rare("A")), 7)
        self.assertEqual(rr.computed(rare("B", no_remedy=True)), 6)
        self.assertEqual(rr.computed(answers("A", no_remedy=True)), 10)

    def test_a_refusal_is_a_named_fault_and_not_a_crash(self):
        made = finding("A", rare_input=True, rare_input_named="x", no_remedy=True)
        faults = rr.judged(round_(made))[1]
        self.assertEqual(len(faults), 1, faults)
        self.assertIn("impact A with no remedy", faults[0])

    def test_it_must_be_true_or_false_when_given(self):
        for bad in ("yes", "no", 1, 0, None):
            with self.assertRaises(rr.Invalid, msg=bad):
                rr.computed(answers("B", rare_input=bad, rare_input_named="x"))

    def test_a_record_from_before_the_question_scores_as_it_did(self):
        # No `rare_input` key at all: the five answers the table had.
        old = {k: v for k, v in answers("B", second_condition=True, introduced=True).items()}
        self.assertNotIn("rare_input", old)
        self.assertEqual(rr.computed(old), 7)
        for impact in rr.BASE:
            self.assertEqual(rr.computed(answers(impact)), rr.BASE[impact], impact)
        # The reviewer's answers may be old too.
        self.assertEqual(rr.score(finding("C", reviewer=answers("E")))[0], 5)

    def test_the_reviewers_rare_input_counts_like_the_authors(self):
        # The author calls it rare, the reviewer does not: the higher score stands.
        made = finding("B", rare_input=True, rare_input_named="x", reviewer=answers("B"))
        self.assertEqual(rr.score(made)[0], 7)
        # Unless the author writes why the reviewer's answers are wrong.
        argued = dict(made, disagreement="the input is plain")
        self.assertEqual(rr.score(argued)[0], 5)
        # The reviewer's own yes is held to the same naming.
        unnamed = finding("B", reviewer=answers("B", rare_input=True))
        self.assertIn("names no input", rr.judged(round_(unnamed))[1][0])

    def test_a_p0_is_still_fixed_and_a_p1_still_resets_the_count(self):
        p0 = finding("E", priority="P0", rare_input=True, rare_input_named="x")
        self.assertEqual(rr.tier(p0, rr.computed(p0)), "fix")
        p1 = finding("B", priority="P1", second_condition=True, rare_input=True, rare_input_named="x")
        self.assertEqual(rr.computed(p1), 4)
        self.assertEqual(quiet_run(round_(p1)), 0)

    def test_the_printed_row_says_rare_input_and_the_old_row_is_unchanged(self):
        made = finding("B", priority="P2", introduced=True, rare_input=True, rare_input_named="x")
        self.assertIn("| B, rare input (`x`), introduced | 6 |", rr.table(round_(made)))
        old = finding("B", introduced=True)
        self.assertIn("| B, introduced | 8 |", rr.table(round_(old)))


def cells(row):
    """The cells of a Markdown table row: split on a pipe no backslash escapes."""
    return [c.strip() for c in re.split(r"(?<!\\)\|", row.strip())[1:-1]]


def row_of(round_made):
    """The one finding row of the printed table."""
    return rr.table(round_made).splitlines()[4]


class NamedInput(unittest.TestCase):
    """The posted record shows the input the rare-input answer names (#3451 review 1)."""

    def test_the_row_shows_the_input_of_the_answers_that_stand(self):
        made = finding("B", introduced=True, rare_input=True, rare_input_named="a view the trigger writes")
        self.assertEqual(cells(row_of(round_(made)))[3], "B, rare input (`a view the trigger writes`), introduced")

    def test_a_pipe_and_a_line_break_in_the_name_stay_one_cell(self):
        made = finding("B", rare_input=True, rare_input_named="a | b\nand\r\n  c|")
        row = row_of(round_(made))
        self.assertEqual(len(cells(row)), 6, row)
        self.assertEqual(cells(row)[3], "B, rare input (`a \\| b and c\\|`)")
        self.assertEqual(len(rr.table(round_(made)).splitlines()), 5)

    def test_the_input_is_a_code_span_that_shows_html_as_written(self):
        # A code span is literal: no comment, tag or entity is markup or decoded in it.
        for name in ("a stored <!-- generated --> marker", "a <details> tag", "an &lt; entity & more"):
            made = finding("B", rare_input=True, rare_input_named=name)
            self.assertEqual(cells(row_of(round_(made)))[3], f"B, rare input (`{name}`)")

    def test_a_backtick_in_the_name_cannot_close_the_span(self):
        for name, shown in (
            ("a ` b", "``a ` b``"),
            ("a `` b ` c", "```a `` b ` c```"),
            ("`a", "`` `a ``"),  # padded: the space on each side is stripped by CommonMark
            ("a`", "`` a` ``"),
            ("`", "`` ` ``"),
            ("``x``", "``` ``x`` ```"),
        ):
            self.assertEqual(rr.evidence(name), shown, name)
            made = finding("B", rare_input=True, rare_input_named=name)
            self.assertEqual(cells(row_of(round_(made)))[3], f"B, rare input ({shown})", name)

    def test_the_span_is_one_line_and_one_cell(self):
        self.assertEqual(rr.evidence("a\n\tb   c"), "`a b c`")
        self.assertEqual(rr.evidence("x | y"), "`x \\| y`")
        self.assertEqual(rr.evidence("a\\| b"), "`a\\\\| b`")  # a backslash before a pipe: both kept

    @unittest.skipUnless(markdown_it is not None, "markdown-it-py is not installed")
    def test_the_rendered_cell_shows_the_input_as_written(self):
        parser = markdown_it.MarkdownIt("commonmark", {"html": True}).enable("table")
        for name, shown in (
            ("a stored <!-- generated --> marker", "a stored &lt;!-- generated --&gt; marker"),
            ("a <details> tag", "a &lt;details&gt; tag"),
            ("an &lt; entity", "an &amp;lt; entity"),
            ("x | y", "x | y"),
            ("a ` b", "a ` b"),
            ("`a", "`a"),
            ("a`", "a`"),
            ("a `` b ` c", "a `` b ` c"),
            ("a\\| b", "a\\| b"),
        ):
            made = finding("B", introduced=True, rare_input=True, rare_input_named=name)
            html = parser.render(rr.table(round_(made)))
            self.assertIn(f"<code>{shown}</code>", html, name)
            self.assertNotIn("<!--", html)
            self.assertNotIn("<details", html)
            self.assertEqual(html.count("<td"), 6, name)

    def test_a_no_prints_no_input_and_no_label(self):
        for made in (
            finding("B", introduced=True),
            finding("B", rare_input=False, rare_input_named="never shown"),
        ):
            row = row_of(round_(made))
            self.assertNotIn("rare", row)
            self.assertNotIn("never shown", row)
            self.assertNotIn("(", cells(row)[3])

    def test_the_reviewers_input_is_shown_when_the_reviewers_answers_stand(self):
        # The reviewer's A (9 - 2) beats the author's C (5 + 1): the reviewer's answers stand.
        higher = finding(
            "C",
            introduced=True,
            rare_input=True,
            rare_input_named="the author's input",
            reviewer=answers("A", rare_input=True, rare_input_named="the reviewer's input"),
        )
        self.assertIs(rr.score(higher)[1], higher["reviewer"])
        row = row_of(round_(higher))
        self.assertEqual(cells(row)[3], "A, rare input (`the reviewer's input`), the reviewer's")
        self.assertNotIn("the author's input", row)

    def test_the_authors_input_is_shown_when_a_disagreement_lets_it_stand(self):
        argued = finding(
            "E",
            rare_input=True,
            rare_input_named="the author's input",
            reviewer=answers("E", rare_input=True, rare_input_named="the reviewer's input", introduced=True),
            disagreement="it was not introduced",
        )
        self.assertIs(rr.score(argued)[1], argued)
        row = row_of(round_(argued))
        self.assertIn("rare input (`the author's input`)", row)
        self.assertNotIn("the reviewer's input", row)
        self.assertIn("Against the reviewer's answers: it was not introduced", row)

    def test_nothing_else_the_row_prints_from_the_answers_is_free_text(self):
        # The impact is one of the table's names and the labels come from its questions.
        made = finding("B", unreachable=True, second_condition=True, introduced=True, no_remedy=True)
        self.assertEqual(cells(row_of(round_(made)))[3], "B, unreachable, second condition, introduced, no remedy")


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

    def test_a_record_with_a_rare_input_is_printed_and_a_refused_one_exits_two(self):
        named = finding("B", introduced=True, second_condition=True, rare_input=True, rare_input_named="x")
        ran = self.run_on(record(round_(named, reviewed=HEAD)))
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.assertIn("| B, second condition, rare input (`x`), introduced | 5 | Deferred: #1. |", ran.stdout)
        bare = finding("B", rare_input=True)
        ran = self.run_on(record(round_(bare)))
        self.assertEqual(ran.returncode, 2)
        self.assertIn("names no input", ran.stderr)
        self.assertIn("no count is given", ran.stdout)
        remedyless = finding("A", rare_input=True, rare_input_named="x", no_remedy=True)
        ran = self.run_on(record(round_(remedyless)))
        self.assertEqual(ran.returncode, 2)
        self.assertIn("impact A with no remedy", ran.stderr)

    def test_an_old_record_prints_the_same_scores(self):
        old = finding("B", introduced=True, second_condition=True)
        ran = self.run_on(record(round_(old)))
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.assertIn("| B, second condition, introduced | 7 | Fixed in `abc1234`. |", ran.stdout)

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
