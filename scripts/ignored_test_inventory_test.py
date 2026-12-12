#!/usr/bin/env python3
"""Negative controls for discovery and the supported scheduling-witness syntax."""

import copy
import json
import os
import re
import shutil
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import ignored_test_inventory as audit


KEY = ("demo", "lib", "demo")
SCHEDULING_KEYS = ("if", "run", "continue-on-error", "strategy", "matrix", "include", "exclude", "runs-on", "steps")
WORKFLOW = """jobs:
  live:
    runs-on: ubuntu-latest
    steps:
      - run: cargo test -p demo --lib -- --ignored
"""


class Ownership(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        (self.root / ".github/workflows").mkdir(parents=True)
        self.workflow = self.root / ".github/workflows/ci.yml"
        self.workflow.write_text(WORKFLOW, encoding="utf-8")
        self.inventory = {
            "version": 1,
            "owners": {"live": {"platform": "linux", "fixture": "Owned test database", "job": "live"}},
            "groups": [{"target": list(KEY), "owner": "live", "validate_on": "linux",
                        "ignored_on": ["linux", "win32", "darwin"], "cases": ["owned"]}],
        }
        self.targets = {KEY: {"all": {"owned", "ordinary"}, "ignored": {"owned"}}}

    def check(self, platform="linux"):
        return audit.validate(self.root, self.inventory, self.targets, platform)

    def test_compiled_ignored_case_has_a_real_owner(self):
        self.assertEqual(self.check(), 1)

    def test_ordinary_owners_cannot_hide_ignored_cases_on_their_execution_platform(self):
        self.inventory["owners"]["live"]["ordinary"] = True
        self.workflow.write_text(WORKFLOW.replace(
            "cargo test -p demo --lib -- --ignored", "cargo test --workspace --all-targets"))
        for platform in ("linux", "win32", "darwin"):
            with self.subTest(platform=platform):
                with self.assertRaisesRegex(audit.InventoryError, "ordinary runner skips ignored"):
                    self.check(platform)

    def test_ordinary_owners_may_run_cases_ignored_only_on_another_platform(self):
        self.inventory["owners"]["live"]["ordinary"] = True
        self.inventory["groups"][0]["ignored_on"] = ["darwin"]
        self.targets[KEY]["ignored"].clear()
        self.workflow.write_text(WORKFLOW.replace(
            "cargo test -p demo --lib -- --ignored", "cargo test --workspace --all-targets"))
        for platform in ("linux", "win32"):
            with self.subTest(platform=platform):
                self.assertEqual(self.check(platform), 1)

    def test_new_case_is_refused_until_an_owner_is_registered(self):
        self.targets[KEY]["all"].add("orphan")
        self.targets[KEY]["ignored"].add("orphan")
        with self.assertRaisesRegex(audit.InventoryError, "no execution owner"):
            self.check()

    RUNNER = """def run_case(binary, test):
    pass


def main():
    run_case("lib", "one::first")
    run_case("flow", "two::second")
    raise RuntimeError("no qualification case ran")


if __name__ == "__main__":
    main()
"""

    def two_target_runner(self):
        """A Windows script owner whose runner selects the cases of two targets (#2491)."""
        flow = ("demo", "test", "flow")
        (self.root / "scripts").mkdir(exist_ok=True)
        (self.root / "scripts/runner.py").write_text(self.RUNNER, encoding="utf-8")
        self.workflow.write_text(WORKFLOW + """  win:
    runs-on: windows-2025
    steps:
      - run: python3 scripts/runner.py
""", encoding="utf-8")
        self.inventory["owners"]["win"] = {
            "platform": "win32", "fixture": "Owned runner", "job": "win", "script": "scripts/runner.py",
            "selection": {"kind": "calls", "file": "scripts/runner.py", "scope": "main",
                          "callee": "run_case", "argument": 1},
            "witnesses": [
                {"file": "scripts/runner.py", "language": "python", "scope": "<module>", "requires": ["main()"]},
                {"file": "scripts/runner.py", "language": "python", "scope": "main",
                 "requires": ['raise RuntimeError("no qualification case ran")']}]}
        self.inventory["groups"] += [
            {"target": list(KEY), "owner": "win", "validate_on": "win32", "ignored_on": ["win32"],
             "cases": ["one::first"]},
            {"target": list(flow), "owner": "win", "validate_on": "win32", "ignored_on": ["win32"],
             "cases": ["two::second"]}]
        self.targets[KEY] = {"all": {"owned", "ordinary", "one::first"}, "ignored": {"owned", "one::first"}}
        self.targets[flow] = {"all": {"two::second"}, "ignored": {"two::second"}}
        return flow

    def test_one_runner_may_select_the_cases_of_several_targets(self):
        self.two_target_runner()
        self.assertEqual(self.check("win32"), 3)

    def test_a_selected_case_no_target_has_is_still_a_stale_selector(self):
        self.two_target_runner()
        (self.root / "scripts/runner.py").write_text(
            self.RUNNER.replace('    raise', '    run_case("flow", "three::gone")\n    raise'), encoding="utf-8")
        with self.assertRaisesRegex(audit.InventoryError, r"stale runner selector: win: \['three::gone'\]"):
            self.check("win32")

    def test_removed_case_and_wrong_target_are_stale_not_empty_success(self):
        for mutate in (lambda: self.targets[KEY]["all"].clear(),
                       lambda: self.inventory["groups"][0]["target"].__setitem__(2, "missing")):
            with self.subTest(mutation=mutate):
                old_targets, old_inventory = copy.deepcopy(self.targets), copy.deepcopy(self.inventory)
                mutate()
                with self.assertRaisesRegex(audit.InventoryError, "stale case/target"):
                    self.check()
                self.targets, self.inventory = old_targets, old_inventory

    def test_a_removed_runner_or_an_echo_or_comment_is_not_execution(self):
        for line in ("echo done", '# cargo test -p demo --lib -- --ignored',
                     'echo "cargo test -p demo --lib -- --ignored"'):
            with self.subTest(line=line):
                self.workflow.write_text(WORKFLOW.replace("cargo test -p demo --lib -- --ignored", line))
                with self.assertRaisesRegex(audit.InventoryError, "no longer executes"):
                    self.check()

    def test_skip_exact_and_substring_filters_match_libtest(self):
        for arguments in ("--ignored --skip owned", "--ignored --exact own", "--ignored missing"):
            with self.subTest(arguments=arguments):
                self.workflow.write_text(WORKFLOW.replace("--ignored", arguments))
                with self.assertRaisesRegex(audit.InventoryError, "no longer executes"):
                    self.check()
        for arguments in ("--ignored --exact owned", "--ignored own --test-threads=1"):
            self.workflow.write_text(WORKFLOW.replace("--ignored", arguments))
            self.assertEqual(self.check(), 1)

    def test_cargo_filter_cannot_claim_an_unexecuted_case(self):
        for name in ("missing", "own"):
            self.workflow.write_text(WORKFLOW.replace("--lib --", f"--lib {name} --")
                                     .replace("--ignored", "--ignored --exact"))
            with self.subTest(name=name):
                with self.assertRaisesRegex(audit.InventoryError, "no longer executes"):
                    self.check()
        self.workflow.write_text(WORKFLOW.replace("--lib --", "--lib owned --"))
        self.assertEqual(self.check(), 1)

    def test_profile_and_named_multiline_steps_keep_the_same_selection(self):
        self.workflow.write_text(WORKFLOW.replace(
            "      - run: cargo test -p demo --lib -- --ignored",
            "      - name: selected\n        run: |\n          cargo test --profile live-test -p demo --lib -- \\\n            --ignored --exact owned | tee results.log"))
        self.assertEqual(self.check(), 1)

    def test_disabled_or_wrong_platform_jobs_cannot_own_a_case(self):
        for workflow in (WORKFLOW.replace("    steps:", "    if: false\n    steps:"),
                         WORKFLOW.replace("      - run:", "      - name: disabled\n        if: false\n        run:"),
                         WORKFLOW.replace("ubuntu-latest", "windows-latest")):
            with self.subTest(workflow=workflow):
                self.workflow.write_text(workflow)
                with self.assertRaises(audit.InventoryError):
                    self.check()

    def test_a_job_omitted_only_from_pull_requests_still_owns_its_cases(self):
        self.workflow.write_text(WORKFLOW.replace(
            "    steps:", "    if: ${{ github.event_name != 'pull_request' }}\n    steps:"))
        self.assertEqual(self.check(), 1)

    def test_any_other_job_condition_is_refused(self):
        for condition in ("${{ github.event_name == 'pull_request' }}",
                          "${{ github.event_name != 'merge_group' }}",
                          "github.event_name != 'pull_request'",
                          "${{ github.event_name != 'pull_request' && false }}",
                          "${{ always() }}"):
            with self.subTest(condition=condition):
                self.workflow.write_text(WORKFLOW.replace("    steps:", f"    if: {condition}\n    steps:"))
                with self.assertRaisesRegex(audit.InventoryError, "conditional owner job needs an explicit audit"):
                    self.check()

    def test_continue_on_error_over_an_owner_is_refused(self):
        # It runs the cases and keeps their failure out of the job's result,
        # which `ci-gate` reads (#1380): on the step, on the job, and as a
        # matrix expression on the job.
        matrix = "    strategy:\n      matrix:\n        x: [a, b]\n"
        for workflow in (WORKFLOW.replace("      - run:", "      - continue-on-error: true\n        run:"),
                         WORKFLOW.replace("      - run:", "      - name: selected\n        continue-on-error: true\n        run:"),
                         WORKFLOW.replace("    steps:", "    continue-on-error: true\n    steps:"),
                         WORKFLOW.replace("    steps:", matrix + "    continue-on-error: ${{ matrix.x == 'a' }}\n    steps:"),
                         # The value on the next line, which YAML reads as `true` too.
                         WORKFLOW.replace("    steps:", "    continue-on-error:\n      true\n    steps:"),
                         WORKFLOW.replace("      - run:", "      - continue-on-error:\n          true\n        run:")):
            with self.subTest(workflow=workflow):
                self.workflow.write_text(workflow)
                with self.assertRaisesRegex(audit.InventoryError, "continue-on-error needs an explicit execution audit"):
                    self.check()

    def test_an_alternate_spelling_of_an_audited_key_is_refused(self):
        # YAML reads `key : v` and a quoted key as `key: v`, which the
        # readings find by that spelling only (#1863): on the job and on the
        # step, for the key #1863 names and for the others the audit reads.
        matrix = "    strategy:\n      matrix:\n        x: [a]\n"
        for workflow in (WORKFLOW.replace("    steps:", "    continue-on-error : true\n    steps:"),
                         WORKFLOW.replace("    steps:", "    'continue-on-error': true\n    steps:"),
                         WORKFLOW.replace("    steps:", '    "continue-on-error" : true\n    steps:'),
                         WORKFLOW.replace("      - run:", "      - continue-on-error : true\n        run:"),
                         WORKFLOW.replace("      - run:", "      - name: selected\n        'continue-on-error': true\n        run:"),
                         WORKFLOW.replace("    steps:", "    if : false\n    steps:"),
                         WORKFLOW.replace("      - run:", "      - name: disabled\n        'if': false\n        run:"),
                         WORKFLOW.replace("      - run:", "      - 'run':"),
                         WORKFLOW.replace("    steps:", "    strategy :\n      matrix:\n        x: [a]\n    steps:"),
                         WORKFLOW.replace("    steps:", matrix.replace("      matrix:", "      'matrix':") + "    steps:"),
                         WORKFLOW.replace("    steps:", matrix + "        'include': []\n    steps:"),
                         WORKFLOW.replace("    runs-on:", "    runs-on :"),
                         # A key after a block scalar ends is read again.
                         WORKFLOW.replace("      - run:", "      - name: |\n          text\n        'if': false\n        run:")):
            with self.subTest(workflow=workflow):
                self.workflow.write_text(workflow)
                with self.assertRaisesRegex(audit.InventoryError, "an alternate spelling of a key needs an explicit audit"):
                    self.check()
        # Negative: the canonical spelling, a value holding a colon, and a key
        # the audit does not read pass as before.
        for workflow in (WORKFLOW.replace("    steps:", "    continue-on-error: false\n    steps:"),
                         WORKFLOW.replace("      - run:", "      - name: 'a: b'\n        run:"),
                         WORKFLOW.replace("    steps:", "    'timeout-minutes' : 5\n    steps:"),
                         # A block scalar's text is not a key, whatever it spells.
                         WORKFLOW.replace("      - run: cargo test -p demo --lib -- --ignored",
                                          "      - run: |\n          cat > out.yml <<'EOF'\n          \"run\" : value\n"
                                          "          'continue-on-error': x\n          EOF\n          cargo test -p demo --lib -- --ignored")):
            with self.subTest(workflow=workflow):
                self.workflow.write_text(workflow)
                self.assertEqual(self.check(), 1)

    def test_continue_on_error_that_hides_no_case_failure_is_accepted(self):
        # A literal false keeps failures, and a step that runs no command an
        # owner could be hides none.
        for workflow in (WORKFLOW.replace("    steps:", "    continue-on-error: false\n    steps:"),
                         WORKFLOW.replace("      - run:", "      - continue-on-error: ${{ false }}\n        run:"),
                         WORKFLOW.replace("      - run:", "      - continue-on-error: true\n        run: echo warming up\n      - run:")):
            with self.subTest(workflow=workflow):
                self.workflow.write_text(workflow)
                self.assertEqual(self.check(), 1)

    def test_unrelated_mapping_keys_do_not_change_execution_ownership(self):
        positions = {
            "job-env-block": "    env:\n      ENTRY\n",
            "job-env-flow": "    env: { ENTRY }\n",
            "step-env-block": "    steps:\n      - env:\n          ENTRY\n        run: echo setup\n",
            "step-env-flow": "    steps:\n      - env: { ENTRY }\n        run: echo setup\n",
            "with-block": "    steps:\n      - uses: demo/action@v1\n        with:\n          ENTRY\n",
            "with-flow": "    steps:\n      - uses: demo/action@v1\n        with: { ENTRY }\n",
            "with-flow-multiline": "    steps:\n      - uses: demo/action@v1\n        with: {\n          ENTRY\n        }\n",
            "services-block": "    services:\n      database:\n        env:\n          ENTRY\n",
            "services-flow": "    services: { database: { env: { ENTRY } } }\n",
            "nested-path-names": "    env:\n      strategy:\n        matrix:\n          steps:\n            - ENTRY\n",
        }
        for position, template in positions.items():
            for key in SCHEDULING_KEYS:
                for spelling in key_spellings(key):
                    with self.subTest(position=position, key=key, spelling=spelling):
                        extra = template.replace("ENTRY", spelling + ": value")
                        # Step templates already introduce steps; retain the
                        # actual owner after the unrelated setup/action step.
                        workflow = WORKFLOW.replace("    steps:\n", extra if "    steps:\n" in extra
                                                    else extra + "    steps:\n")
                        self.workflow.write_text(workflow)
                        self.assertEqual(self.check(), 1)

        # Colons, braces and commas inside scalars are values, not entries;
        # opaque mappings need not use the scheduling reader's key grammar.
        for value in ('{ ? [a, b] : { "if": x } }',
                      '{ text: "} , \\\"if\\\": false", other: { \'run\': value } }',
                      '{ text: \'a\'\'b, }\', other: { "if": x } }'):
            with self.subTest(value=value):
                self.workflow.write_text(WORKFLOW.replace("    steps:", f"    env: {value}\n    steps:"))
                self.assertEqual(self.check(), 1)
        for scalar in ('"text\n        \'if\': x\n        text"',
                       "'text\n        \"if\": x\n        text'", "|\n          \"if\": false"):
            with self.subTest(scalar=scalar):
                self.workflow.write_text(WORKFLOW.replace("      - run:", f"      - name: {scalar}\n        run:"))
                self.assertEqual(self.check(), 1)

    def test_matrix_condition_must_have_an_executed_variant(self):
        workflow = WORKFLOW.replace("    steps:", "    strategy:\n      matrix:\n        engine: [pg, mssql]\n    steps:")
        workflow = workflow.replace("      - run:", "      - name: selected\n        if: matrix.engine == 'pg'\n        run:")
        self.workflow.write_text(workflow)
        self.assertEqual(self.check(), 1)
        self.workflow.write_text(workflow.replace("[pg, mssql]", "[mssql]"))
        with self.assertRaisesRegex(audit.InventoryError, "no longer executes"):
            self.check()

    def test_any_matrix_axis_and_conjunctions_execute_only_with_every_value_present(self):
        workflow = WORKFLOW.replace("    steps:", "    strategy:\n      fail-fast: false\n      matrix:\n"
                                    "        engine: [pg, mssql]\n        half: [first, second]\n    steps:")
        for condition in ("matrix.half == 'second'", "matrix.engine == 'pg' && matrix.half == 'second'",
                          "matrix.engine == 'pg' && matrix.engine == 'pg'"):
            with self.subTest(condition=condition):
                self.workflow.write_text(workflow.replace(
                    "      - run:", f"      - name: selected\n        if: {condition}\n        run:"))
                self.assertEqual(self.check(), 1)
        for condition in ("matrix.half == 'third'", "matrix.engine == 'pg' && matrix.half == 'third'",
                          "matrix.suite == 'second'", "matrix.engine == 'pg' || matrix.half == 'second'",
                          "matrix.engine == 'pg' && matrix.engine == 'mssql'"):
            with self.subTest(condition=condition):
                self.workflow.write_text(workflow.replace(
                    "      - run:", f"      - name: selected\n        if: {condition}\n        run:"))
                with self.assertRaisesRegex(audit.InventoryError, "no longer executes"):
                    self.check()

    def test_a_matrix_axis_the_audit_cannot_read_is_refused(self):
        for axis in ("suite: ${{ fromJSON(needs.plan.outputs.suites) }}", "suite:\n          - a",
                     "suite: ['a,b']", "suite: [\"a,b\"]", "suite: [a, 'b']", "suite: [a, ]",
                     "suite: [true]", "suite: [a, Off]", "suite: [null]", "suite: [1]", "suite: [1.0]",
                     "suite: [.inf]", "suite: [~]"):
            with self.subTest(axis=axis):
                self.workflow.write_text(WORKFLOW.replace(
                    "    steps:", "    strategy:\n      matrix:\n        " + axis + "\n    steps:"))
                with self.assertRaisesRegex(audit.InventoryError, "matrix"):
                    self.check()

    def test_a_matrix_definition_the_audit_cannot_consume_is_refused(self):
        for strategy in ("    strategy:\n      matrix: ${{ fromJSON(needs.plan.outputs.matrix) }}\n",
                         "    strategy:\n      matrix: {suite: []}\n",
                         "    strategy:\n      fail-fast: false\n",
                         "    strategy: {matrix: {suite: []}}\n",
                         "    strategy: ${{ fromJSON(needs.plan.outputs.strategy) }}\n"):
            with self.subTest(strategy=strategy):
                self.workflow.write_text(WORKFLOW.replace("    steps:", strategy + "    steps:"))
                with self.assertRaisesRegex(audit.InventoryError, "matrix"):
                    self.check()

    def test_shards_must_together_select_every_case(self):
        self.targets[KEY]["all"].add("owned_trigger")
        self.targets[KEY]["ignored"].add("owned_trigger")
        self.inventory["groups"][0]["cases"] = ["owned", "owned_trigger"]
        shards = ("      - run: cargo test -p demo --lib -- --ignored {}\n"
                  "        if: matrix.suite == 'a'\n"
                  "      - run: cargo test -p demo --lib -- --ignored {}\n"
                  "        if: matrix.suite == 'b'\n")
        workflow = WORKFLOW.replace("    steps:", "    strategy:\n      matrix:\n        suite: [a, b]\n    steps:")
        single = "      - run: cargo test -p demo --lib -- --ignored\n"
        self.workflow.write_text(workflow.replace(single, shards.format("trigger", "--skip trigger")))
        self.assertEqual(self.check(), 2)
        for first, second in (("trigger", "--skip own"), ("trigger", "--skip trigger --skip owned"),
                              ("routine", "--skip trigger")):
            with self.subTest(first=first, second=second):
                self.workflow.write_text(workflow.replace(single, shards.format(first, second)))
                with self.assertRaisesRegex(audit.InventoryError, "no longer executes"):
                    self.check()
        self.workflow.write_text(workflow.replace("[a, b]", "[a]").replace(
            single, shards.format("trigger", "--skip trigger")))
        with self.assertRaisesRegex(audit.InventoryError, "no longer executes"):
            self.check()

    def test_excluded_or_empty_matrix_is_not_assumed_to_execute(self):
        for matrix in ('engine: []', 'engine: [pg]\n        exclude: [{engine: pg}]'):
            self.workflow.write_text(WORKFLOW.replace(
                '    steps:', '    strategy:\n      matrix:\n        '+matrix+'\n    steps:'))
            with self.assertRaises(audit.InventoryError):
                self.check()

    def test_changed_ignore_condition_requires_inventory_review(self):
        self.targets[KEY]["ignored"].clear()
        with self.assertRaisesRegex(audit.InventoryError, "changed ignore condition"):
            self.check()

    def test_a_platform_only_case_is_checked_on_its_compiling_platform(self):
        self.workflow.write_text(WORKFLOW.replace("ubuntu-latest", "windows-latest"))
        self.inventory["owners"]["live"]["platform"] = "win32"
        self.inventory["groups"][0]["validate_on"] = "win32"
        self.inventory["groups"][0]["ignored_on"] = ["win32"]
        self.assertEqual(self.check("win32"), 1)
        self.targets = {}
        self.assertEqual(self.check("linux"), 1)
        with self.assertRaisesRegex(audit.InventoryError, "stale case/target"):
            self.check("win32")


    def test_duplicate_and_cyclic_owners_are_refused(self):
        self.inventory["groups"].append(copy.deepcopy(self.inventory["groups"][0]))
        with self.assertRaisesRegex(audit.InventoryError, "duplicate case"):
            self.check()
        self.inventory["groups"].pop()
        self.inventory["owners"]["live"]["parent"] = "live"
        with self.assertRaisesRegex(audit.InventoryError, "cycle"):
            self.check()

    def test_nested_helpers_require_a_scheduled_compiled_parent_and_live_call(self):
        script = self.root / "parent.rs"
        source = 'fn ordinary() { command.args(["--ignored", "--exact", "owned"]).spawn(); }'
        script.write_text(source)
        self.targets[KEY]["sources"] = {script.resolve()}
        self.inventory["owners"] = {
            "quick": {"platform": "linux", "fixture": "ordinary parent", "job": "live", "ordinary": True},
            "child": {"platform": "linux", "fixture": "parent-owned PID fixture", "parent": "quick",
                      "case": "owned", "parent_tests": [{"target": list(KEY), "case": "ordinary"}],
                      "witnesses": [{"file": "parent.rs", "language": "rust", "scope": "ordinary",
                                     "requires": ['command.args(["--ignored", "--exact", "owned"]).spawn()']}]},
        }
        self.inventory["groups"][0]["owner"] = "child"
        self.workflow.write_text(WORKFLOW.replace("cargo test -p demo --lib -- --ignored", "cargo test --workspace --all-targets"))
        self.assertEqual(self.check(), 1)
        script.write_text('fn ordinary() { /* command.args(["--ignored", "--exact", "owned"]).spawn(); */ }')
        with self.assertRaisesRegex(audit.InventoryError, "removed invocation"):
            self.check()
        script.write_text(source)
        self.targets[KEY]["sources"].clear()
        with self.assertRaisesRegex(audit.InventoryError, "not compiled into its target"):
            self.check()
        self.targets[KEY]["sources"].add(script.resolve())
        self.targets[KEY]["all"].remove("ordinary")
        with self.assertRaisesRegex(audit.InventoryError, "missing parent test"):
            self.check()


def key_spellings(key):
    """The same spelling table applies at every mapping position."""
    return (key + " ", key + "\t", f'"{key}"', f"'{key}'", f'"{key}" ',
            '"' + ''.join(f'\\x{ord(char):02x}' for char in key) + '"',
            '"' + ''.join(f'\\u{ord(char):04x}' for char in key) + '"',
            '"' + ''.join(f'\\U{ord(char):08x}' for char in key) + '"',
            "'\\" + key + "'")


class WorkflowKeySpellings(unittest.TestCase):
    positions = {
        "job-block": "    ENTRY\n",
        "job-flow": "    { ENTRY }\n",
        "job-flow-after-opaque-value": "    { env: { 'if': x }, ENTRY }\n",
        "job-flow-multiline": "    {\n      ENTRY\n    }\n",
        "strategy-block": "    strategy:\n      ENTRY\n",
        "strategy-flow": "    strategy: { ENTRY }\n",
        "matrix-block": "    strategy:\n      matrix:\n        ENTRY\n",
        "matrix-flow": "    strategy: { matrix: { ENTRY } }\n",
        "step-first-key": "    steps:\n      - ENTRY\n",
        "step-later-key": "    steps:\n      - name: selected\n        ENTRY\n",
        "step-flow": "    steps:\n      - { ENTRY }\n",
        "step-flow-after-opaque-value": "    steps:\n      - { env: { 'run': x }, ENTRY }\n",
        "steps-flow-sequence": "    steps: [{ ENTRY }]\n",
        "step-flow-multiline": "    steps:\n      - { name: selected,\n          ENTRY }\n",
    }

    def test_every_audited_position_refuses_every_alternate_key_spelling(self):
        for position, template in self.positions.items():
            for key in SCHEDULING_KEYS:
                for spelling in key_spellings(key):
                    with self.subTest(position=position, key=key, spelling=spelling):
                        value = "true" if key == "continue-on-error" else "false"
                        source = "jobs:\n  live:\n" + template.replace("ENTRY", spelling + ": " + value)
                        with self.assertRaisesRegex(audit.InventoryError, "an alternate spelling of a key"):
                            list(audit.workflow_runs(source, "live"))
                        if position == "job-flow":
                            # Also exercise a flow value on the job header.
                            source = source.replace("live:\n    {", "live: {")
                            with self.assertRaisesRegex(audit.InventoryError, "an alternate spelling of a key"):
                                list(audit.workflow_runs(source, "live"))

        # JSON-style quoted keys may omit the space after their colon.
        for source in ('jobs:\n  live: {"if":false}\n',
                       'jobs:\n  live:\n    steps: [{"if":false}]\n'):
            with self.subTest(source=source), self.assertRaisesRegex(audit.InventoryError, "alternate spelling"):
                list(audit.workflow_runs(source, "live"))

    def test_a_hash_inside_a_scalar_is_text_and_only_a_separated_hash_comments(self):
        # Quoted/plain token state, not the previous character, decides
        # whether a hash can comment out delimiter-shaped text.
        for source, reading in (
            ('    env: { URL: https://example.test/#fragment }\n', {'env': {'URL': 'https://example.test/#fragment'}}),
            ('    steps:\n      - { name: build#1, run: echo }\n', {'steps': [{'name': 'build#1', 'run': 'echo'}]}),
            ('    steps: [{ name: a#b, run: echo }]\n', {'steps': [{'name': 'a#b', 'run': 'echo'}]}),
            ('    strategy: { matrix: { cell: [a#1, b#2] } }\n', {'strategy': {'matrix': {'cell': ['a#1', 'b#2']}}}),
            ('    env: { A: x # a comment\n      }\n', {'env': {'A': 'x'}}),
            ('    env: {# [ text\n      A: value}\n', {'env': {'A': 'value'}}),
            ('    env: { A: x,# [ text\n      B: y }\n', {'env': {'A': 'x', 'B': 'y'}}),
            ('    env: { A: [# { text\n      a] }\n', {'env': {'A': ['a']}}),
            ('    env: { A: []# [ text\n      , B: v }\n', {'env': {'A': [], 'B': 'v'}}),
            ('    env: { A: {}# { text\n      , B: v }\n', {'env': {'A': {}, 'B': 'v'}}),
            ('    env: { A: "x"# [ text\n      , B: v }\n', {'env': {'A': 'x', 'B': 'v'}}),
            ("    env: { A: 'x'# [ text\n      , B: v }\n", {'env': {'A': 'x', 'B': 'v'}}),
            ('    env: { "A":# [ text\n      v }\n', {'env': {'A': 'v'}}),
            ("    steps:\n      - { name: a # note\n          , 'if': false }\n", {'steps': [{'name': 'a', 'if': False}]}),
            ("    steps:\n      - { name: a:#b, 'if': false }\n", {'steps': [{'name': 'a:#b', 'if': False}]}),
            ("    steps:\n      - { name: a#b, 'if': false }\n", {'steps': [{'name': 'a#b', 'if': False}]}),
        ):
            self.assert_flow_reading(source, reading)

    def assert_flow_reading(self, source, reading):
        # The readings were measured with PyYAML 6.0.3, not inferred from
        # this scanner. JSON supplies an equivalent spelling without a
        # YAML dependency in CI; keep the scheduling container keys plain.
        equivalent = re.sub(r'"(strategy|matrix|steps|run)":', r"\1:", json.dumps(reading))
        steps = reading.get("steps", [])
        alternate = "if" in reading or any("if" in step for step in steps)
        for body in (source, equivalent):
            with self.subTest(source=body, expected_yaml=reading):
                if alternate:
                    with self.assertRaisesRegex(audit.InventoryError, "alternate spelling"):
                        audit.check_workflow_key_spellings(body, "live")
                else:
                    audit.check_workflow_key_spellings(body, "live")

    def test_plain_and_quoted_flow_scalars_preserve_the_measured_yaml_reading(self):
        # Each row gives the source, its decoded value, and its decoded
        # key. None marks a key form PyYAML rejects, not an absent key.
        readings = (
            ('a#b', 'a#b', 'a#b'),
            ('a#', 'a#', 'a#'),
            ('# note\n      text', 'text', 'text'),
            ("a'#b", "a'#b", "a'#b"),
            ('a"#b', 'a"#b', 'a"#b'),
            ("a'#", "a'#", "a'#"),
            ('a"#', 'a"#', 'a"#'),
            ("a'", "a'", "a'"),
            ('a"', 'a"', 'a"'),
            ("a'b", "a'b", "a'b"),
            ('a"b', 'a"b', 'a"b'),
            ("a 'b#c", "a 'b#c", "a 'b#c"),
            ('a "b#c', 'a "b#c', 'a "b#c'),
            ("a 'b'#c", "a 'b'#c", "a 'b'#c"),
            ('a "b"#c', 'a "b"#c', 'a "b"#c'),
            ("'a#b'", 'a#b', 'a#b'),
            ('"a#b"', 'a#b', 'a#b'),
            ("'a'# note\n      ", 'a', None),
            ('"a"# note\n      ', 'a', None),
            ('a:#b', 'a:#b', 'a:#b'),
            ('a:#', 'a:#', 'a:#'),
            ('-a#b', '-a#b', '-a#b'),
            ("a#'b", "a#'b", "a#'b"),
            ('a#"b', 'a#"b', 'a#"b'),
            ("a''#b", "a''#b", "a''#b"),
            ('a""#b', 'a""#b', 'a""#b'),
            ("a' # note\n      ", "a'", None),
            ('a" # note\n      ', 'a"', None),
        )
        for scalar, value, key in readings:
            self.assert_flow_reading("    env: { A: " + scalar + " }\n", {"env": {"A": value}})
            self.assert_flow_reading("    env: { A: [{ B: " + scalar + " }] }\n",
                                     {"env": {"A": [{"B": value}]}})
            self.assert_flow_reading("    steps: [{ name: " + scalar + ", 'if': false }]\n",
                                     {"steps": [{"name": value, "if": False}]})
            if key is not None:
                self.assert_flow_reading("    env: { " + scalar + ": v }\n", {"env": {key: "v"}})
                # Unsupported key tokens must refuse before a later condition
                # can disappear. Supported ones reach that alternate spelling.
                source = "    steps: [{ " + scalar + ": v, 'if': false }]\n"
                with self.subTest(source=source, expected_yaml={"steps": [{key: "v", "if": False}]}):
                    with self.assertRaisesRegex(audit.InventoryError,
                            "alternate spelling|unsupported flow mapping needs an explicit audit"):
                        audit.check_workflow_key_spellings(source, "live")

    def test_flow_indicators_leave_comments_and_scalar_text_in_the_measured_tokens(self):
        readings = (
            ('{# } [ "\n       A: v}', {'A': 'v'}),
            ('{A: v,# } [ "\n       B: w}', {'A': 'v', 'B': 'w'}),
            ('{A: [# } [ "\n       a]}', {'A': ['a']}),
            ('{A: []# } [ "\n       , B: v}', {'A': [], 'B': 'v'}),
            ('{A: {}# } [ "\n       , B: v}', {'A': {}, 'B': 'v'}),
            ('{"A":# } [ "\n       v}', {'A': 'v'}),
            ('{\'A\':# } [ "\n       v}', {'A': 'v'}),
            ('{A:#b}', {'A:#b': None}),
            ('{A: # } [ "\n       v}', {'A': 'v'}),
            ('[# } [ "\n       a]', ['a']),
            ('[a,# } [ "\n       b]', ['a', 'b']),
            ('[[]# } [ "\n       , b]', [[], 'b']),
            ('[{}# } [ "\n       , b]', [{}, 'b']),
            ('["a"# } [ "\n       , b]', ['a', 'b']),
            ('[\'a\'# } [ "\n       , b]', ['a', 'b']),
            ('{A: "}#x", B: "[\\"#x"}', {'A': '}#x', 'B': '["#x'}),
            ("{A: '}#x', B: '[a''#x'}", {'A': '}#x', 'B': "[a'#x"}),
            ('{"A":"#x"}', {'A': '#x'}),
            ('{A: a\n       "b#c}', {'A': 'a "b#c'}),
        )
        for flow, value in readings:
            self.assert_flow_reading("    env: " + flow + "\n", {"env": value})
            self.assert_flow_reading("    steps: [{ env: " + flow + ", 'if': false }]\n",
                                     {"steps": [{"env": value, "if": False}]})

    def test_an_embedded_quote_cannot_hide_a_later_scheduling_key(self):
        for source, reading in (
            ("    env: { URL: abc'#fragment }\n", {'env': {'URL': "abc'#fragment"}}),
            ('    env: { URL: ab"#c }\n', {'env': {'URL': 'ab"#c'}}),
            ("    steps:\n      - { name: a'#b, 'if': false }\n", {'steps': [{'name': "a'#b", 'if': False}]}),
        ):
            self.assert_flow_reading(source, reading)

    def test_only_yaml_separation_can_start_a_comment_in_a_plain_scalar(self):
        readings = (
            ("{ A: a'\u00a0#fragment }", "a'\u00a0#fragment"),
            ("{ A: a'\u2003#fragment }", "a'\u2003#fragment"),
            ("{ A: a'\u202f#fragment }", "a'\u202f#fragment"),
            ("{ A: a' # } [ text\n      }", "a'"),
            ("{ A: a'\n# } [ text\n      }", "a'"),
            ("{ A: a'\r# } [ text\r      }", "a'"),
            ("{ A: a'\x85# } [ text\x85      }", "a'"),
            ("{ A: a'\u2028# } [ text\u2028      }", "a'"),
            ("{ A: a'\u2029# } [ text\u2029      }", "a'"),
        )
        for flow, value in readings:
            self.assert_flow_reading("    env: " + flow + "\n", {"env": {"A": value}})
            # If text is mistaken for a comment, a loose `}` in a later block
            # scalar can balance the skipped collection and hide the condition.
            self.assert_flow_reading("    env: " + flow + "\n    'if': false\n    run: |\n      echo }\n",
                                     {"env": {"A": value}, "if": False, "run": "echo }\n"})

    def test_flow_tokens_requiring_another_scalar_grammar_are_refused_by_name(self):
        # PyYAML reads these as {"A": "}#text"}, {"A": "]#text"},
        # and {"A": "x", "B": "x"}; properties/aliases are outside the
        # bounded scanner. An incomplete quoted token also fails closed.
        for flow in ('{ A: !!str "}#text" }', '{ A: &value "]#text" }',
                     '{ A: &value x, B: *value }', '{ A: "unterminated }'):
            for source in ("    env: " + flow + "\n",
                           "    steps: [{ env: " + flow + ", 'if': false }]\n"):
                with self.subTest(source=source), self.assertRaisesRegex(
                        audit.InventoryError, "unsupported flow mapping needs an explicit audit"):
                    audit.check_workflow_key_spellings(source, "live")

    def test_canonical_and_distinct_quoted_keys_pass_the_spelling_guard(self):
        for position, template in self.positions.items():
            for key in (*SCHEDULING_KEYS, "'i''f'", '"i\'f"', "'timeout-minutes' "):
                with self.subTest(position=position, key=key):
                    audit.check_workflow_key_spellings(template.replace("ENTRY", key + ": value"), "live")


class QuotedShardMatrix(unittest.TestCase):
    def test_literal_digit_axes_expand_only_exact_known_references(self):
        workflow = """jobs:
  resolver:
    strategy:
      fail-fast: false
      matrix:
        shard: ['0', '1', '2']
    steps:
      - run: python3 scripts/live-shards.py ci "${{ matrix.shard }}/3" test -p demo --lib -- --ignored
"""
        scripts = list(audit.workflow_runs(workflow, "resolver"))
        self.assertEqual(len(scripts), 3)
        for index, script in enumerate(scripts):
            self.assertIn(f'"{index}/3"', script)
        conditional = workflow.replace('      - run:', "      - name: selected share\n        if: matrix.shard == '1'\n        run:")
        self.assertEqual(len(list(audit.workflow_runs(conditional, "resolver"))), 1)
        self.assertIn('"1/3"', next(audit.workflow_runs(conditional, "resolver")))
        with self.assertRaisesRegex(audit.InventoryError, "unknown matrix axis"):
            list(audit.workflow_runs(workflow.replace('matrix.shard', 'matrix.other'), "resolver"))
        for value in ("0", "'true'", "'a,b'", "'0/3'"):
            with self.subTest(value=value), self.assertRaises(audit.InventoryError):
                list(audit.workflow_runs(workflow.replace("'0', '1', '2'", value), "resolver"))


class CargoSelectors(unittest.TestCase):

    def test_ci_shards_are_real_owners_and_invalid_wrappers_are_refused(self):
        cargo = ["test", "-p", "demo", "--lib", "--", "--ignored"]
        expected = audit.cargo_selection(["cargo", *cargo])
        for index in range(3):
            self.assertEqual(audit.cargo_selection(
                ["python3", "scripts/live-shards.py", "ci", f"{index}/3", *cargo]), expected)
        for selector in ("3/3", "0/0", "bad", "0/"):
            with self.subTest(selector=selector):
                with self.assertRaises(audit.InventoryError):
                    audit.cargo_selection(["python3", "scripts/live-shards.py", "ci", selector, *cargo])
        self.assertIsNone(audit.cargo_selection(
            ["python3", "unrelated.py", "ci", "0/3", *cargo]))

    def test_ci_receipt_options_preserve_selection_and_reject_unknown_or_incomplete_options(self):
        cargo = ["test", "--profile", "live-test", "-p", "demo", "--lib", "--",
                 "--ignored", "recovery", "--skip", "express"]
        expected = audit.cargo_selection(["cargo", *cargo])
        prefix = ["python3", "scripts/live-shards.py", "ci"]
        self.assertEqual(audit.cargo_selection(
            [*prefix, "--allow-empty", "--output", "receipts", "--expected-tests", "6", "0/3", *cargo]), expected)
        for options in (["--output"], ["--unknown", "x"], ["--expected-tests", "no"],
                        ["--expected-tests", "0"], ["--output", "--expected-tests", "6"]):
            with self.subTest(options=options), self.assertRaises(audit.InventoryError):
                audit.cargo_selection([*prefix, *options, "0/3", *cargo])

    def test_ambiguous_or_unsupported_cargo_arguments_supply_no_owner(self):
        for arguments in (["--profile"], ["--profile", "--lib"], ["--profile="],
                          ["--package"], ["--test"], ["--bin"], ["--offline", "--offline"],
                          ["--unknown", "owned"], ["--help"],
                          ["owned", "other"], ["--test", "integration"],
                          ["--package", "other"], ["--lib"], ["--profile", "a", "--profile", "b"]):
            with self.subTest(arguments=arguments):
                with self.assertRaises(audit.InventoryError):
                    audit.cargo_selection(["cargo", "test", "-p", "demo", "--lib",
                                           *arguments, "--", "--ignored"])
        self.assertIsNone(audit.cargo_selection(
            ["cargo", "test", "-p", "demo", "--lib", "owned", "--no-run", "--", "--ignored"]))

    def test_supported_cargo_filters_agree_with_actual_executed_cases(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "src").mkdir()
            (root / "Cargo.toml").write_text(
                '[package]\nname="demo"\nversion="0.0.0"\nedition="2021"\n'
                '[profile.live-test]\ninherits="test"\n', encoding="utf-8")
            (root / "src/lib.rs").write_text(
                '#[test] #[ignore] fn owned() {}\n#[test] #[ignore] fn other() {}\n', encoding="utf-8")
            # Both directories are this fixture's own. `proof --python` exports a
            # per-tree build directory, and a configured `build.build-dir` (here the
            # fixture's own config, as a user's `$CARGO_HOME` one would be) would
            # otherwise share another run's binaries with it (#3164).
            # The override is relative too (Cargo runs with `cwd=root`): a build
            # directory is a template, and a temporary path may hold a brace.
            # Relative, so no native path is written into a TOML string: a Windows
            # path's backslashes would read as escapes. Cargo resolves it against
            # the directory that holds `.cargo`.
            shared = root / "shared-build"
            (root / ".cargo").mkdir()
            (root / ".cargo/config.toml").write_text(
                '[build]\nbuild-dir = "shared-build"\n', encoding="utf-8")
            environment = dict(os.environ, CARGO_TARGET_DIR=str(root / "target"),
                               CARGO_BUILD_BUILD_DIR="build")
            cases = [
                (["missing"], ["--ignored"], set()),
                (["owned"], ["--ignored"], {"owned"}),
                (["own"], ["--ignored"], {"owned"}),
                (["own"], ["--ignored", "--exact"], set()),
                (["owned"], ["--ignored", "--exact"], {"owned"}),
                (["missing"], ["--ignored", "owned"], {"owned"}),
                (["owned"], ["--ignored", "other"], {"owned", "other"}),
                (["owned"], ["--ignored", "--exact", "other"], {"owned", "other"}),
                (["owned"], ["--ignored", "--skip", "owned"], set()),
                (["owned"], ["--ignored", "--exact", "--skip", "owned"], set()),
                (["--profile", "live-test"], ["--ignored"], {"owned", "other"}),
                (["--profile", "live-test", "owned"], ["--ignored"], {"owned"}),
                (["--profile=live-test", "owned"], ["--ignored"], {"owned"}),
            ]
            # Compare skip behavior with libtest for either position of the
            # positive filter; exact mode applies to exclusions as well.
            for before, filters in [(["owned"], []), ([], ["owned"])]:
                for mode, skips, expected in [
                    ([], ["own"], set()),
                    (["--exact"], ["own"], {"owned"}),
                    (["--exact"], ["owned"], set()),
                    ([], ["missing"], {"owned"}),
                    (["--exact"], ["own", "other"], {"owned"}),
                    (["--exact"], ["missing", "owned"], set()),
                    ([], [""], set()),
                    (["--exact"], [""], {"owned"}),
                ]:
                    skip_args = [arg for skip in skips for arg in ("--skip", skip)]
                    cases.append((before, ["--ignored", *filters, *mode, *skip_args], expected))
            cases.extend([
                (["owned"], ["--ignored", "other", "--exact", "--skip", "own", "--skip", "other"], {"owned"}),
                (["owned"], ["--ignored", "other", "--skip", "own", "--skip", "other"], set()),
            ])
            for before, after, expected in cases:
                with self.subTest(before=before, after=after):
                    command = ["cargo", "test", "--offline", "-p", "demo", "--lib",
                               *before, "--", *after]
                    result = subprocess.run(command, cwd=root, env=environment, check=True,
                                            capture_output=True, text=True, timeout=120)
                    actual = set(re.findall(r"^test (\w+) \.\.\. ok$", result.stdout, re.M))
                    self.assertEqual(actual, expected, result.stdout + result.stderr)
                    selection = audit.cargo_selection(command)
                    self.assertEqual({name for name in ("owned", "other")
                                      if audit.selects(selection, KEY, name)}, actual)
            # The configured shared directory was never built into. A Cargo before
            # 1.91 has no build directory and builds in `target`, so only the shared
            # one's absence is required.
            self.assertFalse(shared.exists(), "the fixture built into the configured shared directory")


class SourceWitnesses(unittest.TestCase):
    def test_python_literals_comments_and_inactive_functions_are_not_calls(self):
        witness = audit.python_tokens('run(binary, "--ignored", "--exact", TEST)')
        for body in ('# run(binary, "--ignored", "--exact", TEST)\n    pass',
                     '"run(binary, ignored, exact, TEST)"',
                     'if False:\n        run(binary, "--ignored", "--exact", TEST)',
                     'def unused():\n        run(binary, "--ignored", "--exact", TEST)',
                     'if True:\n        if False:\n            run(binary, "--ignored", "--exact", TEST)',
                     'callback = lambda: run(binary, "--ignored", "--exact", TEST)'):
            with self.subTest(body=body):
                text = audit.python_scope('def main():\n    '+body+'\n', 'main')
                self.assertFalse(audit.contains(audit.python_tokens(text), witness))
        text = audit.python_scope('def main():\n    if True:\n        run(binary, "--ignored", "--exact", TEST)\n', 'main')
        self.assertTrue(audit.contains(audit.python_tokens(text), witness))

    def test_unreachable_script_guards_cannot_supply_an_execution_witness(self):
        witness = audit.python_tokens("main()")
        for source in ('if __name__ == "__never__": main()',
                       'if __name__ != "__main__": main()',
                       'if "__main__" != __name__: main()',
                       'if not __name__: main()',
                       'if True:\n    if __name__ == "imported": main()',
                       'if __name__ == "__main__": pass\nelse: main()'):
            with self.subTest(source=source):
                tokens = audit.python_tokens(audit.python_scope(source, "<module>"))
                self.assertFalse(audit.contains(tokens, witness))

    def test_canonical_module_entries_and_literal_branches_remain_witnesses(self):
        witness = audit.python_tokens("main()")
        for source in ('main()', 'if __name__ == "__main__": main()',
                       'if __name__ == "__main__": raise SystemExit(main())',
                       'if False: pass\nelif __name__ == "__main__": main()'):
            with self.subTest(source=source):
                tokens = audit.python_tokens(audit.python_scope(source, "<module>"))
                self.assertTrue(audit.contains(tokens, witness))
        for source in ('if "__main__" == __name__: main()',
                       'if __name__ != "imported": raise SystemExit(main())',
                       'if __name__ == "imported": pass\nelse: main()'):
            with self.subTest(noncanonical=source):
                tokens = audit.python_tokens(audit.python_scope(source, "<module>"))
                self.assertFalse(audit.contains(tokens, witness))

    def test_unknown_module_conditions_and_control_forms_supply_no_witness(self):
        witness = audit.python_tokens("main()")
        for source in ('if enabled: main()', 'if discover(): main()',
                       'if enabled: pass\nelse: main()',
                       'while __name__ == "imported": main()',
                       'for item in unknown: main()',
                       'try: pass\nexcept Exception: main()',
                       'with context(): main()',
                       'match __name__:\n    case "imported": main()'):
            with self.subTest(source=source):
                tokens = audit.python_tokens(audit.python_scope(source, "<module>"))
                self.assertFalse(audit.contains(tokens, witness))

    def test_module_guards_do_not_remove_function_runtime_branches_or_direct_calls(self):
        witness = audit.python_tokens("main()")
        source = 'if os.geteuid() != 0: parser.error("needs root")\nmain()'
        self.assertTrue(audit.contains(audit.python_tokens(audit.python_scope(source, "<module>")), witness))
        source = 'def fixture(args):\n    if args.native_host: main()'
        self.assertTrue(audit.contains(audit.python_tokens(audit.python_scope(source, "fixture")), witness))

    def test_a_rebound_module_name_is_not_assumed_to_be_the_script_entry(self):
        for binding in ('__name__ = "imported"', 'del __name__',
                        'import sys as __name__', 'from sys import version as __name__',
                        'def __name__(): pass', 'class __name__: pass',
                        'if enabled: __name__ = "imported"',
                        'try: pass\nexcept Exception as __name__: pass',
                        'match "imported":\n    case __name__: pass',
                        'def helper(value=(__name__ := "imported")): pass'):
            with self.subTest(binding=binding):
                with self.assertRaisesRegex(audit.InventoryError, "protected binding __name__"):
                    audit.python_scope(binding + '\nif __name__ == "__main__": main()', "<module>")
        for definition in ('def unused():\n    __name__ = "local"',
                           'unused = lambda: (__name__ := "local")'):
            source = definition + '\nif __name__ == "__main__": main()'
            with self.assertRaisesRegex(audit.InventoryError, "protected binding __name__"):
                audit.python_scope(source, "<module>")

    def test_module_witness_agrees_with_a_real_script_entry(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            script = root / "runner.py"
            witness = {"file": "runner.py", "language": "python", "scope": "<module>",
                       "requires": ["main()"]}
            for guard, runs in [('__name__ == "__main__"', True),
                                ('__name__ == "__never__"', False),
                                ('__name__ != "__main__"', False),
                                ('(1,) == [1]', False), ('[1] == (1,)', False)]:
                with self.subTest(guard=guard):
                    script.write_text('def main(): print("selected")\nif ' + guard + ': main()\n',
                                      encoding="utf-8")
                    actual = subprocess.run([sys.executable, str(script)], check=True,
                                            capture_output=True, text=True, timeout=10)
                    self.assertEqual(actual.stdout, "selected\n" if runs else "")
                    if runs:
                        audit.check_witness(root, witness)
                    else:
                        with self.assertRaisesRegex(audit.InventoryError, "removed invocation"):
                            audit.check_witness(root, witness)


    def test_rust_scope_ignores_nested_comments_raw_strings_and_other_functions(self):
        source = '''/* outer /* fn parent() { fake(); } */ still comment */
const DECOY: &str = r##"fn parent() { fake(); }"##;
fn other() { fake(); }
fn parent<'a>(x: &'a str) { let c = '}'; { real(x); } }
'''
        # Generic function witness scopes are deliberately not accepted: the
        # registered fixture functions have ordinary argument lists.
        with self.assertRaises(audit.InventoryError):
            audit.rust_scope(source, 'parent')
        source = source.replace("parent<'a>(x: &'a str)", 'parent(x: &str)')
        body = audit.rust_scope(source, 'parent')
        self.assertTrue(audit.contains(body, audit.rust_tokens('real(x)')))
        self.assertFalse(audit.contains(body, audit.rust_tokens('fake()')))
        for broken in ('/* unterminated', 'r###"unterminated', '"unterminated'):
            with self.assertRaises(audit.InventoryError):
                audit.rust_tokens(broken)

    def test_ambiguous_rust_module_functions_fail_instead_of_picking_one(self):
        with self.assertRaisesRegex(audit.InventoryError, 'ambiguous'):
            audit.rust_scope('mod a { fn child() {} } mod b { fn child() {} }', 'child')

    def test_shell_comments_echoes_functions_and_guarded_commands_do_not_own_tests(self):
        for script in ('# cargo test -p demo --lib -- --ignored',
                       'echo "cargo test -p demo --lib -- --ignored"',
                       'if false; then\n cargo test -p demo --lib -- --ignored\nfi'):
            self.assertEqual(list(audit.shell_commands(script)), [])
        with self.assertRaises(audit.InventoryError):
            list(audit.shell_commands('unused() {\n cargo test -p demo --lib -- --ignored\n}'))

    def test_malformed_or_duplicate_libtest_output_fails_closed(self):
        self.assertEqual(audit.listed_tests('module::case: test\n'), {'module::case'})
        for output in ('something failed\n', 'case: test\ncase: test\n', 'case: benchmark\n'):
            with self.assertRaises(audit.InventoryError):
                audit.listed_tests(output)

    def test_empty_cargo_artifacts_are_not_an_empty_passing_inventory(self):
        with patch.object(audit.subprocess, 'check_output', side_effect=['{"packages": []}', '']):
            with self.assertRaisesRegex(audit.InventoryError, 'no test artifacts'):
                audit.discover(Path('.'))

    def test_custom_harness_is_refused_before_executing_its_binary(self):
        with tempfile.TemporaryDirectory() as directory:
            manifest = Path(directory) / 'Cargo.toml'
            manifest.write_text('[[test]]\nname = "custom"\nharness = false\n')
            metadata = json.dumps({'packages': [{'id': 'demo', 'name': 'demo', 'manifest_path': str(manifest)}]})
            artifact = json.dumps({'reason': 'compiler-artifact', 'executable': '/must-not-run',
                                   'profile': {'test': True}, 'package_id': 'demo',
                                   'target': {'kind': ['test'], 'name': 'custom'}})
            with patch.object(audit.subprocess, 'check_output', side_effect=[metadata, artifact]) as command:
                with self.assertRaisesRegex(audit.InventoryError, 'custom test harness'):
                    audit.discover(Path(directory))
                self.assertEqual(command.call_count, 2)

    def test_dep_info_preserves_spaces_windows_paths_and_refuses_missing_rules(self):
        self.assertEqual(audit.dep_paths("target/test.d: crates/a\\ b.rs C:\\repo\\module.rs\n"),
                         ["crates/a b.rs", "C:\\repo\\module.rs"])
        for text in ("", "not a rule", "target/test.d: "):
            with self.assertRaises(audit.InventoryError):
                audit.dep_paths(text)

    def test_actual_compilation_owns_cfg_and_path_module_discovery(self):
        with tempfile.TemporaryDirectory(prefix="pbps inventory # ") as directory:
            root = Path(directory)
            (root/'nested.rs').write_text('#[test]\n#[ignore]\nfn nested_case() {}\n')
            (root/'optional.rs').write_text('#[test] #[ignore] fn platform_case() {}')
            (root/'tests.rs').write_text('''#[path = "nested.rs"] mod renamed;
#[cfg(inventory_fixture)] #[path = "optional.rs"] mod conditional;
#[cfg_attr(inventory_fixture, ignore)] #[test] fn conditional_ignore() {}
''')
            listings, sources = [], []
            for enabled in (False, True):
                binary = root / ('with.exe' if enabled else 'without.exe')
                command = ['rustc', '--test', str(root/'tests.rs'), '-o', str(binary), '--emit', 'link,dep-info='+str(root/'test.d')]
                if enabled: command += ['--cfg', 'inventory_fixture']
                subprocess.run(command, check=True, capture_output=True, text=True)
                sources.append(set(audit.dep_paths((root/'test.d').read_text())))
                listings.append(audit.listed_tests(subprocess.check_output(
                    [str(binary), '--list', '--ignored', '--format', 'terse'], text=True)))
            self.assertNotIn(str(root/'optional.rs'), sources[0])
            self.assertIn(str(root/'optional.rs'), sources[1])
            self.assertEqual(listings[0], {'renamed::nested_case'})
            self.assertEqual(listings[1], {'renamed::nested_case', 'conditional::platform_case', 'conditional_ignore'})


class RuleOwnership(unittest.TestCase):
    def setUp(self):
        Ownership.setUp(self)
        self.inventory["groups"][0]["cases"] = ["scope::owned"]
        self.targets[KEY] = {"all": {"scope::owned", "ordinary"}, "ignored": {"scope::owned"}}
        self.rules = {"version": 1, "rules": [
            {"target": list(KEY), "prefix": "scope::", "owner": "live"}]}

    def check(self, platform="linux"):
        return audit.validate(self.root, self.inventory, self.targets, platform, self.rules)

    def add_case(self, name):
        self.targets[KEY]["all"].add(name)
        self.targets[KEY]["ignored"].add(name)

    def test_a_rule_only_case_has_the_same_ci_selector_audit(self):
        self.inventory["groups"] = []
        self.assertEqual(self.check(), 1)

    def test_windows_only_case_in_a_linux_rule_needs_owner_platform_evidence(self):
        # Linux sees only the existing case; Windows additionally compiles the
        # cfg(windows) case. A namespace cannot join those discovery results.
        self.assertEqual(self.check("linux"), 1)
        self.add_case("scope::windows_only")
        with self.assertRaisesRegex(audit.InventoryError,
                                   "scope::windows_only.*win32.*cannot be verified.*platform linux;.*"
                                   "exact legacy entry.*runs on win32"):
            self.check("win32")

    WIN_WORKFLOW = WORKFLOW + """  win:
    runs-on: windows-latest
    steps:
      - run: cargo test -p demo --lib -- --ignored
"""

    def windows_only_case_with_an_exact_entry(self, exact_owner):
        """flow_pg's shape (#2491): a broad Linux rule, and a case compiled on Windows only."""
        self.workflow.write_text(self.WIN_WORKFLOW)
        self.inventory["owners"]["win"] = {"platform": "win32", "fixture": "Owned runner", "job": "win"}
        self.inventory["owners"]["win2"] = {"platform": "win32", "fixture": "Another runner", "job": "win"}
        self.inventory["owners"]["linux2"] = {"platform": "linux", "fixture": "Another runner", "job": "live"}
        self.inventory["groups"].append(
            {"target": list(KEY), "owner": exact_owner, "validate_on": self.inventory["owners"][exact_owner]["platform"],
             "ignored_on": ["win32"], "cases": ["scope::windows_only"]})
        self.add_case("scope::windows_only")
        # Owners that no group uses are refused, so give the others a case of their own.
        for index, name in enumerate(sorted({"win", "win2", "linux2"} - {exact_owner})):
            case = f"other{index}::case"
            self.inventory["groups"].append(
                {"target": list(KEY), "owner": name, "validate_on": self.inventory["owners"][name]["platform"],
                 "ignored_on": ["linux", "win32", "darwin"], "cases": [case]})
            self.add_case(case)

    def test_a_windows_only_case_under_a_linux_rule_is_owned_by_its_exact_windows_entry(self):
        self.windows_only_case_with_an_exact_entry("win")
        # Only the owner that runs on the discovering platform may take it.
        self.assertGreater(self.check("win32"), 0)

    def test_an_exact_entry_whose_owner_is_not_on_the_discovering_platform_still_disagrees(self):
        self.windows_only_case_with_an_exact_entry("linux2")
        with self.assertRaisesRegex(audit.InventoryError, "rule and legacy owners disagree.*windows_only"):
            self.check("win32")

    def test_the_same_case_is_accepted_from_a_platform_that_cannot_compile_it(self):
        # Linux discovery does not see the cfg(windows) case, but the registry
        # names it; its Windows owner is authoritative there (#2491).
        self.windows_only_case_with_an_exact_entry("win")
        self.targets[KEY]["all"].discard("scope::windows_only")
        self.targets[KEY]["ignored"].discard("scope::windows_only")
        self.assertGreater(self.check("linux"), 0)

    def test_an_undiscovered_case_still_disagrees_when_its_owner_runs_on_the_discovering_platform(self):
        self.windows_only_case_with_an_exact_entry("linux2")
        self.targets[KEY]["all"].discard("scope::windows_only")
        self.targets[KEY]["ignored"].discard("scope::windows_only")
        with self.assertRaisesRegex(audit.InventoryError, "rule and legacy owners disagree.*windows_only"):
            self.check("linux")

    def test_a_case_that_is_compiled_here_cannot_use_an_owner_of_another_platform(self):
        # Discovered on Linux with a Windows exact owner under a Linux rule: a conflict.
        self.windows_only_case_with_an_exact_entry("win")
        with self.assertRaisesRegex(audit.InventoryError, "rule and legacy owners disagree.*windows_only"):
            self.check("linux")

    def test_two_owners_on_the_same_platform_still_disagree(self):
        # A Linux case with a Linux rule owner and a different Linux exact owner.
        self.workflow.write_text(self.WIN_WORKFLOW)
        self.inventory["owners"]["linux2"] = {"platform": "linux", "fixture": "Another runner", "job": "live"}
        self.inventory["groups"] = [{"target": list(KEY), "owner": "linux2", "validate_on": "linux",
                                     "ignored_on": ["linux", "win32", "darwin"], "cases": ["scope::owned"]}]
        for platform in ("linux", "win32"):
            with self.subTest(platform=platform):
                with self.assertRaisesRegex(audit.InventoryError, "rule and legacy owners disagree.*scope::owned"):
                    self.check(platform)

    def test_a_win32_exact_owner_does_not_take_over_a_case_the_rule_owner_runs_here(self):
        # Discovered on Linux the rule owner (Linux) runs it, so an exact entry
        # of a Windows owner for the same case is a real disagreement there.
        self.workflow.write_text(self.WIN_WORKFLOW)
        self.inventory["owners"]["win"] = {"platform": "win32", "fixture": "Owned runner", "job": "win"}
        self.inventory["groups"] = [{"target": list(KEY), "owner": "win", "validate_on": "win32",
                                     "ignored_on": ["linux", "win32", "darwin"], "cases": ["scope::owned"]}]
        with self.assertRaisesRegex(audit.InventoryError, "rule and legacy owners disagree.*scope::owned"):
            self.check("linux")

    def test_a_legacy_backed_linux_rule_case_can_be_discovered_on_both_platforms(self):
        for platform in ("linux", "win32"):
            with self.subTest(platform=platform):
                self.assertEqual(self.check(platform), 1)

    def test_legacy_evidence_still_requires_discovery_on_the_owner_platform(self):
        self.assertEqual(self.check("win32"), 1)
        self.targets[KEY]["all"].clear()
        self.targets[KEY]["ignored"].clear()
        with self.assertRaisesRegex(audit.InventoryError, "stale case/target mapping"):
            self.check("linux")

    def test_a_windows_owned_rule_can_run_its_windows_only_case(self):
        self.inventory["groups"] = []
        self.inventory["owners"]["live"]["platform"] = "win32"
        self.workflow.write_text(WORKFLOW.replace("ubuntu-latest", "windows-latest"))
        self.targets[KEY] = {"all": {"ordinary"}, "ignored": set()}
        # The rule is a declared owner reference, as an absent-on-Linux legacy
        # group was. Its own platform remains responsible for a nonempty match.
        self.assertEqual(self.check("linux"), 0)
        self.add_case("scope::windows_only")
        self.assertEqual(self.check("win32"), 1)

    def test_rule_only_cases_use_the_existing_existence_check(self):
        self.inventory["groups"] = []
        self.targets[KEY]["all"].remove("scope::owned")
        with self.assertRaisesRegex(audit.InventoryError, "stale case/target mapping"):
            self.check()

    def test_rule_only_cases_cannot_be_assigned_to_an_ordinary_runner(self):
        self.inventory["groups"] = []
        self.inventory["owners"]["live"]["ordinary"] = True
        self.workflow.write_text(WORKFLOW.replace(
            "cargo test -p demo --lib -- --ignored", "cargo test --workspace --all-targets"))
        with self.assertRaisesRegex(audit.InventoryError, "ordinary runner skips ignored"):
            self.check()

    def test_legacy_only_cases_remain_owned(self):
        self.rules["rules"] = []
        self.assertEqual(self.check(), 1)

    def test_agreeing_rule_and_legacy_entries_own_a_case_once(self):
        self.assertEqual(self.check(), 1)

    def test_independent_additions_under_a_rule_need_no_registry_edit(self):
        before = copy.deepcopy((self.inventory, self.rules))
        self.add_case("scope::first_branch::new_case")
        self.add_case("scope::second_branch::new_case")
        self.assertEqual(self.check(), 3)
        self.assertEqual((self.inventory, self.rules), before)

    def test_an_uncovered_case_names_the_module_rule_to_add(self):
        self.add_case("uncovered::new_case")
        with self.assertRaisesRegex(audit.InventoryError,
                                   "no execution owner:.*uncovered::new_case.*prefix='uncovered::'"):
            self.check()

    def test_overlapping_rules_are_ambiguous_even_with_the_same_owner(self):
        self.add_case("scope::nested::owned")
        # Both rules still match a case if uniqueness is removed: first choose
        # the nested rule, then the broad rule for scope::owned.
        self.rules["rules"].insert(0, {"target": list(KEY), "prefix": "scope::nested::", "owner": "live"})
        for rules in (self.rules["rules"], list(reversed(self.rules["rules"]))):
            self.rules["rules"] = rules
            with self.assertRaisesRegex(audit.InventoryError, "ambiguous ownership rules.*scope::nested::owned"):
                self.check()

    def test_a_rule_matching_nothing_is_refused_on_its_owner_platform(self):
        self.rules["rules"][0]["prefix"] = "absent::"
        with self.assertRaisesRegex(audit.InventoryError, "ownership rule matches no cases:.*absent::"):
            self.check()
        self.assertEqual(self.check("win32"), 1)

    def test_rule_and_legacy_owner_disagreement_names_the_case(self):
        self.inventory["owners"]["other"] = copy.deepcopy(self.inventory["owners"]["live"])
        self.rules["rules"][0]["owner"] = "other"
        with self.assertRaisesRegex(audit.InventoryError, "rule and legacy owners disagree.*scope::owned"):
            self.check()

    def test_the_owner_selector_must_cover_the_rule_and_legacy_union(self):
        self.add_case("scope::not_selected")
        self.workflow.write_text(WORKFLOW.replace("--ignored", "--ignored --exact scope::owned"))
        with self.assertRaisesRegex(audit.InventoryError, "CI no longer executes scope::not_selected"):
            self.check()

    def test_a_rule_does_not_claim_the_same_name_in_another_target(self):
        self.targets[("demo", "test", "elsewhere")] = {
            "all": {"scope::owned"}, "ignored": {"scope::owned"}}
        with self.assertRaisesRegex(audit.InventoryError, "no execution owner:.*elsewhere"):
            self.check()

    def test_prefixes_stop_at_module_boundaries(self):
        for prefix in ("scope", "scope:", "scope::::", "scope::*::"):
            with self.subTest(prefix=prefix):
                self.rules["rules"][0]["prefix"] = prefix
                with self.assertRaisesRegex(audit.InventoryError, "module boundary"):
                    self.check()
        self.rules["rules"][0]["prefix"] = "scope::"
        self.add_case("scope_neighbor::new_case")
        with self.assertRaisesRegex(audit.InventoryError, "no execution owner:.*scope_neighbor"):
            self.check()

    def test_empty_prefix_owns_a_uniform_target(self):
        self.rules["rules"][0]["prefix"] = ""
        self.add_case("new_root_case")
        self.assertEqual(self.check(), 2)

    def test_rules_cannot_bypass_legacy_staleness_ignore_or_duplicate_checks(self):
        for mutation, message in (
            (lambda: self.targets[KEY]["all"].clear(), "stale case/target"),
            (lambda: self.targets[KEY]["ignored"].clear(), "changed ignore condition"),
            (lambda: self.inventory["groups"].append(copy.deepcopy(self.inventory["groups"][0])), "duplicate case mapping"),
        ):
            old = copy.deepcopy((self.inventory, self.targets))
            with self.subTest(message=message):
                mutation()
                with self.assertRaisesRegex(audit.InventoryError, message):
                    self.check()
            self.inventory, self.targets = old

    def test_python_driven_and_nested_child_owners_stay_legacy_only(self):
        for key, value in (("script", "fixture.py"), ("selection", {}), ("parent", "ordinary")):
            with self.subTest(key=key):
                self.inventory["owners"]["live"][key] = value
                with self.assertRaisesRegex(audit.InventoryError, "require legacy exact entries"):
                    self.check()
                del self.inventory["owners"]["live"][key]

    def test_invalid_rules_fail_closed(self):
        for mutation, message in (
            (lambda r: r.update(version=2), "unsupported ownership rules version"),
            (lambda r: r.update(rules={}), "must be a list"),
            (lambda r: r["rules"][0].update(extra=True), "invalid ownership rule"),
            (lambda r: r["rules"][0].update(target=["demo"]), "invalid rule target"),
            (lambda r: r["rules"][0].update(owner="missing"), "unknown rule owner"),
        ):
            old = copy.deepcopy(self.rules)
            with self.subTest(message=message):
                mutation(self.rules)
                with self.assertRaisesRegex(audit.InventoryError, message):
                    self.check()
            self.rules = old

    def test_current_rules_preserve_every_legacy_owner(self):
        root = Path(__file__).resolve().parents[1]
        inventory = json.loads((root / "scripts/ignored-test-owners.json").read_text())
        rules = json.loads((root / "scripts/ignored-test-rules.json").read_text())
        legacy = {(*group["target"], name): group["owner"]
                  for group in inventory["groups"] for name in group["cases"]}
        assigned = audit.rule_assignments(inventory["owners"], rules, legacy, "linux")
        self.assertTrue(assigned)
        # A rule and an exact entry agree, except for a case compiled on one
        # platform only that a broad rule gives to another platform's owner
        # (#2491: flow_pg's Windows-only PostgreSQL cases, owned by `pgwin`).
        owners = inventory["owners"]
        disagreeing = {case for case, owner in assigned.items() if legacy[case] != owner}
        for case in disagreeing:
            self.assertNotEqual(owners[legacy[case]]["platform"], owners[assigned[case]]["platform"], case)
        self.assertEqual({(case[:3], legacy[case]) for case in disagreeing},
                         {(("pbps-cli", "test", "flow_pg"), "pgwin")} if disagreeing else set())
        self.assertEqual(legacy | {c: o for c, o in assigned.items() if c not in disagreeing}, legacy)
        exact_only = {owner for owner, details in inventory["owners"].items()
                      if any(key in details for key in ("script", "selection", "parent"))}
        self.assertFalse(exact_only.intersection(assigned.values()))
        self.assertTrue(legacy.keys() - assigned.keys())


class DeploymentServiceOwnership(unittest.TestCase):
    def test_unconditionally_ignored_service_cases_are_registered_on_every_platform(self):
        root = Path(__file__).resolve().parents[1]
        inventory = json.loads((root / "scripts/ignored-test-owners.json").read_text(encoding="utf-8"))
        cases = {
            "deploy::services::tests::connected_planning_and_apply_use_in_memory_inputs_without_a_plan_file",
            "deployment_services1165_command_contracts_on_pg16",
            "deployment_services1165_command_contracts_on_pg18",
            "deployment_services1165_command_contracts_on_mssql",
        }
        groups = [dict(group, cases=sorted(cases.intersection(group["cases"])))
                  for group in inventory["groups"] if cases.intersection(group["cases"])]
        owners = {group["owner"] for group in groups}
        inventory = dict(inventory, groups=groups,
                         owners={owner: inventory["owners"][owner] for owner in owners})
        targets = {}
        # These four declarations use #[ignore], without a cfg condition. The
        # host listing alone cannot expose an omitted Windows registration.
        for group in groups:
            target = targets.setdefault(tuple(group["target"]), {"all": set(), "ignored": set()})
            target["all"].update(group["cases"])
            target["ignored"].update(group["cases"])
        for platform in ("linux", "win32", "darwin"):
            with self.subTest(platform=platform):
                self.assertEqual(audit.validate(root, inventory, targets, platform), len(cases))


class Win32Prediction(unittest.TestCase):
    """A Linux run predicts what the Windows build's inventory refuses (#2833)."""

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.inventory = {
            "version": 1,
            "owners": {"live": {"platform": "linux", "fixture": "Owned test database", "job": "live"},
                       "native": {"platform": "win32", "fixture": "Native cluster", "job": "native"}},
            "groups": [],
        }
        self.rules = {"version": 1, "rules": [{"target": list(KEY), "prefix": "live::", "owner": "live"}]}

    def crate(self, source, **files):
        """Write src/lib.rs (and any module files) and return the targets Linux discovery would give."""
        src = self.root / "src"
        shutil.rmtree(src, ignore_errors=True)
        src.mkdir()
        (src / "lib.rs").write_text(source, encoding="utf-8")
        for name, text in files.items():
            path = src / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        return {KEY: {"all": {"live::owned"}, "ignored": {"live::owned"}, "root": src / "lib.rs"}}

    def predict(self, targets, platform="linux"):
        return audit.predict_win32(self.inventory, self.rules, targets, platform)

    def refused(self, targets):
        with self.assertRaisesRegex(audit.InventoryError, r"^predicted on win32: rule-only case .*live::owned.*"
                                    r"owner live's platform linux; add an exact legacy entry"):
            self.predict(targets)

    TEST = "    #[test]\n    #[ignore]\n    fn owned() {}\n"

    def test_a_linux_owned_ignored_test_the_windows_build_compiles_is_refused(self):
        # The #2793 shape: a new #[ignore] test, no cfg, covered only by a Linux owner's rule.
        self.refused(self.crate("mod live {\n" + self.TEST + "}\n"))

    def test_the_linux_run_alone_does_not_see_it_and_the_prediction_is_the_difference(self):
        # Revert witness: without the prediction the same fixture passes the Linux validation.
        targets = self.crate("mod live {\n" + self.TEST + "}\n")
        del self.inventory["owners"]["native"]
        (self.root / ".github/workflows").mkdir(parents=True)
        (self.root / ".github/workflows/ci.yml").write_text(WORKFLOW, encoding="utf-8")
        self.assertEqual(audit.validate(self.root, self.inventory, targets, "linux", self.rules), 1)
        self.refused(targets)

    def test_a_cfg_that_keeps_windows_out_is_accepted_on_the_function_a_module_or_a_module_file(self):
        on_function = "mod live {\n    #[cfg(unix)]\n" + self.TEST + "}\n"
        on_module = "#[cfg(unix)]\nmod live {\n" + self.TEST + "}\n"
        plain = self.TEST.replace("    ", "")
        for label, build in (
            ("function", lambda: self.crate(on_function)),
            ("inline module", lambda: self.crate(on_module)),
            ("inner attribute of a module file", lambda: self.crate("mod live;\n", **{"live.rs": "#![cfg(unix)]\n" + plain})),
            ("outer attribute of a module file", lambda: self.crate("#[cfg(unix)]\nmod live;\n", **{"live.rs": plain})),
            ("a module inside a module file", lambda: self.crate("mod live;\n", **{"live.rs": "#[cfg(unix)]\nmod inner {\n" + self.TEST + "}\n"})),
        ):
            with self.subTest(label):
                targets = build()
                if label == "a module inside a module file":
                    targets[KEY]["ignored"] = {"live::inner::owned"}
                self.assertEqual(self.predict(targets), 0)

    def test_not_windows_and_linux_only_cfgs_are_accepted_and_a_cfg_that_includes_windows_is_not(self):
        for cfg, accepted in (("not(windows)", True), ("target_os = \"linux\"", True),
                              ("not(target_os = \"windows\")", True), ("all(unix, test)", True),
                              ("test", False), ("any(unix, windows)", False), ("not(unix)", False),
                              ("all(test, not(target_os = \"macos\"))", False)):
            with self.subTest(cfg):
                targets = self.crate(f"mod live {{\n    #[cfg({cfg})]\n" + self.TEST + "}\n")
                if accepted:
                    self.assertEqual(self.predict(targets), 0)
                else:
                    self.refused(targets)

    def test_a_cfg_the_evaluator_cannot_decide_counts_as_compiled_on_windows(self):
        for cfg in ('feature = "slow"', 'any(unix, feature = "slow")', "debug_assertions",
                    'cfg_attr(unix, cfg(unix))',
                    # Rust escapes: one the lexer decodes, one it cannot (both spell "windows").
                    'any(unix, target_os = "wi\\u006edows")', 'any(unix, target_os = "wi\\u{6e}dows")'):
            with self.subTest(cfg):
                attribute = f"#[{cfg}]" if cfg.startswith("cfg_attr") else f"#[cfg({cfg})]"
                self.refused(self.crate(f"mod live {{\n    {attribute}\n" + self.TEST + "}\n"))

    def test_an_exact_legacy_entry_with_a_win32_capable_owner_is_accepted(self):
        targets = self.crate("mod live {\n" + self.TEST + "}\n")
        self.inventory["groups"].append({"target": list(KEY), "owner": "native", "validate_on": "win32",
                                         "ignored_on": ["win32"], "cases": ["live::owned"]})
        self.assertEqual(self.predict(targets), 0)

    def test_a_rule_for_an_owner_that_runs_on_win32_is_accepted(self):
        targets = self.crate("mod live {\n" + self.TEST + "}\n")
        self.rules["rules"][0]["owner"] = "native"
        self.assertEqual(self.predict(targets), 0)

    def test_a_case_the_source_does_not_show_is_treated_as_compiled_on_windows(self):
        # A macro-generated test: its enclosing module is read, the function is not found.
        refused = self.crate("mod live {\n    generated! { owned }\n}\n")
        self.refused(refused)
        # ...unless an enclosing module keeps Windows out.
        self.assertEqual(self.predict(self.crate("#[cfg(unix)]\nmod live {\n    generated! { owned }\n}\n")), 0)

    def test_a_missing_crate_root_or_module_file_fails_closed(self):
        targets = self.crate("mod live;\n")
        self.refused(targets)
        del targets[KEY]["root"]
        self.refused(targets)

    def test_a_path_attribute_and_the_directory_rules_find_the_module_file(self):
        # The cfg sits in the module file itself, so the file must be found to be read.
        gated = "#![cfg(unix)]\n" + self.TEST.replace("    ", "")
        shapes = (
            ('#[path = "support/live.rs"]\nmod live;\n', {"support/live.rs": gated}, "live::owned"),
            ("mod outer {\n    #[path = \"live.rs\"]\n    mod live;\n}\n", {"outer/live.rs": gated}, "outer::live::owned"),
            ("mod outer;\n", {"outer.rs": "mod live;\n", "outer/live.rs": gated}, "outer::live::owned"),
            ("mod outer;\n", {"outer/mod.rs": "mod live;\n", "outer/live.rs": gated}, "outer::live::owned"),
            ("mod outer {\n    mod live;\n}\n", {"outer/live.rs": gated}, "outer::live::owned"),
            ("mod live;\n", {"live/mod.rs": gated}, "live::owned"),
            # An inline module in a file that is not mod.rs: a #[path] below it starts at the file's stem.
            ("mod outer;\n", {"outer.rs": "mod inner {\n    #[path = \"live.rs\"]\n    mod live;\n}\n",
                              "outer/inner/live.rs": gated}, "outer::inner::live::owned"),
            ("mod outer;\n", {"outer/mod.rs": "mod inner {\n    #[path = \"live.rs\"]\n    mod live;\n}\n",
                              "outer/inner/live.rs": gated}, "outer::inner::live::owned"),
        )
        for source, files, name in shapes:
            with self.subTest(source=source, files=sorted(files)):
                targets = self.crate(source, **files)
                targets[KEY]["ignored"] = {name}
                self.rules["rules"][0]["prefix"] = name.rpartition("::")[0] + "::"
                self.assertEqual(self.predict(targets), 0)
                # The same shape without the cfg is compiled on Windows.
                for path, text in files.items():
                    (self.root / "src" / path).write_text(text.replace("#![cfg(unix)]\n", ""), encoding="utf-8")
                self.refused_name(targets, name)

    def test_a_path_below_an_inline_module_of_a_non_mod_rs_file_is_not_read_from_the_files_directory(self):
        # The file sits where the old rule looked (inner/live.rs), not where rustc loads it
        # (outer/inner/live.rs): it is not found, so the case counts as compiled on Windows.
        gated = "#![cfg(unix)]\n" + self.TEST.replace("    ", "")
        targets = self.crate("mod outer;\n", **{
            "outer.rs": "mod inner {\n    #[path = \"live.rs\"]\n    mod live;\n}\n",
            "inner/live.rs": gated})
        targets[KEY]["ignored"] = {"outer::inner::live::owned"}
        self.rules["rules"][0]["prefix"] = "outer::inner::live::"
        self.refused_name(targets, "outer::inner::live::owned")

    def test_a_conditional_path_attribute_is_not_decided_and_counts_as_compiled(self):
        # The default file is kept out of Windows, but cfg_attr may select another file there.
        gated = "#![cfg(unix)]\n" + self.TEST.replace("    ", "")
        for attribute in ('#[cfg_attr(windows, path = "win.rs")]', '#[cfg_attr(not(unix), path = "win.rs")]'):
            for module in ("mod live;\n", "mod live {\n    mod inner;\n}\n"):
                with self.subTest(attribute=attribute, module=module):
                    targets = self.crate(f"{attribute}\n{module}", **{"live.rs": gated, "live/inner.rs": gated})
                    if "inner" in module:
                        targets[KEY]["ignored"] = {"live::inner::owned"}
                    self.refused_name(targets, targets[KEY]["ignored"].copy().pop())

    # rustc's module-path rule, one case per rule. Each shape names the file rustc reads for the
    # leaf module and the decoys it must not read. Run both ways, so that only the right file counts:
    # the cfg(unix) gate in the right file keeps the test out of Windows (accepted) while a plain
    # decoy sits elsewhere; the plain right file with a gated decoy is compiled on Windows (refused).
    PATH_RULES = (
        ("a crate root owns its directory", "mod live;\n", {}, "live.rs", ["sub/live.rs", "src/live.rs"], "live"),
        ("a mod.rs file owns its directory", "mod outer;\n", {"outer/mod.rs": "mod live;\n"},
         "outer/live.rs", ["live.rs", "outer/outer/live.rs"], "outer::live"),
        ("a file foo.rs owns foo/", "mod outer;\n", {"outer.rs": "mod live;\n"},
         "outer/live.rs", ["live.rs", "outer/mod/live.rs"], "outer::live"),
        ("foo/mod.rs is found when foo.rs is not", "mod live;\n", {}, "live/mod.rs", ["mod.rs"], "live"),
        ("a path on a file module is relative to the crate root's directory",
         '#[path = "support/live.rs"]\nmod live;\n', {}, "support/live.rs", ["live.rs"], "live"),
        ("a path in a file that is not mod.rs is relative to its directory, not to foo/",
         "mod outer;\n", {"outer.rs": '#[path = "live.rs"]\nmod live;\n'}, "live.rs", ["outer/live.rs"], "outer::live"),
        ("a path in a mod.rs file is relative to its directory", "mod outer;\n",
         {"outer/mod.rs": '#[path = "live.rs"]\nmod live;\n'}, "outer/live.rs", ["live.rs"], "outer::live"),
        ("a path file owns its directory", '#[path = "p/a.rs"]\nmod a;\n', {"p/a.rs": "mod live;\n"},
         "p/live.rs", ["p/a/live.rs", "live.rs", "a/live.rs"], "a::live"),
        ("an inline module pushes its name", "mod x {\n    mod live;\n}\n", {}, "x/live.rs", ["live.rs"], "x::live"),
        ("an inline module in a file that is not mod.rs pushes its name after the file's stem", "mod outer;\n",
         {"outer.rs": "mod x {\n    mod live;\n}\n"}, "outer/x/live.rs", ["x/live.rs", "outer/live.rs"], "outer::x::live"),
        ("an inline module with its own path pushes that path instead",
         '#[path = "other"]\nmod x {\n    mod live;\n}\n', {}, "other/live.rs", ["x/live.rs", "live.rs"], "x::live"),
        ("the reviewer's inline path fixture", '#[path = "other"]\nmod live {\n    mod child;\n}\n', {},
         "other/child.rs", ["live/child.rs", "child.rs"], "live::child"),
        ("an inline path in a file that is not mod.rs is relative to its directory, not to foo/",
         "mod outer;\n", {"outer.rs": '#[path = "p"]\nmod x {\n    mod live;\n}\n'},
         "p/live.rs", ["outer/p/live.rs", "outer/x/live.rs", "x/live.rs"], "outer::x::live"),
        ("a path on a child of an inline module is relative to the pushed directory",
         'mod x {\n    #[path = "live.rs"]\n    mod live;\n}\n', {}, "x/live.rs", ["live.rs"], "x::live"),
        ("a path on a child of an inline module with its own path starts at that path",
         '#[path = "p"]\nmod x {\n    #[path = "live.rs"]\n    mod live;\n}\n', {}, "p/live.rs", ["x/live.rs", "live.rs"], "x::live"),
        ("the reviewer's non-mod.rs path fixture", "mod outer;\n",
         {"outer.rs": 'mod inner {\n    #[path = "live.rs"]\n    mod live;\n}\n'},
         "outer/inner/live.rs", ["inner/live.rs", "outer/live.rs", "live.rs"], "outer::inner::live"),
        ("nested inline modules compose in a file that is not mod.rs", "mod outer;\n",
         {"outer.rs": 'mod a {\n    mod b {\n        #[path = "live.rs"]\n        mod live;\n    }\n}\n'},
         "outer/a/b/live.rs", ["a/b/live.rs", "outer/live.rs", "outer/a/live.rs"], "outer::a::b::live"),
        ("a file module under an inline module under a file that is not mod.rs", "mod outer;\n",
         {"outer.rs": "mod a {\n    mod b;\n}\n", "outer/a/b.rs": "mod live;\n"},
         "outer/a/b/live.rs", ["outer/a/live.rs", "a/b/live.rs"], "outer::a::b::live"),
    )

    def test_the_module_path_rule_reads_the_file_rustc_reads_and_never_a_decoy(self):
        plain = self.TEST.replace("    ", "")
        for label, source, files, right, decoys, module in self.PATH_RULES:
            for gated_right in (True, False):
                with self.subTest(label, gated_right=gated_right):
                    leaf = {right: ("#![cfg(unix)]\n" if gated_right else "") + plain}
                    for decoy in decoys:
                        if decoy not in files and decoy != right:
                            leaf[decoy] = ("" if gated_right else "#![cfg(unix)]\n") + plain
                    targets = self.crate(source, **files, **leaf)
                    name = module + "::owned"
                    targets[KEY]["ignored"] = {name}
                    self.rules["rules"][0]["prefix"] = module + "::"
                    if gated_right:
                        self.assertEqual(self.predict(targets), 0)
                    else:
                        self.refused_name(targets, name)

    IGNORE_ON_WINDOWS = (
        ("#[ignore]", True), ('#[ignore = "why"]', True),
        ("#[cfg_attr(unix, ignore)]", False), ('#[cfg_attr(unix, ignore = "why")]', False),
        ("#[cfg_attr(windows, ignore)]", True), ('#[cfg_attr(not(unix), ignore = "why")]', True),
        ("#[cfg_attr(not(windows), ignore)]", False),
        ("#[cfg_attr(unix, ignore)]\n    #[ignore]", True),
        ("#[cfg_attr(windows, ignore)]\n    #[cfg_attr(unix, ignore)]", True),
        ("#[cfg_attr(unix, ignore, doc = \"x\")]", False),
        ("#[cfg_attr(windows, doc = \"x\", ignore)]", True),
        ("#[cfg_attr(windows, doc = \"x\")]\n    #[ignore]", True),
        ("#[cfg_attr(unix, doc = \"x\")]", False),
        ("#[cfg_attr(all(), cfg_attr(unix, ignore))]", False),
        ("#[cfg_attr(all(), cfg_attr(windows, ignore))]", True),
        # An undecidable predicate guarding an ignore stays fail-closed; one guarding nothing is irrelevant.
        ('#[cfg_attr(feature = "slow", ignore)]', True),
        ('#[cfg_attr(feature = "slow", ignore)]\n    #[cfg_attr(unix, ignore)]', True),
        ('#[cfg_attr(any(unix, feature = "slow"), ignore)]', True),
    )

    def test_a_test_is_refused_only_if_it_is_still_ignored_in_the_windows_build(self):
        for attributes, refused in self.IGNORE_ON_WINDOWS:
            with self.subTest(attributes):
                targets = self.crate("mod live {\n    #[test]\n    " + attributes + "\n    fn owned() {}\n}\n")
                if refused:
                    self.refused(targets)
                else:
                    self.assertEqual(self.predict(targets), 0)

    def test_an_ignore_the_attribute_does_not_spell_is_not_decided_by_a_decoy_attribute(self):
        # A cfg_attr that adds some other attribute is not an ignore, whatever its predicate says.
        self.refused(self.crate("mod live {\n    #[test]\n    #[ignore]\n    #[cfg_attr(unix, should_panic)]\n"
                                "    fn owned() {}\n}\n"))

    @staticmethod
    def live(body, name="live"):
        return "mod " + name + " {\n" + body + "\n}\n"

    # The attribute class (#2833): everything that can switch a module or a test on or off on
    # Windows, from outer and from inner attributes, through `cfg_attr` however nested. Each
    # case is a crate source and whether the Windows build lists `live::owned` as ignored
    # (the case is then refused). CLASS_FILES adds module files to the cases that need them;
    # a real rustc, asked for the Windows target's tests, agrees with every row (~/t2833).
    CLASS = (
        # Inner attributes of the function body (the reviewer's fixtures).
        ("inner ignore", live.__func__("#[test]\nfn owned() { #![ignore] }"), True),
        ("inner ignore with a reason", live.__func__('#[test]\nfn owned() { #![ignore = "why"] }'), True),
        ("inner cfg(unix) on an ignored test", live.__func__("#[test]\n#[ignore]\nfn owned() { #![cfg(unix)] }"), False),
        ("inner cfg(windows) on an ignored test", live.__func__("#[test]\n#[ignore]\nfn owned() { #![cfg(windows)] }"), True),
        ("inner cfg_attr(unix, ignore)", live.__func__("#[test]\nfn owned() { #![cfg_attr(unix, ignore)] }"), False),
        ("inner cfg_attr(windows, ignore)", live.__func__("#[test]\nfn owned() { #![cfg_attr(windows, ignore)] }"), True),
        ("inner cfg_attr(windows, cfg(unix))", live.__func__("#[test]\n#[ignore]\nfn owned() { #![cfg_attr(windows, cfg(unix))] }"), False),
        ("inner cfg_attr(unix, cfg(unix))", live.__func__("#[test]\n#[ignore]\nfn owned() { #![cfg_attr(unix, cfg(unix))] }"), True),
        ("inner cfg among other inner attributes", live.__func__("#[test]\n#[ignore]\nfn owned() {\n    #![allow(unused)]\n    #![cfg(unix)]\n}"), False),
        ("inner attribute after comments", live.__func__("#[test]\n#[ignore]\nfn owned() {\n    // why\n    /* c */ #![cfg(unix)]\n}"), False),
        ("an inner ignore on another function", live.__func__("#[test]\nfn owned() {}\n#[test]\nfn other() { #![ignore] }"), False),
        ("an inner cfg on another function", live.__func__("#[test]\n#[ignore]\nfn other() { #![cfg(unix)] }\n#[test]\n#[ignore]\nfn owned() {}"), True),
        ("inner attribute text in a string", live.__func__('#[test]\n#[ignore]\nfn owned() { let _ = "#![cfg(unix)]"; }'), True),
        # cfg_attr nested, with several attributes, with ignore = "reason", with a trailing comma.
        ("nested cfg_attr, outer guard false", live.__func__("#[test]\n#[cfg_attr(unix, cfg_attr(windows, ignore))]\nfn owned() {}"), False),
        ("nested cfg_attr, inner guard false", live.__func__("#[test]\n#[cfg_attr(windows, cfg_attr(unix, ignore))]\nfn owned() {}"), False),
        ("nested cfg_attr, both guards true", live.__func__("#[test]\n#[cfg_attr(windows, cfg_attr(windows, ignore))]\nfn owned() {}"), True),
        ("nested cfg_attr around a cfg", live.__func__("#[test]\n#[ignore]\n#[cfg_attr(all(), cfg_attr(windows, cfg(unix)))]\nfn owned() {}"), False),
        ("cfg_attr with test and ignore, false guard", live.__func__("#[cfg_attr(unix, test, ignore)]\nfn owned() {}"), False),
        ("cfg_attr with test and ignore, true guard", live.__func__("#[cfg_attr(windows, test, ignore)]\nfn owned() {}"), True),
        ("cfg_attr with several attributes, false guard", live.__func__("#[test]\n#[cfg_attr(unix, should_panic, ignore)]\nfn owned() {}"), False),
        ("cfg_attr with several attributes, true guard", live.__func__("#[test]\n#[cfg_attr(windows, should_panic, ignore)]\nfn owned() {}"), True),
        ("cfg_attr with a trailing comma", live.__func__("#[test]\n#[cfg_attr(unix, ignore,)]\nfn owned() {}"), False),
        ("ignore = reason", live.__func__('#[test]\n#[ignore = "why"]\nfn owned() {}'), True),
        ("ignore = raw reason", live.__func__('#[test]\n#[ignore = r"why"]\nfn owned() {}'), True),
        ("cfg_attr(windows, ignore = reason with a comma)", live.__func__('#[test]\n#[cfg_attr(windows, ignore = "a, b")]\nfn owned() {}'), True),
        ("cfg_attr(unix, ignore = reason with a comma)", live.__func__('#[test]\n#[cfg_attr(unix, ignore = "a, b")]\nfn owned() {}'), False),
        # cfg_attr on module items, nested, and the inner attributes of an inline module.
        ("cfg_attr(windows, cfg(unix)) on a module", "#[cfg_attr(windows, cfg(unix))]\n" + live.__func__("#[test]\n#[ignore]\nfn owned() {}"), False),
        ("cfg_attr(unix, cfg(unix)) on a module", "#[cfg_attr(unix, cfg(unix))]\n" + live.__func__("#[test]\n#[ignore]\nfn owned() {}"), True),
        ("cfg_attr(not(unix), cfg(unix)) on a module", "#[cfg_attr(not(unix), cfg(unix))]\n" + live.__func__("#[test]\n#[ignore]\nfn owned() {}"), False),
        ("nested cfg_attr on a module", "#[cfg_attr(all(), cfg_attr(windows, cfg(unix)))]\n" + live.__func__("#[test]\n#[ignore]\nfn owned() {}"), False),
        ("inner cfg(unix) of an inline module", live.__func__("#![cfg(unix)]\n#[test]\n#[ignore]\nfn owned() {}"), False),
        ("inner cfg_attr(windows, cfg(unix)) of an inline module", live.__func__("#![cfg_attr(windows, cfg(unix))]\n#[test]\n#[ignore]\nfn owned() {}"), False),
        ("inner cfg_attr(unix, cfg(unix)) of an inline module", live.__func__("#![cfg_attr(unix, cfg(unix))]\n#[test]\n#[ignore]\nfn owned() {}"), True),
        # Attributes split across lines, with comments, spacing and doc comments between them.
        ("comments between the attributes", live.__func__("#[test]\n// why\n/* a /* nested */ block */ #[ignore] // here\nfn owned() {}"), True),
        ("a commented-out cfg", live.__func__("#[test]\n// #[cfg(unix)]\n#[ignore]\nfn owned() {}"), True),
        ("a cfg inside a doc string", live.__func__('#[test]\n#[doc = "#[cfg(unix)]"]\n#[ignore]\nfn owned() {}'), True),
        ("a doc comment between the attributes", live.__func__("#[test]\n/// the owner\n#[ignore]\nfn owned() {}"), True),
        ("spacing inside the attributes", live.__func__("#[test]\n# [ cfg ( unix ) ]\n# [ ignore ]\nfn owned() {}"), False),
        ("a cfg split across lines", live.__func__("#[test]\n#[ignore]\n#[cfg(\n    any(\n        unix, // linux\n        target_os = \"macos\"\n    )\n)]\nfn owned() {}"), False),
        ("a cfg_attr split across lines", live.__func__("#[test]\n#[cfg_attr(\n    unix, // not here\n    ignore, /* why */\n)]\nfn owned() {}"), False),
        # Whether the function is still a test on Windows (the fourth ready review).
        ("test guarded off by not(windows)", live.__func__("#[cfg_attr(not(windows), test)]\n#[ignore]\nfn owned() {}"), False),
        ("test guarded off by unix", live.__func__("#[cfg_attr(unix, test)]\n#[ignore]\nfn owned() {}"), False),
        # The negative case #2854 names: still a test on Windows, ignored only elsewhere, so not listed there.
        ("a test ignored only off Windows", live.__func__("#[test]\n#[cfg_attr(not(windows), ignore)]\nfn owned() {}"), False),
        ("a test ignored only on Windows", live.__func__("#[test]\n#[cfg_attr(windows, ignore)]\nfn owned() {}"), True),
        ("test guarded on by windows", live.__func__("#[cfg_attr(windows, test)]\n#[ignore]\nfn owned() {}"), True),
        ("test guarded off by a nested guard", live.__func__("#[cfg_attr(all(), cfg_attr(unix, test))]\n#[ignore]\nfn owned() {}"), False),
        ("test guarded on by a nested guard", live.__func__("#[cfg_attr(all(), cfg_attr(windows, test))]\n#[ignore]\nfn owned() {}"), True),
        ("a plain test beside a guarded-off one", live.__func__("#[cfg_attr(unix, test)]\n#[test]\n#[ignore]\nfn owned() {}"), True),
        ("a guarded-off test beside inert attributes", live.__func__('#[cfg_attr(unix, test)]\n#[ignore]\n#[should_panic]\n#[doc = "x"]\nfn owned() {}'), False),
        ("test and ignore guarded off by different guards", live.__func__("#[cfg_attr(unix, test)]\n#[cfg_attr(windows, ignore)]\nfn owned() {}"), False),
        ("cfg(true) and cfg(false)", live.__func__("#[test]\n#[ignore]\n#[cfg(false)]\nfn owned() {}"), False),
    )

    def test_the_attribute_class_is_decided_the_way_rustc_decides_it(self):
        for label, source, refused in self.CLASS:
            with self.subTest(label):
                targets = self.crate(source)
                if refused:
                    self.refused(targets)
                else:
                    self.assertEqual(self.predict(targets), 0)

    # Module files: the cfg_attr of a `mod x;` and the inner attributes of the file, and a
    # #[path] that cfg_attr selects only where its guard holds (rustc reads the other file).
    CLASS_FILES = (
        ("cfg_attr(windows, cfg(unix)) on mod x;", "#[cfg_attr(windows, cfg(unix))]\nmod live;\n", {"live.rs": "PLAIN"}, False),
        ("cfg_attr(unix, cfg(unix)) on mod x;", "#[cfg_attr(unix, cfg(unix))]\nmod live;\n", {"live.rs": "PLAIN"}, True),
        ("inner cfg_attr(windows, cfg(unix)) of a file", "mod live;\n", {"live.rs": "#![cfg_attr(windows, cfg(unix))]\nPLAIN"}, False),
        ("inner cfg_attr(unix, cfg(unix)) of a file", "mod live;\n", {"live.rs": "#![cfg_attr(unix, cfg(unix))]\nPLAIN"}, True),
        ("a comment before the inner attribute of a file", "mod live;\n", {"live.rs": "// why\n#![cfg(unix)]\nPLAIN"}, False),
        ("inner cfg of a file under an enclosing cfg_attr module", "#[cfg_attr(windows, cfg(unix))]\nmod outer;\n",
         {"outer.rs": "mod live;\n", "outer/live.rs": "PLAIN"}, False),
        ("the path cfg_attr selects where its guard holds", '#[cfg_attr(windows, path = "win.rs")]\nmod live;\n',
         {"live.rs": "PLAIN", "win.rs": "#![cfg(unix)]\nPLAIN"}, False),
        ("the path cfg_attr selects, and that file is compiled", '#[cfg_attr(windows, path = "win.rs")]\nmod live;\n',
         {"live.rs": "#![cfg(unix)]\nPLAIN", "win.rs": "PLAIN"}, True),
        ("the path cfg_attr does not select where its guard fails", '#[cfg_attr(unix, path = "unix.rs")]\nmod live;\n',
         {"live.rs": "PLAIN", "unix.rs": "#![cfg(unix)]\nPLAIN"}, True),
        ("the path cfg_attr nested", '#[cfg_attr(all(), cfg_attr(windows, path = "win.rs"))]\nmod live;\n',
         {"live.rs": "PLAIN", "win.rs": "#![cfg(unix)]\nPLAIN"}, False),
        ("a path under an undecidable guard is not decided", '#[cfg_attr(feature = "x", path = "win.rs")]\nmod live;\n',
         {"live.rs": "PLAIN", "win.rs": "#![cfg(unix)]\nPLAIN"}, True),
        ("a path cfg_attr on an inline module", '#[cfg_attr(windows, path = "other")]\nmod live {\n    mod child;\n}\n',
         {"other/child.rs": "#![cfg(unix)]\nPLAIN", "live/child.rs": "PLAIN"}, False),
    )

    def test_module_file_attributes_are_decided_the_way_rustc_decides_them(self):
        plain = self.TEST.replace("    ", "")
        for label, source, files, refused in self.CLASS_FILES:
            with self.subTest(label):
                files = {name: text.replace("PLAIN", plain) for name, text in files.items()}
                targets = self.crate(source, **files)
                module = "live::child" if "child" in source else "outer::live" if "outer" in source else "live"
                targets[KEY]["ignored"] = {module + "::owned"}
                self.rules["rules"][0]["prefix"] = module + "::"
                if refused:
                    self.refused_name(targets, module + "::owned")
                else:
                    self.assertEqual(self.predict(targets), 0)

    # What the reader cannot classify is not decided and counts as compiled and ignored. The first
    # group stands where `ignore` would be (the test has no other ignore), the second where a
    # `cfg` would be (the test is plainly ignored).
    UNDECIDED_IGNORE = (
        "#[cfg_attr]", "#[cfg_attr(unix ignore)]", "#[cfg_attr(windows, cfg_attr)]", "#[cfg_attr(cfg(unix), ignore)]",
        "#[cfg_attr(1, ignore)]", '#[cfg_attr(feature = "x", cfg_attr(windows, ignore))]', "#[ignore(x)]",
        '#[cfg_attr(windows, ignore(x))]', '#[cfg_attr(feature = "x", ignore)]',
    )
    UNDECIDED_CFG = (
        "#[cfg_attr]", "#[cfg_attr(cfg(unix), cfg(unix))]", '#[cfg_attr(windows, cfg_attr(feature = "x", cfg(unix)))]',
        '#[cfg_attr(feature = "x", cfg(unix))]', "#[cfg]", '#[cfg(feature = "x")]',
    )

    # Test macros that rustc alone cannot compile here: a path ending in `test` is a test attribute,
    # any attribute that is not known to be inert may be a test macro, no test attribute is undecided.
    TEST_MACROS = (
        ("#[tokio::test]\n#[ignore]", True), ('#[tokio::test(flavor = "x")]\n#[ignore]', True),
        ("#[cfg_attr(unix, tokio::test)]\n#[ignore]", False), ('#[cfg_attr(unix, tokio::test(flavor = "x"))]\n#[ignore]', False),
        ("#[cfg_attr(windows, tokio::test)]\n#[ignore]", True),
        ("#[cfg_attr(unix, test)]\n#[rstest]\n#[ignore]", True), ("#[cfg_attr(unix, test)]\n#[cfg_attr(windows, rstest)]\n#[ignore]", True),
        ("#[cfg_attr(unix, test)]\n#[cfg_attr(unix, rstest)]\n#[ignore]", False),
        # Only an exact, unqualified built-in is inert: a qualified path or an empty attribute may be a test macro.
        ("#[cfg_attr(unix, test)]\n#[doc::macro_x]\n#[ignore]", True), ("#[cfg_attr(unix, test)]\n#[ignore::macro_x]\n#[ignore]", True),
        ("#[cfg_attr(unix, test)]\n#[::allow]\n#[ignore]", True), ("#[cfg_attr(unix, test)]\n#[cfg_attr(windows, allow::macro_x)]\n#[ignore]", True),
        ("#[cfg_attr(unix, test)]\n#[cfg_attr(unix, allow::macro_x)]\n#[ignore]", False),
        ("#[cfg_attr(unix, test)]\n#[allow(unused)]\n#[doc = \"x\"]\n#[should_panic]\n#[ignore]", False),
        # The built-in attributes of a function and the registered tools are inert, also inside unsafe(...).
        ("#[cfg_attr(unix, test)]\n#[unsafe(no_mangle)]\n#[ignore]", False),
        ('#[cfg_attr(unix, test)]\n#[unsafe(export_name = "x")]\n#[ignore]', False),
        ('#[cfg_attr(unix, test)]\n#[unsafe(link_section = ".x")]\n#[ignore]', False),
        ("#[cfg_attr(unix, test)]\n#[no_mangle]\n#[inline(never)]\n#[cold]\n#[ignore]", False),
        ('#[cfg_attr(unix, test)]\n#[target_feature(enable = "avx2")]\n#[track_caller]\n#[ignore]', False),
        ('#[cfg_attr(unix, test)]\n#[rustfmt::skip]\n#[clippy::cognitive_complexity = "10"]\n#[ignore]', False),
        # A registered tool's attribute never marks a test, whatever its last segment is.
        ("#[cfg_attr(unix, test)]\n#[rustfmt::test]\n#[ignore]", False), ("#[cfg_attr(unix, test)]\n#[clippy::test]\n#[ignore]", False),
        ("#[cfg_attr(unix, test)]\n#[unsafe(rustfmt::test)]\n#[ignore]", False), ("#[rustfmt::test]\n#[ignore]", True),
        ("#[cfg_attr(unix, test)]\n#[mytool::test]\n#[ignore]", True), ("#[cfg_attr(windows, test)]\n#[rustfmt::test]\n#[ignore]", True),
        ("#[cfg_attr(unix, test)]\n#[unsafe(macro_x)]\n#[ignore]", True), ("#[cfg_attr(unix, test)]\n#[unsafe]\n#[ignore]", True),
        ("#[cfg_attr(unix, test)]\n#[unsafe(doc::macro_x)]\n#[ignore]", True),
        ("#[cfg_attr(unix, test)]\n#[rustfmt::skip::macro_x]\n#[ignore]", True), ("#[cfg_attr(unix, test)]\n#[::rustfmt::skip]\n#[ignore]", True),
        ("#[cfg_attr(unix, test)]\n#[my::rustfmt::skip]\n#[ignore]", True), ("#[cfg_attr(unix, test)]\n#[cfg_attr(windows, unsafe(macro_x))]\n#[ignore]", True),
        ("#[cfg_attr(unix, test)]\n#[cfg_attr(unix, cfg_attr)]\n#[ignore]", False),   # unreadable, but guarded off
        ("#[cfg_attr(unix, test)]\n#[cfg_attr(windows, cfg_attr)]\n#[ignore]", True),
        ('#[cfg_attr(feature = "x", test)]\n#[ignore]', True), ("#[ignore]", True),
    )

    def test_a_test_macro_is_a_test_attribute_and_an_unknown_attribute_may_be_one(self):
        for attributes, refused in self.TEST_MACROS:
            with self.subTest(attributes):
                targets = self.crate(self.live(attributes + "\nfn owned() {}"))
                if refused:
                    self.refused(targets)
                else:
                    self.assertEqual(self.predict(targets), 0)

    def test_an_attribute_the_reader_cannot_classify_fails_closed(self):
        for attribute in self.UNDECIDED_IGNORE:
            with self.subTest(attribute):
                self.refused(self.crate(self.live("#[test]\n" + attribute + "\nfn owned() {}")))
        for attribute in self.UNDECIDED_CFG:
            with self.subTest(attribute):
                self.refused(self.crate(self.live("#[test]\n#[ignore]\n" + attribute + "\nfn owned() {}")))
        for body in ("#[test]\nfn owned() { #![cfg_attr(feature = \"x\", ignore)] }",
                     "#[test]\n#[ignore]\nfn owned() { #![cfg(feature = \"x\")] }"):
            with self.subTest(body):
                self.refused(self.crate(self.live(body)))

    def refused_name(self, targets, name):
        with self.assertRaisesRegex(audit.InventoryError, "^predicted on win32: .*" + re.escape(name)):
            self.predict(targets)

    def test_only_a_linux_run_predicts(self):
        self.assertEqual(self.predict(self.crate("mod live {\n" + self.TEST + "}\n"), platform="win32"), 0)

    def test_the_command_runs_the_prediction_after_the_validation(self):
        calls = []
        with patch.object(audit, "discover", return_value={}), \
                patch.object(audit, "validate", side_effect=lambda *a: calls.append("validate") or 0), \
                patch.object(audit, "rule_assignments", return_value={}), \
                patch.object(audit, "predict_win32", side_effect=lambda *a: calls.append("predict") or 0):
            audit.main()
        self.assertEqual(calls, ["validate", "predict"])


def load_tests(loader, tests, pattern):
    import ignored_test_inventory_closed_test as closed
    import ignored_test_inventory_history_test as history
    import ignored_test_inventory_obligations_test as obligations
    tests.addTests(loader.loadTestsFromModule(closed))
    tests.addTests(loader.loadTestsFromModule(history))
    tests.addTests(loader.loadTestsFromModule(obligations))
    return tests


if __name__ == '__main__':
    unittest.main()
