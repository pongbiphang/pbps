#!/usr/bin/env python3
"""Tests for scripts/check_gate_needs.py. Run: python3 scripts/check_gate_needs_test.py"""

import importlib.util
import tempfile
import unittest
from pathlib import Path

import gate_rerun

spec = importlib.util.spec_from_file_location(
    "check_gate_needs", Path(__file__).with_name("check_gate_needs.py")
)
gn = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gn)

WORKFLOW = """name: ci
on: push

jobs:
  # A comment between jobs.
  lint:
    runs-on: ubuntu-latest
    steps:
      - run: echo lint

  live:
    needs: lint
    services:
      mssql:
        image: x
    steps:
      - run: echo live

  gate:
    name: ci-gate
    needs: [lint, live]
    steps:
      - run: echo gate
"""


class GateNeeds(unittest.TestCase):
    def test_a_gate_that_waits_on_every_job_passes(self):
        self.assertEqual(gn.problems(WORKFLOW), [])

    def test_a_job_missing_from_the_gate_is_named(self):
        text = WORKFLOW.replace("needs: [lint, live]", "needs: [lint]")
        self.assertEqual(gn.problems(text), ["`gate.needs` is missing job `live`"])

    def test_a_new_job_added_without_the_gate_is_named(self):
        text = WORKFLOW.replace(
            "  gate:\n", "  extra:\n    steps:\n      - run: echo extra\n\n  gate:\n"
        )
        self.assertEqual(gn.problems(text), ["`gate.needs` is missing job `extra`"])

    def test_a_commented_or_quoted_job_key_is_still_a_job(self):
        for key in ("extra: # Linux-only", '"extra":', "'extra':  # quoted"):
            text = WORKFLOW.replace(
                "  gate:\n", f"  {key}\n    steps:\n      - run: echo extra\n\n  gate:\n"
            )
            self.assertEqual(gn.problems(text), ["`gate.needs` is missing job `extra`"], key)

    def test_an_indented_blank_line_is_not_a_declaration(self):
        for blank in ("  ", "    ", "  \t", "\t"):
            text = WORKFLOW.replace("\n\n  live:\n", f"\n{blank}\n  live:\n")
            self.assertEqual(gn.problems(text), [], repr(blank))

    def test_an_unreadable_job_declaration_fails_rather_than_folding(self):
        text = WORKFLOW.replace(
            "  gate:\n", "  extra : {}\n\n  gate:\n"
        )
        self.assertEqual(gn.problems(text), ["unrecognized job declaration: 'extra : {}'"])

    def test_a_service_or_step_key_is_not_a_job(self):
        # `mssql:` under `services:` is indented deeper than a job key.
        self.assertNotIn("mssql", gn.jobs(WORKFLOW))

    def test_a_needs_entry_naming_no_job_is_named(self):
        text = WORKFLOW.replace("needs: [lint, live]", "needs: [lint, live, gone]")
        self.assertEqual(gn.problems(text), ["`gate.needs` names no such job `gone`"])

    def test_an_unreadable_needs_shape_fails_rather_than_passing(self):
        text = WORKFLOW.replace("needs: [lint, live]", "needs:\n      - lint\n      - live")
        self.assertEqual(gn.problems(text), ["`gate.needs` is not one `[a, b, ...]` list"])

    def test_a_gate_with_no_needs_fails_rather_than_passing(self):
        # Without `needs` the gate waits on nothing and its own success check
        # passes on an empty set, so the checker is the only thing left.
        text = WORKFLOW.replace("    needs: [lint, live]\n", "")
        self.assertEqual(gn.problems(text), ["`gate.needs` is not one `[a, b, ...]` list"])

    def test_a_missing_gate_fails_rather_than_passing(self):
        text = WORKFLOW.replace("  gate:\n", "  other:\n")
        self.assertEqual(gn.problems(text), ["no `gate` job"])

    def test_the_repository_workflow_passes(self):
        self.assertEqual(gn.problems(gn.WORKFLOW.read_text(encoding="utf-8")), [])


# A `scripts/*_test.py` that no lint or quick step names is never run (#2947).
# These are not steps of their own: each is imported by the test file named
# beside it, whose `load_tests` adds it to that file's own run.
RUN_BY_ANOTHER = {
    "ignored_test_inventory_closed_test.py": "ignored_test_inventory_test.py",
    "ignored_test_inventory_history_test.py": "ignored_test_inventory_test.py",
    "ignored_test_inventory_obligations_test.py": "ignored_test_inventory_test.py",
}


def unrun_script_tests(scripts, steps, exempt=RUN_BY_ANOTHER):
    """The tests under `scripts` that no step runs and that nothing exempts,
    then the exemptions that do not hold: no such file, a step runs it now,
    or the file said to run it has no step or does not import it."""
    tests = {p.name for p in scripts.glob("*_test.py")}
    ran = {step.rsplit("/", 1)[-1] for step in steps}

    def holds(name, runner):
        return (name in tests and name not in ran and runner in ran
                and f"import {name[:-3]} " in (scripts / runner).read_text(encoding="utf-8"))

    return (sorted(tests - ran - set(exempt)),
            sorted(name for name, runner in exempt.items() if not holds(name, runner)))


class EveryScriptTestRuns(unittest.TestCase):
    def test_every_script_test_has_a_step_or_a_reason(self):
        root = Path(__file__).resolve().parents[1]
        steps = gate_rerun.python_checks(root)
        self.assertEqual(unrun_script_tests(root / "scripts", steps), ([], []))

    def test_an_unlisted_test_file_is_named(self):
        with tempfile.TemporaryDirectory() as tmp:
            scripts = Path(tmp)
            for name in ("a_test.py", "b_test.py", "not_a_test_helper.py"):
                (scripts / name).write_text("")
            self.assertEqual(unrun_script_tests(scripts, ["scripts/a_test.py"], {}), (["b_test.py"], []))

    def test_an_exemption_that_does_not_hold_is_named(self):
        with tempfile.TemporaryDirectory() as tmp:
            scripts = Path(tmp)
            (scripts / "a_test.py").write_text("import held_test as held\n")
            for name in ("held_test.py", "dropped_test.py", "orphan_test.py"):
                (scripts / name).write_text("")
            exempt = {
                "held_test.py": "a_test.py",
                "a_test.py": "a_test.py",        # a step runs it now
                "gone_test.py": "a_test.py",     # no such file
                "dropped_test.py": "a_test.py",  # a_test.py does not import it
                "orphan_test.py": "b_test.py",   # the file said to run it has no step
            }
            self.assertEqual(unrun_script_tests(scripts, ["scripts/a_test.py"], exempt),
                             ([], ["a_test.py", "dropped_test.py", "gone_test.py", "orphan_test.py"]))


if __name__ == "__main__":
    unittest.main()
