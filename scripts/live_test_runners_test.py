#!/usr/bin/env python3
"""Regressions for live-test execution ownership, without starting fixtures."""

import argparse
from contextlib import redirect_stdout
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shlex
import signal
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from unittest import mock

import ignored_test_inventory as inventory


ROOT = Path(__file__).resolve().parents[1]
_spec = importlib.util.spec_from_file_location("live_shards", ROOT / "scripts/live-shards.py")
SHARDS = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(SHARDS)
# The stop grace for the survivor-drain tests. `wait_groups` returns as soon as
# the group exits, so a passing run never waits for it; it only bounds a real
# failure. One second raced the child's SIGTERM handler under gate load (#3086).
SURVIVOR_GRACE_SECONDS = 10
# Source shared by every `docker` stand-in below (they run as separate
# processes, so it is text, not an import) and executed here for the tests'
# own assertions, so both sides read a `docker exec` the same way (#2847).
DOCKER_STAND_IN_HELPERS = r'''
import fcntl

# Options of `docker exec` that take a value; any other option is a flag.
_EXEC_VALUE_OPTIONS = {"-u", "--user", "-e", "--env", "--env-file", "-w", "--workdir",
                       "--detach-keys"}


def container_of(command):
    # `docker exec -i <name> ...` has "-i" where `docker exec <name> ...` has
    # the name; indexing by position made the two parallel pg_partman installs
    # share one counter file named "-i" (#2847).
    args = iter(command[2:])
    for arg in args:
        if arg in _EXEC_VALUE_OPTIONS:
            next(args, None)
        elif not arg.startswith("-"):
            return arg
    raise ValueError("no container in " + repr(command))


def bump(path):
    # Read-modify-write under a lock: `write_text` truncates before it writes,
    # so a second stand-in started together with the first could read the file
    # between the two and fail on int("") (#2847). The lock covers the whole
    # update, so a reader never sees a half-written counter.
    with open(path, "a+") as counter:
        fcntl.flock(counter, fcntl.LOCK_EX)
        counter.seek(0)
        text = counter.read()
        count = int(text) + 1 if text else 1
        counter.seek(0)
        counter.truncate()
        counter.write(str(count))
    return count
'''
_helpers = {}
exec(DOCKER_STAND_IN_HELPERS, _helpers)
container_of = _helpers["container_of"]

FIXTURE_NAMES = {
    "PBPS_TEST_MSSQL_NAME": "pbps-test-mssql",
    "PBPS_TEST_MSSQL_EXPRESS_NAME": "pbps-test-mssql-express",
    "PBPS_TEST_MSSQL_SCRATCH_NAME": "pbps-test-mssql-scratch",
    "PBPS_TEST_PG_NAME": "pbps-test-pg",
    "PBPS_TEST_PG_OLD_NAME": "pbps-test-pg16",
    "PBPS_TEST_PG_SCRATCH_NAME": "pbps-test-pg-scratch",
}


def fixture_environment(**overrides):
    # Host-local lane settings must not turn default-name regressions into
    # custom-name runs or silently change the endpoints asserted below.
    env = {key: value for key, value in os.environ.items()
           if key != "NAME" and not key.startswith(("PBPS_TEST_", "PBPS_LIVE_"))}
    env.update(overrides)
    return env


def job_commands(workflow, job):
    # These invocations are single-line run steps. A comment or the same
    # command in another job cannot supply this engine's live connection.
    jobs = list(re.finditer(r"^  ([\w-]+):\s*$", workflow, re.MULTILINE))
    for index, match in enumerate(jobs):
        if match[1] == job:
            end = jobs[index + 1].start() if index + 1 < len(jobs) else len(workflow)
            body = workflow[match.end():end]
            return [shlex.split(command) for command in
                    re.findall(r"^      - run: (.+)$", body, re.MULTILINE)]
    return []


class CIShardedExecution(unittest.TestCase):
    def test_round_robin_sorts_the_full_list_and_new_names_have_one_share(self):
        names = ["zebra", "alpha", "future_case", "function_called", "beta", "猫"]
        groups = SHARDS.partition(names, 3, "", None, round_robin=True)
        self.assertEqual(groups, [sorted(names)[i::3] for i in range(3)])
        for name in ("new_trigger", "a", "another_case"):
            expanded = names + [name]
            assigned = SHARDS.partition(expanded, 3, "", None, round_robin=True)
            SHARDS.verify_union(expanded, assigned)
            self.assertEqual(sum(name in group for group in assigned), 1)
        for broken in (groups[1:], [*groups, [names[0]]]):
            with self.assertRaisesRegex(ValueError, "shard union"):
                SHARDS.verify_union(names, broken)

    def run_ci(self, value="0/3", mode="ok", extra=(), options=()):
        with tempfile.TemporaryDirectory(prefix="pbps-ci-shard-") as temporary:
            root = Path(temporary)
            client = root / "cargo"
            client.write_text(f"#!{sys.executable}\n" + r"""
import json, os, sys
from pathlib import Path
args = sys.argv[1:]
with Path(os.environ["PBPS_CI_CALLS"]).open("a") as f:
    f.write(json.dumps(args) + "\n")
mode = os.environ["PBPS_CI_MODE"]
names = ["zebra", "alpha", "future_case", "function_called", "beta", "猫"]
if "--list" in args:
    if mode == "list-failed": sys.exit(4)
    if mode == "empty": names = []
    if mode == "short": names = names[:1]
    if mode == "unreadable":
        print("unreadable"); sys.exit(0)
    tail = args[args.index("--") + 1:]
    skips = [tail[i + 1] for i, a in enumerate(tail[:-1]) if a == "--skip"]
    filters = [a for i, a in enumerate(tail) if not a.startswith("-")
               and (i == 0 or tail[i - 1] != "--skip")]
    names = [n for n in names if (not filters or any(f in n for f in filters))
             and not any(skip in n for skip in skips)]
    for name in names: print(name + ": test")
    print(f"\n{len(names)} tests, 0 benchmarks")
else:
    tail = args[args.index("--") + 1:]
    names = [a for i, a in enumerate(tail) if not a.startswith("-")
             and (i == 0 or tail[i - 1] != "--skip")]
    if mode == "missing": names = names[:-1]
    if mode == "duplicate": names.append(names[0])
    if mode == "extra": names.append("unassigned_case")
    print(f"\nrunning {len(names)} tests")
    failed = 0
    for name in names:
        status = "FAILED" if mode == "failed" and not failed else "ok"
        failed += status == "FAILED"
        print(f"test {name} ... {status}")
    print(f"\ntest result: {'FAILED' if failed else 'ok'}. {len(names)-failed} passed; "
          f"{failed} failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s")
    sys.exit(bool(failed))
""", encoding="utf-8")
            client.chmod(0o755)
            calls = root / "calls"
            env = dict(os.environ, PATH=str(root) + os.pathsep + os.environ["PATH"],
                       PBPS_CI_CALLS=str(calls), PBPS_CI_MODE=mode)
            result = subprocess.run(
                [sys.executable, str(SHARDS.SCRIPT), "ci", *options, value, "test",
                 "-p", "pbps-cli", "--test", "flow_pg", "--", "--ignored", *extra],
                cwd=ROOT, env=env, text=True, capture_output=True, timeout=20)
            recorded = [json.loads(line) for line in calls.read_text().splitlines()] if calls.exists() else []
            return result, recorded

    def test_ci_runs_each_exact_share_serially_without_fixture_operations(self):
        expected = sorted(["zebra", "alpha", "future_case", "function_called", "beta", "猫"])
        actual = []
        for index in range(3):
            result, calls = self.run_ci(f"{index}/3")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn(f"ci shard {index}/3: 2/6 tests", result.stdout)
            self.assertEqual(len(calls), 2)
            self.assertIn("--list", calls[0])
            self.assertIn("--exact", calls[1])
            self.assertIn("--test-threads=1", calls[1])
            assigned = [a for a in calls[1][calls[1].index("--") + 1:] if not a.startswith("-")]
            self.assertEqual(assigned, expected[index::3])
            actual.extend(assigned)
        self.assertEqual(sorted(actual), expected)

    def test_ci_does_not_enter_container_provisioning_or_cleanup(self):
        listing = subprocess.CompletedProcess([], 0, "b: test\na: test\n2 tests, 0 benchmarks\n")
        with mock.patch.object(SHARDS, "FixtureRun", side_effect=AssertionError("fixture lifecycle")), \
             mock.patch.object(SHARDS, "fixture_env", side_effect=AssertionError("fixture rewrite")), \
             mock.patch.object(SHARDS, "drive", side_effect=AssertionError("local driver")), \
             mock.patch.object(SHARDS.shutil, "which", return_value="/fake/cargo"), \
             mock.patch.object(SHARDS.subprocess, "run", return_value=listing) as enumerate_tests, \
             mock.patch.object(SHARDS, "run_tests", return_value=({}, 0, 0, True, False)) as execute, \
             mock.patch.object(sys, "argv", ["live-shards.py", "ci", "0/2", "test",
                                            "-p", "pbps-cli", "--test", "flow_pg", "--", "--ignored"]), \
             redirect_stdout(io.StringIO()):
            self.assertEqual(SHARDS.main(), 0)
        enumerate_tests.assert_called_once()
        self.assertEqual(enumerate_tests.call_args.args[0][0], "/fake/cargo")
        execute.assert_called_once()
        self.assertEqual(execute.call_args.args[1], ["a"])

    def test_ci_refuses_zero_total_empty_share_unreadable_list_and_failed_discovery(self):
        for value, mode, message in (("0/3", "empty", "zero tests"),
                                     ("1/3", "short", "no assigned tests"),
                                     ("0/3", "unreadable", "unreadable or incomplete"),
                                     ("0/3", "list-failed", "cargo --list failed")):
            with self.subTest(mode=mode):
                result, calls = self.run_ci(value, mode)
                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn(message, result.stderr)
                self.assertEqual(len(calls), 1)

    def test_ci_refuses_missing_duplicate_extra_and_failed_execution(self):
        for mode in ("missing", "duplicate", "extra", "failed"):
            with self.subTest(mode=mode):
                result, calls = self.run_ci(mode=mode)
                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(len(calls), 2)
                if mode != "failed":
                    self.assertIn("not reported exactly once", result.stderr)

    def test_ci_refuses_invalid_selectors_and_incompatible_modes_before_running_cargo(self):
        for value, extra in (("3/3", ()), ("0/0", ()), ("bad", ()),
                             ("0/3", ("--include-ignored",)), ("0/3", ("--unknown",))):
            with self.subTest(value=value, extra=extra):
                result, calls = self.run_ci(value, extra=extra)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(calls, [])

    def test_filtered_ci_preserves_skips_and_requires_the_full_expected_count(self):
        result, calls = self.run_ci("0/1", extra=("future", "--skip", "zebra"),
                                    options=("--expected-tests", "1"))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("future", calls[0])
        self.assertIn("--skip", calls[0])
        self.assertNotIn("future", calls[1])
        self.assertIn("future_case", calls[1])
        self.assertIn("--skip", calls[1])
        result, calls = self.run_ci(options=("--expected-tests", "7"))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("expected 7 tests, listed 6", result.stderr)
        self.assertEqual(len(calls), 1)

    def test_ci_receipts_audit_actual_union_and_refuse_missing_or_unselected_tests(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for index in range(3):
                result, _ = self.run_ci(f"{index}/3", options=("--output", str(root)))
                self.assertEqual(result.returncode, 0, result.stderr)
            result, _ = SHARDS.audit(root, 3, expected_invocations=1)
            self.assertEqual(result, {"passed": 6, "failed": 0, "union": "exact"})
            command = [sys.executable, str(SHARDS.SCRIPT), "audit", str(root), "3",
                       "--expected-invocations", "1"]
            audited = subprocess.run(command, text=True, capture_output=True, timeout=20)
            self.assertEqual(audited.returncode, 0, audited.stderr)
            self.assertEqual(json.loads(audited.stdout), result)
            path = next((root / "1").glob("*.json"))
            original = path.read_text()
            row = json.loads(original)
            row["assigned"].pop()
            path.write_text(json.dumps(row))
            with self.assertRaisesRegex(ValueError, "assignment differs"):
                SHARDS.audit(root, 3)
            path.write_text(original)
            for receipt in root.glob("*/*.json"):
                row = json.loads(receipt.read_text())
                row["listed"].append("test_no_shard_selected")
                receipt.write_text(json.dumps(row))
            with self.assertRaisesRegex(ValueError, "shard union"):
                SHARDS.audit(root, 3)
            path.unlink()
            with self.assertRaisesRegex(ValueError, "invocation receipt count"):
                SHARDS.audit(root, 3, expected_invocations=1)

    def test_empty_invocation_receipts_are_allowed_but_an_empty_whole_shard_still_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            options = ("--allow-empty", "--output", str(root))
            for index in range(3):
                result, calls = self.run_ci(f"{index}/3", mode="short", options=options)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(len(calls), 2 if index == 0 else 1)
            with self.assertRaisesRegex(ValueError, "empty for the whole suite"):
                SHARDS.audit(root, 3, expected_invocations=1)
            for index in range(3):
                result, _ = self.run_ci(f"{index}/3", extra=("--skip", "absent"), options=options)
                self.assertEqual(result.returncode, 0, result.stderr)
            result, _ = SHARDS.audit(root, 3, expected_invocations=2)
            self.assertEqual(result, {"passed": 7, "failed": 0, "union": "exact"})
        result, calls = self.run_ci("1/3", mode="short", options=("--allow-empty",))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("require audited receipts", result.stderr)
        self.assertEqual(calls, [])

    def test_resolver_matrix_retains_every_selection_and_required_union_audit(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        runs = list(inventory.workflow_runs(workflow, "resolver-mssql"))
        commands = [c for run in runs for c in inventory.shell_commands(run)]
        selections = [inventory.cargo_selection(c) for c in commands]
        selections = [s for s in selections if s is not None]
        expected_filters = {"scratch2236", "deployer2267", "staged2268", "externals2269",
                            "mssql_live_tests", "engine::mssql_live_tests", "recovery2410::",
                            "rehearsal2379_mssql_cases::", "trace2488::"}
        self.assertEqual(len(selections), 3 * len(expected_filters))
        for index in range(3):
            selected = [c for c in commands if f"{index}/3" in c]
            self.assertEqual({next(f for f in c if f in expected_filters) for c in selected},
                             expected_filters)
            self.assertEqual(len(selected), len(expected_filters))
            kill = [c for c in selected if "recovery2410::" in c]
            self.assertEqual(len(kill), 1)
            self.assertEqual(kill[0][kill[0].index("--expected-tests") + 1], "6")
            rehearsal = [c for c in selected if "rehearsal2379_mssql_cases::" in c]
            self.assertEqual(len(rehearsal), 1)
            self.assertEqual(rehearsal[0][rehearsal[0].index("--expected-tests") + 1], "12")
        body = workflow.split("  resolver-mssql:\n")[1].split("  resolver-localdb:\n")[0]
        self.assertIn("source scripts/resolver-mssql-fixtures.sh", body)
        self.assertIn("fail-fast: false", body)
        self.assertIn("--skip an_express_supplied_reference_predicts_a_fresh_database_exactly", body)
        self.assertIn("--skip an_express_database_closed_before_its_read_still_reads_as_open", body)
        gate = workflow.split("  gate:\n")[1]
        self.assertRegex(gate, r"needs: \[[^\]]*resolver-mssql")
        self.assertIn("merge-multiple: true", gate)
        self.assertIn(f"audit .resolver-mssql 3 --expected-invocations {len(expected_filters)}", gate)

    def test_assertion_census_runs_alone_one_test_at_a_time_and_before_the_parallel_run(self):
        # The census reads the whole instance, so a sibling's database, msdb grant
        # or master DDL changes its verdict or deadlocks it (#2631, #2618). The
        # inventory accepts a run that executes it beside siblings, so pin the
        # shape here: its own invocation, one thread, first, and skipped by the
        # parallel invocation that follows.
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        script = (ROOT / "scripts/live-tests.sh").read_text()
        for owner, commands in (
            ("the CI live job", job_commands(workflow, "live")),
            ("scripts/live-tests.sh", list(inventory.shell_commands(script))),
        ):
            dialect = [c for c in commands
                       if c[:2] == ["cargo", "test"] and "pbps-mssql" in c and "live" in c
                       and "--" in c and "--ignored" in c[c.index("--"):]]
            census = [c for c in dialect if "assertions2401::" in c[c.index("--"):]
                      and "--skip" not in c[c.index("--"):]]
            self.assertEqual(len(census), 1, owner)
            self.assertIn("--test-threads=1", census[0], owner)
            parallel = [c for c in dialect if not any(t.startswith("--test-threads") for t in c)
                        and "scratch2236" in c]
            self.assertEqual(len(parallel), 1, owner)
            skipped = [parallel[0][i + 1] for i, a in enumerate(parallel[0][:-1]) if a == "--skip"]
            self.assertIn("assertions2401::", skipped, owner)
            self.assertLess(dialect.index(census[0]), dialect.index(parallel[0]), owner)
            # Negatives: no other invocation runs the census beside siblings.
            others = [c for c in dialect if c is not census[0]
                      and "assertions2401::" in c[c.index("--"):]
                      and "--skip" not in c[c.index("--"):]]
            self.assertEqual(others, [], owner)


class ShardedExecution(unittest.TestCase):
    def test_an_exited_leaders_survivor_is_drained_before_ownership_is_retired(self):
        self.assert_survivor_is_drained(0)

    def test_delayed_pid_publication_still_drains_the_exited_leaders_survivor(self):
        self.assert_survivor_is_drained(0.25)

    def test_a_survivor_slower_than_a_second_to_clean_up_is_still_drained(self):
        # A loaded machine can leave the child unscheduled for over a second
        # after SIGTERM (#3086). The grace must outlast that, not race it.
        self.assert_survivor_is_drained(0, cleanup_delay=1.5)

    def assert_survivor_is_drained(self, write_delay, cleanup_delay=0):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            child = root / "child"
            cleaned = root / "cleaned"
            command = [sys.executable, "-c", r"""
import os, signal, sys, time
from pathlib import Path
root = Path(sys.argv[1])
if os.fork() == 0:
    def cleanup(*_):
        time.sleep(float(sys.argv[3]))
        (root / "cleaned").touch()
        os._exit(0)
    signal.signal(signal.SIGTERM, cleanup)
    # Existence releases the leader, so publish only the closed, complete PID.
    pending = root / "child.pending"
    with pending.open("w") as output:
        time.sleep(float(sys.argv[2]))
        output.write(str(os.getpid()))
    pending.replace(root / "child")
    while True:
        time.sleep(0.01)
deadline = time.monotonic() + 5
while not (root / "child").exists():
    if time.monotonic() >= deadline:
        sys.exit("child did not publish its PID")
    time.sleep(0.001)
os._exit(0)
""", str(root), str(write_delay), str(cleanup_delay)]
            fixture = SHARDS.FixtureRun([])
            try:
                with mock.patch.object(SHARDS, "container_names", return_value=set()), \
                     mock.patch.object(SHARDS, "RUNNER_STOP_GRACE_SECONDS", SURVIVOR_GRACE_SECONDS):
                    with fixture:
                        self.assertEqual(fixture.run(command), 0)
                        self.assertTrue(cleaned.exists(), "the first-pass writer must finish before reuse")
                        self.assertEqual(fixture.processes, [])
                    pid = child.read_text()
                    self.assertRegex(pid, r"^[1-9][0-9]*\Z", "the published PID must be complete")
                    with self.assertRaises(ProcessLookupError):
                        os.kill(int(pid), 0)
            finally:
                # Test failure must not leave the regression's own sleeper.
                if child.exists():
                    try:
                        os.kill(int(child.read_text()), signal.SIGKILL)
                    except ProcessLookupError:
                        pass

    def test_unconfirmed_group_exit_fails_and_retains_ownership(self):
        with self.assertRaisesRegex(ValueError, "owned runner process groups did not exit: 1000"):
            self.stop_fake_runners(["unconfirmed"])

    def test_descendant_cleanup_finishes_after_its_runner_leader_exits(self):
        events, elapsed, _ = self.stop_fake_runners(["cleanup"])
        kinds = [event[0] for event in events]
        self.assertIn("cleanup", kinds, "SIGKILL must not bypass the helper's finally block")
        self.assertLess(kinds.index("leader-exit"), kinds.index("cleanup"))
        self.assertNotIn("kill", kinds)
        self.assertLess(elapsed, 0.2)

    def test_ignoring_descendant_is_killed_at_the_deadline_after_its_leader_exits(self):
        events, elapsed, fixture = self.stop_fake_runners(["ignore"])
        self.assertEqual(fixture.processes, [], "the leader was already reaped")
        self.assertEqual([event[0] for event in events], ["term", "wait", "leader-exit", "kill"])
        self.assertAlmostEqual(elapsed, 0.2)
        self.assertAlmostEqual(events[-1][2], 0.2)

    def test_runner_shutdown_uses_one_deadline_and_releases_the_registry_lock(self):
        events, elapsed, _ = self.stop_fake_runners(["blocked", "blocked"])
        self.assertEqual([event[0] for event in events], ["term", "term", "wait", "wait", "kill", "kill",
                                                            "wait", "leader-exit", "wait", "leader-exit"])
        waits = [event[2] for event in events if event[0] == "wait"]
        self.assertEqual(waits[:2], [0.2, 0])
        self.assertEqual(waits[2:], [0.2, 0.2])
        self.assertAlmostEqual(elapsed, 0.2)

    def test_already_gone_runner_groups_need_no_escalation(self):
        events, elapsed, _ = self.stop_fake_runners(["gone"])
        self.assertNotIn("kill", [event[0] for event in events])
        self.assertEqual(elapsed, 0)

    def stop_fake_runners(self, behaviors):
        fixture = SHARDS.FixtureRun([])
        clock, events = [0.0], []
        groups = {1000 + index: {"behavior": behavior, "alive": behavior != "gone", "term": None}
                  for index, behavior in enumerate(behaviors)}

        def send(pid, sig):
            group = groups[pid]
            if sig == signal.SIGTERM:
                self.assertTrue(fixture.lock.acquire(blocking=False))
                fixture.lock.release()
                events.append(("term", pid, clock[0]))
                group["term"] = clock[0]
            elif sig == signal.SIGKILL:
                events.append(("kill", pid, clock[0]))
                group["alive"] = group["behavior"] == "unconfirmed"
                return
            elif group["behavior"] == "cleanup" and group["term"] is not None:
                if clock[0] >= group["term"] + 0.05:
                    events.append(("cleanup", pid, clock[0]))
                    group["alive"] = False
            if not group["alive"]:
                raise ProcessLookupError(pid)

        def wait(process, timeout):
            # The real worker removes its leader under this lock after wait().
            # Holding the registry lock throughout shutdown would deadlock it.
            self.assertTrue(fixture.lock.acquire(blocking=False))
            try:
                self.assertTrue(fixture.stopped)
                if groups[process.pid].get("reaped"):
                    return 0
                events.append(("wait", process.pid, timeout))
                if groups[process.pid]["behavior"] != "blocked" or not groups[process.pid]["alive"]:
                    groups[process.pid]["reaped"] = True
                    events.append(("leader-exit", process.pid, clock[0]))
                    return 0
            finally:
                fixture.lock.release()
            clock[0] += timeout
            raise subprocess.TimeoutExpired("fake runner", timeout)

        for pid in groups:
            process = mock.Mock(pid=pid)
            process.wait.side_effect = lambda timeout, process=process: wait(process, timeout)
            fixture.processes.append(process)

        def sleep(seconds):
            self.assertGreater(seconds, 0)
            clock[0] += seconds

        with mock.patch.object(SHARDS, "RUNNER_STOP_GRACE_SECONDS", 0.2, create=True), \
             mock.patch.object(SHARDS.os, "killpg", side_effect=send), \
             mock.patch.object(SHARDS.time, "monotonic", side_effect=lambda: clock[0]), \
             mock.patch.object(SHARDS.time, "sleep", side_effect=sleep):
            try:
                fixture.stop()
            except ValueError:
                self.assertEqual([p.pid for p in fixture.processes], list(groups))
                raise
        return events, clock[0], fixture

    def test_default_ports_avoid_ephemeral_and_canonical_runner_ports(self):
        ports = []
        with mock.patch.object(SHARDS, "ephemeral_ports", return_value=(32768, 60999)):
            for suite, count in (("mssql", 4), ("pg", 4)):
                for index in range(count):
                    env = SHARDS.fixture_env(suite, index, {})
                    ports.extend(int(env[port]) for _, port, _, _ in SHARDS.FIXTURES[suite])
        self.assertEqual(len(ports), len(set(ports)))
        self.assertTrue(all(port < 32768 for port in ports))
        self.assertTrue(set(ports).isdisjoint(
            {14330, 14331, 14332, 15432, 15433, 15434, 54320, 54321, 54322}))

    def test_the_workflow_publishes_no_host_port_in_the_ephemeral_range(self):
        # A published port the runner's own outgoing connections can take makes
        # Docker fail to bind it, and the job ends before any step runs (#3034).
        # 32768 is where Linux's default ephemeral range starts.
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        published = [int(port) for pair in re.findall(
            r"^\s*-\s+(\d+):\d+\s*$|\s-p\s+(?:[\d.]+:)?(\d+):\d+", workflow, re.M)
            for port in pair if port]
        self.assertIn(14330, published)
        self.assertIn(15432, published)
        self.assertEqual([port for port in published if port >= 32768], [])
        # Each address a job is given names a port the workflow publishes.
        named = [int(port) for port in re.findall(
            r"(?:localhost,|port=|127\.0\.0\.1:)(\d{4,5})\b", workflow)]
        self.assertTrue(named)
        self.assertEqual(sorted(set(named) - set(published)), [])

    def test_ephemeral_overlap_names_each_fixture_and_refuses_before_launch(self):
        for suite in SHARDS.RUNNERS:
            for name, port, _, _ in SHARDS.FIXTURES[suite]:
                for base in (39990, 40000):
                    with self.subTest(suite=suite, port=port, base=base), \
                         mock.patch.object(SHARDS, "ephemeral_ports", return_value=(40000, 40010)):
                        with self.assertRaisesRegex(ValueError, f"owned-s1.*{port}=400[01]0"):
                            SHARDS.fixture_env(suite, 1, {name: "owned", port: str(base)})
        with mock.patch.object(SHARDS, "ephemeral_ports", return_value=(27320, 27330)):
            with self.assertRaisesRegex(ValueError, "overlaps host ephemeral range"):
                self.overlap_run()
        with mock.patch.object(SHARDS, "ephemeral_ports", return_value=(40000, 40010)):
            self.assertEqual(SHARDS.fixture_env("pg", 0, {"PBPS_TEST_PG_PORT": "39999"})
                             ["PBPS_TEST_PG_PORT"], "39999")
            self.assertEqual(SHARDS.fixture_env("pg", 0, {"PBPS_TEST_PG_PORT": "40011"})
                             ["PBPS_TEST_PG_PORT"], "40011")

    def test_unreadable_or_malformed_ephemeral_range_is_a_refusal(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "range"
            with mock.patch.object(SHARDS, "EPHEMERAL_RANGE", path):
                with self.assertRaisesRegex(ValueError, "cannot read host ephemeral port range"):
                    self.overlap_run()
                for text in ("", "32768", "low high", "32768 60999 extra", "0 65535", "40000 30000"):
                    path.write_text(text)
                    with self.subTest(text=text), self.assertRaisesRegex(ValueError, "ephemeral port range"):
                        SHARDS.fixture_env("pg", 0, {})
                path.write_text("32768\t60999\n")
                self.assertEqual(SHARDS.ephemeral_ports(), (32768, 60999))
                with mock.patch.object(Path, "read_text", side_effect=PermissionError("denied")):
                    with self.assertRaisesRegex(ValueError, "cannot read host ephemeral port range"):
                        SHARDS.fixture_env("pg", 0, {})

    def test_cleanup_removes_exact_owned_names_and_volumes_on_success_failure_and_failed_bind(self):
        foreign = ["pbps-test-shards0-pg-foreign", "pbps-test-shards0-pg16.extra"]
        for mode in ("ok", "failed", "bind-failed"):
            with self.subTest(mode=mode):
                remaining = []
                result, calls, _, _ = self.fake_run("pg", 1, mode, existing=foreign, remaining=remaining)
                self.assertEqual(result.returncode == 0, mode == "ok", result.stderr)
                created = [r["command"][r["command"].index("--name") + 1] for r in calls
                           if r["command"][:2] == ["docker", "run"]]
                removed = [r["command"][2:] for r in calls if r["command"][:2] == ["docker", "rm"]]
                self.assertTrue(created)
                self.assertCountEqual(removed, [["-f", "-v", name] for name in created])
                self.assertCountEqual(remaining, foreign)

    def test_cleanup_stops_runner_descendants_on_sigint_and_sigterm(self):
        for sig in (signal.SIGINT, signal.SIGTERM):
            with self.subTest(signal=sig):
                remaining = []
                result, calls, _, _ = self.fake_run("pg", 2, "interrupt", interrupt=sig,
                                                  remaining=remaining)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(signal.Signals(sig).name, result.stderr)
                self.assertEqual(remaining, [])
                created = [r["command"][r["command"].index("--name") + 1] for r in calls
                           if r["command"][:2] == ["docker", "run"]]
                removed = [r["command"][-1] for r in calls if r["command"][:2] == ["docker", "rm"]]
                self.assertTrue(created)
                self.assertCountEqual(removed, created)

    def test_interrupt_during_sampler_start_stops_the_started_thread(self):
        for create_thread in (False, True):
            with self.subTest(create_thread=create_thread), tempfile.TemporaryDirectory() as directory:
                self.check_sampler_start_interruption(directory, create_thread)

    def check_sampler_start_interruption(self, directory, create_thread):
        args = argparse.Namespace(suite="pg", mssql_shards=None, pg_shards=1,
                                  prefix="sampler", weights=None, measure=None, output=directory)
        started = []
        original_start = SHARDS.Thread.start

        def interrupt_start(thread):
            started.append((thread, thread._args[0]))
            if create_thread:
                original_start(thread)
            # A signal may arrive after start() creates the thread but
            # before the caller executes its next statement.
            raise InterruptedError("interrupted during sampler start")

        try:
            with mock.patch.object(SHARDS, "available_gb", return_value=32), \
                 mock.patch.object(SHARDS, "container_names", return_value=set()), \
                 mock.patch.object(SHARDS.Thread, "start", interrupt_start), \
                 redirect_stdout(io.StringIO()):
                with self.assertRaisesRegex(InterruptedError, "sampler start"):
                    SHARDS.drive(args)
            self.assertTrue(started)
            self.assertFalse(started[0][0].is_alive(), "interruption must not strand a non-daemon sampler")
        finally:
            for thread, stop in started:
                stop.set()
                if thread.ident is not None:
                    thread.join()

    def test_consecutive_prefixes_release_the_same_ports_for_the_next_run(self):
        remaining = []
        result, calls, summary, _ = self.fake_run("pg", 1, remaining=remaining, repeat_prefix="next-shard")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(summary["pg"]["union"], "exact")
        self.assertEqual(remaining, [])
        created = [r["command"][r["command"].index("--name") + 1] for r in calls
                   if r["command"][:2] == ["docker", "run"]]
        self.assertEqual(len(created), 6)
        self.assertTrue(any(name.startswith("pbps-test-shard") for name in created))
        self.assertTrue(any(name.startswith("next-shard") for name in created))

    def test_cleanup_failure_is_reported_and_other_owned_containers_are_still_removed(self):
        remaining = []
        result, calls, _, _ = self.fake_run("pg", 1, "cleanup-failed", remaining=remaining)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("fixture cleanup failed", result.stderr)
        self.assertIn("pbps-test-shards0-pg: removal denied", result.stderr)
        self.assertEqual(remaining, ["pbps-test-shards0-pg"])
        self.assertEqual(sum(r["command"][:2] == ["docker", "rm"] for r in calls), 3)

    def test_existing_assignment_and_unreadable_container_listing_are_never_owned(self):
        existing = ["pbps-test-shards0-pg"]
        remaining = []
        result, calls, _, _ = self.fake_run("pg", 1, existing=existing, remaining=remaining)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("fixture containers already exist", result.stderr)
        self.assertEqual(remaining, existing)
        self.assertFalse(any(r["command"][:2] in (["docker", "run"], ["docker", "rm"]) for r in calls))
        for mode in ("list-failed", "cleanup-list-failed"):
            with self.subTest(mode=mode):
                result, calls, _, _ = self.fake_run("pg", 1, mode)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("cannot list fixture containers", result.stderr)
                self.assertFalse(any(r["command"][:2] == ["docker", "rm"] for r in calls))

    def test_available_memory_requires_readable_memavailable(self):
        with mock.patch.object(SHARDS.subprocess, "check_output", return_value="Mem: 4096 1 2 3 4 3072\n"):
            self.assertEqual(SHARDS.available_gb(), 3)
        for output in ("", "Mem: 4096 1\n", "Mem: 1 2 3 4 5 ?\n",
                       "Mem: 1 2 3 4 5 6\nMem: 1 2 3 4 5 6\n"):
            with mock.patch.object(SHARDS.subprocess, "check_output", return_value=output):
                with self.assertRaises(ValueError):
                    SHARDS.available_gb()

    def test_joint_defaults_reserve_postgresql_before_sql_server(self):
        for memory, expected in ((64, {"mssql": 4, "pg": 4}),
                                 (25, {"mssql": 4, "pg": 4}),
                                 (24.96, {"mssql": 3, "pg": 4}),
                                 (23, {"mssql": 3, "pg": 4}),
                                 (22, {"mssql": 3, "pg": 4}),
                                 (21.99, {"mssql": 3, "pg": 4}),
                                 (21, {"mssql": 3, "pg": 4}),
                                 (20.99, {"mssql": 2, "pg": 4}),
                                 (19, {"mssql": 2, "pg": 4}),
                                 (18, {"mssql": 2, "pg": 4}),
                                 (17, {"mssql": 2, "pg": 4}),
                                 (16.99, {"mssql": 1, "pg": 4}),
                                 (16, {"mssql": 1, "pg": 4}),
                                 (15.99, {"mssql": 1, "pg": 4}),
                                 (13, {"mssql": 1, "pg": 4}),
                                 (11, {"mssql": 1, "pg": 2})):
            with self.subTest(memory=memory):
                counts = SHARDS.shard_counts(["mssql", "pg"], memory)
                self.assertEqual(counts, expected)
                self.assertLessEqual(SHARDS.mssql_memory(counts["mssql"]) + counts["pg"], memory)
        self.assertEqual(SHARDS.shard_counts(["pg"], 20), {"pg": 4})
        self.assertEqual(SHARDS.shard_counts(["mssql"], 24), {"mssql": 4})
        self.assertEqual(SHARDS.shard_counts(["mssql", "pg"], 25, mssql=4, pg=4), {"mssql": 4, "pg": 4})
        self.assertEqual(SHARDS.shard_counts(["mssql"], 21, mssql=4), {"mssql": 4})
        for memory, overrides in ((9, {}), (16.99, {"mssql": 2, "pg": 4}),
                                  (24.99, {"mssql": 4, "pg": 4}),
                                  (21.99, {"mssql": 4, "pg": None}),
                                  (64, {"mssql": 5}),
                                  (32, {"pg": 0}), (32, {"mssql": -1})):
            with self.assertRaises(ValueError):
                SHARDS.shard_counts(["mssql", "pg"], memory, **overrides)

    def test_express_names_are_pinned_and_weights_balance_around_their_load(self):
        express = sorted(SHARDS.EXPRESS_TESTS)
        names = express + ["a", "b", "c"]
        weights = {"bin:" + name: 10 for name in express}
        weights.update({"bin:a": 20, "bin:b": 15, "bin:c": 5})
        groups = SHARDS.partition(names, 4, "bin", weights)
        self.assertEqual(groups, [express, ["a"], ["b"], ["c"]])
        SHARDS.verify_express(groups)
        SHARDS.verify_express(SHARDS.partition(names, 4, "bin", None))
        with self.assertRaisesRegex(ValueError, "Express"):
            SHARDS.verify_express([[], express, ["a", "b", "c"]])

    def test_express_classification_fails_before_launch_and_nonzero_shards_start_none(self):
        result, calls, _, _ = self.fake_run("mssql", 4, "express-missing")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("classified exact name", result.stderr)
        self.assertFalse(any(row["command"][0] == "docker" for row in calls))
        result, calls, summary, receipts = self.fake_run("mssql", 4)
        self.assertEqual(result.returncode, 0, result.stderr)
        started = [row for row in calls if row["command"][:2] == ["docker", "run"]
                   and "MSSQL_PID=Express" in row["command"]]
        self.assertEqual([row["environment"]["PBPS_LIVE_SHARD"] for row in started], ["0/4"])
        fourth = [row["command"] for row in calls if row["command"][:2] == ["docker", "run"]
                  and row["environment"]["PBPS_LIVE_SHARD"] == "3/4"]
        self.assertCountEqual([row[row.index("-p") + 1] for row in fourth],
                              ["26360:1433", "127.0.0.1:26362:1433"])
        for row in receipts:
            SHARDS.verify_express(row["groups"])
        self.assertEqual(summary["mssql"]["union"], "exact")

    def test_preflight_refuses_an_express_assignment_on_a_nonzero_shard(self):
        def listing(command, **kwargs):
            cargo = tuple(command[1:command.index("--") + 1])
            names = sorted(SHARDS.EXPRESS_INVENTORY[cargo])
            output = "\n".join(name + ": test" for name in names)
            return subprocess.CompletedProcess(command, 0, output + f"\n{len(names)} tests, 0 benchmarks\n")

        with mock.patch.object(SHARDS.subprocess, "run", side_effect=listing) as listed, \
             mock.patch.object(SHARDS, "partition", return_value=[[], sorted(SHARDS.EXPRESS_TESTS)]):
            with self.assertRaisesRegex(ValueError, "Express-needing test assigned outside shard zero"):
                SHARDS.preflight_express(2, {}, os.environ)
            self.assertEqual(listed.call_count, 1, "refuse during enumeration before any runner starts")

    def test_memory_sampling_keeps_lows_and_reports_unreadable_samples(self):
        for values, expected, errors in (([21, 13, 20], [32, 21, 13, 20], []),
                                         ([OSError("free failed")], [32], ["free failed"])):
            with self.subTest(values=values):
                stop = mock.Mock()
                stop.wait.side_effect = [False] * len(values) + [True]
                samples, observed_errors = [32], []
                with mock.patch.object(SHARDS, "available_gb", side_effect=values):
                    SHARDS.sample_memory(stop, samples, observed_errors)
                self.assertEqual(samples, expected)
                self.assertEqual(observed_errors, errors)
                self.assertTrue(all(call == mock.call(15) for call in stop.wait.call_args_list))

    def test_summary_records_memory_minimum_and_shard_wall_times_even_on_failure(self):
        for errors in ((), ("free failed",)):
            with self.subTest(errors=errors):
                code, summary, _, _ = self.overlap_run(memory_values=(21, 12), memory_errors=errors)
                self.assertEqual(code, int(bool(errors)))
                self.assertEqual(summary["run"]["minimum_available_gib"], 12)
                self.assertEqual(summary["run"]["memory_samples"], 3)
                self.assertEqual(summary["run"]["memory_sample_seconds"], 15)
                self.assertEqual(summary["run"]["memory_errors"], list(errors))
                for suite in SHARDS.RUNNERS:
                    self.assertEqual(summary[suite]["shard_seconds"], {"0": summary[suite]["seconds"]})
                    self.assertEqual(summary[suite]["union"], "exact")

    def test_unknown_weights_use_the_observed_median(self):
        groups = SHARDS.partition(list("abcdef"), 2, "bin", {"bin:a": 100, "bin:b": 10})
        self.assertEqual(groups, [["a", "b", "e"], ["c", "d", "f"]])

    def test_all_suites_overlap_and_a_serial_pool_fails_the_runner_barrier(self):
        for serial in (False, True):
            with self.subTest(serial=serial):
                code, summary, events, requested = self.overlap_run(serial=serial)
                self.assertEqual(requested, [2], "one pool must contain both suites")
                starts = [events[suite]["start"] for suite in SHARDS.RUNNERS]
                ends = [events[suite]["end"] for suite in SHARDS.RUNNERS]
                self.assertEqual(max(starts) < min(ends), not serial)
                self.assertEqual(code, 1 if serial else 0)
                self.assertEqual(set(summary) - {"run"}, set(SHARDS.RUNNERS))
                for suite in SHARDS.RUNNERS:
                    self.assertEqual(summary[suite]["failed"], 1 if serial else 0)

    def test_both_suites_are_audited_when_one_runner_fails(self):
        for failing in ("mssql", "malformed"):
            with self.subTest(failing=failing):
                code, summary, _, _ = self.overlap_run(failing=failing)
                self.assertEqual(code, 1)
                if failing == "mssql":
                    self.assertEqual(summary["mssql"]["failed"], 1)
                else:
                    self.assertEqual(summary["mssql"]["union"], "failed")
                self.assertEqual(summary["pg"]["passed"], 1)
                self.assertEqual(summary["pg"]["union"], "exact")

    def test_cross_suite_port_conflicts_refuse_before_either_runner_starts(self):
        with self.assertRaisesRegex(ValueError, "overlap"):
            self.overlap_run(overrides={"PBPS_TEST_PG_PORT": "26330"})

    def overlap_run(self, serial=False, failing="", overrides=None, memory_values=(), memory_errors=()):
        # The runners rendezvous only while both processes are alive. A single
        # worker cannot satisfy it, regardless of machine speed or test duration.
        with tempfile.TemporaryDirectory(prefix="pbps-suite-overlap-") as directory:
            root = Path(directory)
            (root / "scripts").mkdir()
            runner = root / "runner.py"
            runner.write_text(r'''
import json, os, sys, time
from pathlib import Path
root = Path(os.environ["PBPS_OVERLAP_ROOT"])
suite = sys.argv[1]
peer = "pg" if suite == "mssql" else "mssql"
started = time.monotonic()
active = root / (suite + ".active")
active.touch()
deadline = started + 1.5
while not (root / (peer + ".active")).exists() and time.monotonic() < deadline:
    time.sleep(0.01)
if (root / (peer + ".active")).exists():
    (root / (suite + ".seen")).touch()
while not (root / (peer + ".seen")).exists() and time.monotonic() < deadline:
    time.sleep(0.01)
overlap = (root / (suite + ".seen")).exists() and (root / (peer + ".seen")).exists()
failed = not overlap or os.environ["PBPS_OVERLAP_FAIL"] == suite
row = {"args": ["test"], "identity": suite, "listed": ["case"], "groups": [["case"]],
       "assigned": ["case"], "reported": {"case": {"status": "FAILED" if failed else "ok", "seconds": 1}},
       "pinned": False, "valid": True}
if suite == "mssql" and os.environ["PBPS_OVERLAP_FAIL"] == "malformed":
    row["groups"] = []
output = Path(os.environ["PBPS_LIVE_SHARD_DIR"])
output.mkdir(parents=True)
(output / "case.json").write_text(json.dumps(row))
(root / (suite + ".json")).write_text(json.dumps({"start": started, "end": time.monotonic()}))
active.unlink()
sys.exit(1 if failed else 0)
''')
            for suite, filename in SHARDS.RUNNERS.items():
                (root / "scripts" / filename).write_text(
                    "exec " + shlex.join([sys.executable, str(runner), suite]) + "\n")
            env = fixture_environment(PBPS_OVERLAP_ROOT=str(root), PBPS_OVERLAP_FAIL=failing)
            env.update(overrides or {})
            args = argparse.Namespace(suite="all", mssql_shards=1, pg_shards=1, prefix="overlap",
                                      weights=None, measure=None, output=str(root / "output"))
            executor = SHARDS.ThreadPoolExecutor
            requested = []

            def pool(max_workers):
                requested.append(max_workers)
                return executor(max_workers=1 if serial else max_workers)

            def sample(stop, samples, errors):
                samples.extend(memory_values)
                errors.extend(memory_errors)

            with mock.patch.object(SHARDS, "ROOT", root), \
                 mock.patch.object(SHARDS, "available_gb", return_value=32) as memory, \
                 mock.patch.object(SHARDS, "ThreadPoolExecutor", side_effect=pool), \
                 mock.patch.object(SHARDS, "sample_memory", side_effect=sample), \
                 mock.patch.object(SHARDS, "container_names", return_value=set()), \
                 mock.patch.object(SHARDS, "preflight_express", return_value=sorted(SHARDS.EXPRESS_TESTS)), \
                 mock.patch.dict(os.environ, env, clear=True), redirect_stdout(io.StringIO()):
                try:
                    code = SHARDS.drive(args)
                except ValueError:
                    self.assertFalse(list(root.glob("*.active")))
                    self.assertFalse(list(root.glob("*.seen")))
                    self.assertFalse(list(root.glob("mssql.json")))
                    self.assertFalse(list(root.glob("pg.json")))
                    raise
                self.assertEqual(memory.call_count, 1)
            summary = json.loads((root / "output/summary.json").read_text())
            events = {suite: json.loads((root / (suite + ".json")).read_text()) for suite in SHARDS.RUNNERS}
            return code, summary, events, requested

    def test_partition_is_deterministic_complete_and_rejects_missing_or_duplicate_names(self):
        names = [f"case_{i}" for i in range(40)]
        for weights in (None, {}, {"binary:case_0": 100.0, "binary:case_1": 50.0}):
            with self.subTest(weighted=bool(weights)):
                groups = SHARDS.partition(names, 3, "binary", weights)
                self.assertEqual(groups, SHARDS.partition(list(reversed(names)), 3, "binary", weights))
                SHARDS.verify_union(names, groups)
                dropped = json.loads(json.dumps(groups))
                next(group for group in dropped if group).pop()
                with self.assertRaisesRegex(ValueError, "union"):
                    SHARDS.verify_union(names, dropped)
                with self.assertRaisesRegex(ValueError, "union"):
                    SHARDS.verify_union(names, [*groups, [names[0]]])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            SHARDS.partition(["same", "same"], 2, "binary", {})

    def test_weighted_balance_puts_the_long_poles_on_different_shards(self):
        groups = SHARDS.partition(["a", "b", "c"], 2, "bin", {"bin:a": 10, "bin:b": 9})
        self.assertEqual(groups, [["a"], ["b", "c"]])
        self.assertEqual(SHARDS.partition(["a", "b", "c"], 2, "bin", {}), [["a", "c"], ["b"]])

    def test_shard_identities_are_disjoint_and_invalid_or_colliding_values_refuse(self):
        for suite in SHARDS.RUNNERS:
            first = SHARDS.fixture_env(suite, 0, {})
            second = SHARDS.fixture_env(suite, 1, {})
            for name, port, _, _ in SHARDS.FIXTURES[suite]:
                self.assertNotEqual(first[name], second[name])
                self.assertEqual(int(second[port]) - int(first[port]), 10)
            name_a, port_a, *_ = SHARDS.FIXTURES[suite][0]
            name_b, port_b, *_ = SHARDS.FIXTURES[suite][1]
            for overrides in ({name_a: "bad name"}, {name_a: "same", name_b: "same"},
                              {port_a: "65536"}, {port_a: "12345", port_b: "12345"}):
                with self.subTest(suite=suite, overrides=overrides):
                    with self.assertRaises((ValueError, TypeError)):
                        SHARDS.fixture_env(suite, 0, overrides)
        for value in ("", "1/1", "-1/2", "0/0", "0/two"):
            with self.assertRaises(ValueError):
                SHARDS.selector(value)

    def test_one_shard_preserves_the_canonical_invocation_sequence(self):
        for suite in SHARDS.RUNNERS:
            with self.subTest(suite=suite):
                plain, baseline, _, _ = self.fake_run(suite, None)
                result, calls, summary, receipts = self.fake_run(suite, 1)
                self.assertEqual(plain.returncode, 0, plain.stderr)
                self.assertEqual(result.returncode, 0, result.stderr)
                base = [r["command"][1:] for r in baseline if r["command"][0] == "cargo"]
                executed = [r["command"][1:] for r in calls if r["command"][0] == "cargo"
                            and "--list" not in r["command"]]
                self.assertEqual([c[:c.index("--")] for c in base],
                                 [c[:c.index("--")] for c in executed])
                self.assertCountEqual([r["args"] for r in receipts], base)
                self.assertEqual(summary[suite]["union"], "exact")
                self.assertTrue(all("--exact" in c and "--test-threads=1" in c for c in executed))

    def test_parallel_shards_skip_empty_invocations_and_execute_each_assignment_once(self):
        result, calls, summary, receipts = self.fake_run("pg", 2)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(summary["pg"]["union"], "exact")
        self.assertGreater(summary["pg"]["passed"], 0)
        self.assertEqual(summary["pg"]["failed"], 0)
        empty = [r for r in receipts if not r["assigned"]]
        self.assertTrue(empty, "the one-test type_slots invocation leaves one assignment empty")
        self.assertTrue(all(not r["reported"] for r in empty))
        runs = [r for r in calls if r["command"][0] == "cargo" and "--list" not in r["command"]]
        # Each nonempty invocation runs once; an empty filter must never reach
        # cargo because libtest would interpret it as selecting the whole binary.
        self.assertEqual(len(runs), sum(bool(r["assigned"]) for r in receipts))
        for record in runs:
            self.assertIn("--exact", record["command"])
        for index in range(2):
            names = {r["environment"]["PBPS_TEST_PG_NAME"] for r in calls
                     if r["environment"].get("PBPS_LIVE_SHARD") == f"{index}/2"}
            self.assertEqual(names, {f"pbps-test-shards{index}-pg"})
        transport = [r for r in calls if r["command"][:2] == ["python3", "scripts/live-transport.py"]]
        self.assertEqual(len(transport), 1)

    def test_missing_duplicate_failed_or_empty_libtest_reports_fail_the_driver(self):
        for mode in ("missing", "duplicate", "failed", "empty"):
            with self.subTest(mode=mode):
                result, _, summary, _ = self.fake_run("pg", 1, mode)
                self.assertNotEqual(result.returncode, 0)
                self.assertTrue(summary)
                self.assertTrue(summary["pg"]["failed"] or summary["pg"]["union"] == "failed")

    def test_direct_stderr_diagnostics_cannot_split_a_named_libtest_result(self):
        result, _, summary, _ = self.fake_run("pg", 1, "stderr")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(summary["pg"]["union"], "exact")
        self.assertEqual(summary["pg"]["failed"], 0)

    def test_an_accepted_zero_index_keeps_the_shard_zero_transport_obligation(self):
        result, calls, _, _ = self.fake_run("pg", None, selector="00/1")
        self.assertEqual(result.returncode, 0, result.stderr)
        transport = [r for r in calls if r["command"][:2] == ["python3", "scripts/live-transport.py"]]
        self.assertEqual(len(transport), 1)
        self.assertEqual(transport[0]["environment"]["PBPS_LIVE_SHARD"], "0/1")

    def test_whole_suite_empty_shard_fails_even_when_each_union_is_exact(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for i, assigned in enumerate((["one"], [])):
                (root / str(i)).mkdir()
                row = {"args": [], "identity": "bin", "listed": ["one"],
                       "groups": [["one"], []], "assigned": assigned, "pinned": False,
                       "reported": {n: {"status": "ok", "seconds": 1} for n in assigned},
                       "valid": True}
                (root / str(i) / "call.json").write_text(json.dumps(row))
            with self.assertRaisesRegex(ValueError, "empty for the whole suite"):
                SHARDS.audit(root, 2)

    def test_receipt_audit_independently_rejects_missing_duplicate_and_unreported_tests(self):
        for second in ("b", "c", "a", None):
            with tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                groups = [["a"], [second or "b"]]
                for index, assigned in enumerate(groups):
                    (root / str(index)).mkdir()
                    row = {"args": [], "identity": "bin", "listed": ["a", "b"],
                           "groups": groups, "assigned": assigned, "pinned": False,
                           "reported": {name: {"status": "ok", "seconds": 1} for name in assigned},
                           "valid": True}
                    if second is None and index == 1:
                        row["reported"] = {}
                    (root / str(index) / "call.json").write_text(json.dumps(row))
                if second == "b":
                    summary, _ = SHARDS.audit(root, 2)
                    self.assertEqual(summary, {"passed": 2, "failed": 0, "union": "exact"})
                else:
                    with self.assertRaises(ValueError):
                        SHARDS.audit(root, 2)

    def test_unreadable_lists_and_invalid_weights_are_not_empty_successes(self):
        for listing in ("", "one: test\n", "one: test\n2 tests, 0 benchmarks\n",
                        "one: test\none: test\n2 tests, 0 benchmarks\n"):
            with self.assertRaises(ValueError):
                SHARDS.listed_tests(listing)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "weights.json"
            self.assertIsNone(SHARDS.read_weights(path))
            path.write_text("{}")
            self.assertEqual(SHARDS.read_weights(path), {})
            for content in ("{", "[]", '{"bin:one": -1}', '{"bin:one": "slow"}', '{"x": NaN}'):
                path.write_text(content)
                with self.assertRaises(ValueError):
                    SHARDS.read_weights(path)

    def fake_run(self, suite, count, mode="ok", selector=None, existing=(), remaining=None,
                 interrupt=None, repeat_prefix=None):
        with tempfile.TemporaryDirectory(prefix="pbps-shard-regression-") as directory:
            root = Path(directory)
            containers = root / "containers"
            containers.mkdir()
            for name in existing:
                (containers / name).touch()
            clients = root / "clients"
            clients.mkdir()
            fake = clients / "client"
            fake.write_text(f"#!{sys.executable}\n" + r'''
import json, os, shutil, signal, subprocess, sys, time
from pathlib import Path
root = Path(os.environ["PBPS_SHARD_FAKE_ROOT"])
command = [Path(sys.argv[0]).name, *sys.argv[1:]]
if command[0] == "python3" and Path(command[1]).name == "live-shards.py":
    sys.exit(subprocess.run([sys.executable, *command[1:]]).returncode)
record = {"command": command, "environment": {k: v for k, v in os.environ.items()
          if k.startswith(("PBPS_TEST_", "PBPS_LIVE_"))}}
with (root / "calls").open("a") as log:
    log.write(json.dumps(record) + "\n")
if command[:2] == ["docker", "ps"]:
    if os.environ["PBPS_SHARD_FAKE_MODE"] == "list-failed" or (
            os.environ["PBPS_SHARD_FAKE_MODE"] == "cleanup-list-failed" and (root / "tested").exists()):
        print("listing denied", file=sys.stderr)
        sys.exit(1)
    for path in (root / "containers").iterdir():
        print(path.name)
elif command[:2] == ["docker", "rm"]:
    assert command[2:4] == ["-f", "-v"] and len(command) == 5, command
    if os.environ["PBPS_SHARD_FAKE_MODE"] == "cleanup-failed" and command[-1].endswith("s0-pg"):
        print("removal denied", file=sys.stderr)
        sys.exit(1)
    (root / "containers" / command[-1]).unlink()
elif command[0] == "free":
    print("Mem: 65536 0 65536 0 0 65536")
elif command[:2] == ["docker", "exec"]:
    if "SELECT CONVERT" in command[-1]:
        print("SQL_Latin1_General_CP1_CI_AS")
elif command[:2] == ["docker", "run"]:
    binding = command[command.index("-p") + 1]
    occupied = any(p.read_text() == binding for p in (root / "containers").iterdir())
    (root / "containers" / command[command.index("--name") + 1]).write_text(binding)
    if occupied or os.environ["PBPS_SHARD_FAKE_MODE"] == "bind-failed":
        print("failed to bind host port", file=sys.stderr)
        sys.exit(1)
elif command[0] == "sleep":
    pass
elif command[:2] == ["python3", "scripts/live-transport.py"]:
    for name in ("tls_a", "tls_b"):
        subprocess.run(["cargo", "test", "-p", "pbps-db", "--test", "live_transport", "--",
                        "--ignored", "--exact", name, "--test-threads=1", "--format=pretty",
                        "--color=never"], check=True)
elif command[0] == "cargo":
    tail = iter(command[command.index("--") + 1:])
    filters = []
    for arg in tail:
        if arg in ("--skip", "--test-threads", "--format", "--color"):
            next(tail)
        elif not arg.startswith("-"):
            filters.append(arg)
    if "--exact" in command:
        names = filters
    elif "type_slots" in command:
        names = ["one_case"]
    else:
        names = [f"{filters[0] if filters else 'fixture'}::case{i:02}" for i in range(12)]
        if not filters and os.environ["PBPS_SHARD_FAKE_SUITE"] == "mssql" and os.environ["PBPS_SHARD_FAKE_MODE"] != "express-missing":
            inventory = json.loads(os.environ["PBPS_SHARD_FAKE_EXPRESS"])
            names += inventory.get(command[command.index("-p") + 1], [])
    if "--list" in command:
        print("\n".join(n + ": test" for n in names))
        print(f"\n{len(names)} tests, 0 benchmarks")
    else:
        mode = os.environ["PBPS_SHARD_FAKE_MODE"]
        (root / "tested").touch()
        if mode == "interrupt":
            signal.signal(signal.SIGINT, signal.SIG_IGN)
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            (root / ("waiting-" + str(os.getpid()))).touch()
            while True:
                time.sleep(1)
        selected = names[1:] if mode == "missing" else ([] if mode == "empty" else names)
        print(f"\nrunning {len(selected)} tests")
        for index, name in enumerate(selected):
            if mode == "stderr":
                print(f"test {name} ... ", end="", flush=True)
                print("controlled direct stderr diagnostic", file=sys.stderr, flush=True)
                print("ok", flush=True)
            else:
                print(f"test {name} ... {'FAILED' if mode == 'failed' and index == 0 else 'ok'}")
            if mode == "duplicate" and index == 0:
                print(f"test {name} ... ok")
        failed = int(mode == "failed" and bool(selected))
        print(f"\ntest result: {'FAILED' if failed else 'ok'}. {len(selected)-failed} passed; "
              f"{failed} failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s")
        sys.exit(101 if failed else 0)
elif command[:2] == ["docker", "cp"]:
    pass
elif command[:2] != ["python3", "scripts/check-live-fixture.py"]:
    raise RuntimeError("unexpected external client: " + repr(command))
''')
            fake.chmod(0o755)
            for name in ("cargo", "docker", "python3", "sleep", "free"):
                (clients / name).symlink_to(fake)
            output = root / "results"
            env = fixture_environment(PATH=str(clients) + os.pathsep + os.environ["PATH"],
                                      PBPS_SHARD_FAKE_ROOT=str(root), PBPS_SHARD_FAKE_MODE=mode,
                                      PBPS_SHARD_FAKE_SUITE=suite,
                                      PBPS_SHARD_FAKE_EXPRESS=json.dumps({cargo[2]: sorted(names)
                                          for cargo, names in SHARDS.EXPRESS_INVENTORY.items()}))
            if selector is not None:
                env.update(PBPS_LIVE_SHARD=selector,
                           PBPS_LIVE_SHARD_DIR=str(output / suite / "0"))
            if count is None:
                command = ["bash", "scripts/" + SHARDS.RUNNERS[suite]]
            else:
                command = [sys.executable, "scripts/live-shards.py", "--suite", suite,
                           "--" + suite + "-shards", str(count), "--prefix", "pbps-test-shard",
                           "--output", str(output), "--measure", str(root / "weights.json")]
            if interrupt is not None:
                # Exercise escalation without waiting the production grace.
                entry = root / "driver.py"
                entry.write_text("import importlib.util, sys\n"
                                 f"spec = importlib.util.spec_from_file_location('driver', {str(SHARDS.SCRIPT)!r})\n"
                                 "driver = importlib.util.module_from_spec(spec)\n"
                                 "spec.loader.exec_module(driver)\n"
                                 "driver.RUNNER_STOP_GRACE_SECONDS = 0.2\n"
                                 "sys.exit(driver.main())\n")
                command[1] = str(entry)
            with subprocess.Popen(command, cwd=ROOT, env=env, text=True,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
                if interrupt is not None:
                    deadline = time.monotonic() + 20
                    while not list(root.glob("waiting-*")) and process.poll() is None and time.monotonic() < deadline:
                        time.sleep(0.01)
                    self.assertTrue(list(root.glob("waiting-*")), "runner must reach the interrupt barrier")
                    process.send_signal(interrupt)
                try:
                    stdout, stderr = process.communicate(timeout=60 if interrupt is None else 10)
                except subprocess.TimeoutExpired:
                    # Keep a broken implementation from stranding fake clients.
                    for path in root.glob("waiting-*"):
                        try:
                            os.kill(int(path.name.split("-")[1]), signal.SIGKILL)
                        except ProcessLookupError:
                            pass
                    process.kill()
                    process.communicate(timeout=10)
                    self.fail("driver did not stop runner descendants and clean up")
                result = subprocess.CompletedProcess(command, process.returncode, stdout, stderr)
            if repeat_prefix is not None:
                self.assertEqual(result.returncode, 0, result.stderr)
                command[command.index("--prefix") + 1] = repeat_prefix
                output = root / "next-results"
                command[command.index("--output") + 1] = str(output)
                result = subprocess.run(command, cwd=ROOT, env=env, text=True,
                                        capture_output=True, timeout=60)
            if remaining is not None:
                remaining.extend(p.name for p in containers.iterdir())
            for path in root.glob("waiting-*"):
                status = Path("/proc") / path.name.split("-")[1] / "status"
                if status.exists():
                    state = status.read_text()
                    if not re.search(r"State:\s+Z", state):
                        try:
                            os.kill(int(path.name.split("-")[1]), signal.SIGKILL)
                        except ProcessLookupError:
                            pass
                    self.assertRegex(state, r"State:\s+Z", "interrupted client must be stopped")
            calls = [json.loads(line) for line in (root / "calls").read_text().splitlines()]
            summary = json.loads((output / "summary.json").read_text()) if (output / "summary.json").exists() else {}
            receipts = [json.loads(p.read_text()) for p in output.glob("*/*/*.json")]
            return result, calls, summary, receipts


class LiveExecution(unittest.TestCase):
    @staticmethod
    def cargo_count(runner):
        filename = "live-tests-pg.sh" if runner == "pg" else "live-tests.sh"
        return len(re.findall(r"^(?:exec )?cargo test ",
                              (ROOT / "scripts" / filename).read_text(), re.MULTILINE))

    def test_passing_live_runs_keep_their_output_and_arguments(self):
        for runner in ("mssql", "pg"):
            with self.subTest(runner=runner):
                result, calls, _ = self.named_fixture_script(runner, cargo_statuses={})
                count = self.cargo_count(runner)
                prefix = ("waiting for PostgreSQL...\n" if runner == "pg" else
                          "waiting for SQL Server...\nwaiting for the Express SQL Server...\n")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, prefix + "".join(
                    f"cargo {i} stdout\n" for i in range(1, count + 1)))
                self.assertEqual(result.stderr, "".join(
                    f"cargo {i} stderr\n" for i in range(1, count + 1)))
                cargo = [c for c in calls if c[0] == "cargo"]
                self.assertEqual(len(cargo), count)
                self.assertTrue(all(c[-2:] == ["--exact", "fixture case"] for c in cargo))

    def test_each_cargo_failure_runs_later_commands_and_preserves_the_first_status(self):
        for runner in ("mssql", "pg"):
            baseline, expected, _ = self.named_fixture_script(runner, cargo_statuses={})
            count = self.cargo_count(runner)
            for failures in [{i: 37} for i in range(1, count + 1)] + [{1: 23, 2: 29}]:
                with self.subTest(runner=runner, failures=failures):
                    result, calls, _ = self.named_fixture_script(runner, cargo_statuses=failures)
                    self.assertEqual(result.returncode, next(iter(failures.values())), result.stderr)
                    # Only cargo outcomes differ: commands, argument boundaries,
                    # output, and the interleaved setup/transport steps stay intact.
                    clients = lambda rows: [c for c in rows if c[0] == "cargo"
                                            or c[:2] == ["python3", "scripts/live-transport.py"]]
                    self.assertEqual(clients(calls), clients(expected))
                    self.assertCountEqual(calls, expected)
                    self.assertEqual((result.stdout, result.stderr),
                                     (baseline.stdout, baseline.stderr))

    def test_signal_status_stops_the_runner_even_after_an_ordinary_failure(self):
        for runner in ("mssql", "pg"):
            for status in (128, 130, 137, 143, 255):
                with self.subTest(runner=runner, status=status):
                    result, calls, _ = self.named_fixture_script(
                        runner, cargo_statuses={1: 37, 2: status})
                    self.assertEqual(result.returncode, status, result.stderr)
                    self.assertEqual(sum(c[0] == "cargo" for c in calls), 2)
            for signum in (signal.SIGINT, signal.SIGKILL, signal.SIGTERM):
                with self.subTest(runner=runner, signum=signum):
                    result, calls, _ = self.named_fixture_script(
                        runner, cargo_statuses={1: 37}, cargo_signal=(2, signum))
                    self.assertEqual(result.returncode, 128 + signum, result.stderr)
                    self.assertEqual(sum(c[0] == "cargo" for c in calls), 2)

    def test_sigint_stops_the_runner_when_the_launcher_ignores_it(self):
        for runner in ("mssql", "pg"):
            with self.subTest(runner=runner):
                result, calls, _ = self.named_fixture_script(
                    runner, cargo_statuses={1: 37}, cargo_signal=(2, signal.SIGINT),
                    ignore_sigint=True)
                self.assertEqual(result.returncode, 130, result.stderr)
                self.assertEqual(sum(c[0] == "cargo" for c in calls), 2)

    def test_setup_failure_stops_immediately_before_or_between_cargo_calls(self):
        for runner in ("mssql", "pg"):
            for failing in ("listing", "transport"):
                with self.subTest(runner=runner, failing=failing):
                    result, calls, _ = self.named_fixture_script(
                        runner, failing=failing, cargo_statuses={1: 37})
                    self.assertEqual(result.returncode, 19, result.stderr)
                    cargo = [c for c in calls if c[0] == "cargo"]
                    if failing == "listing":
                        self.assertFalse(cargo)
                        self.assertEqual(calls, [["docker", "ps", "-a", "--format", "{{.Names}}"]])
                    else:
                        self.assertGreater(len(cargo), 0)
                        self.assertLess(len(cargo), self.cargo_count(runner))
                        self.assertEqual(calls[-1], ["python3", "scripts/live-transport.py", runner])

    def test_fixture_names_default_when_unset_or_empty(self):
        for runner in ("mssql", "pg", "resolver"):
            for empty in (False, True):
                with self.subTest(runner=runner, empty=empty):
                    overrides = dict.fromkeys(FIXTURE_NAMES, "") if empty else {}
                    result, calls, _ = self.named_fixture_script(runner, overrides)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(self.started_names(calls), self.fixture_names(runner))

    def test_custom_names_reach_every_fixture_consumer_without_changing_test_commands(self):
        overrides = {key: "lane." + value + ".fixture" for key, value in FIXTURE_NAMES.items()}
        ports = {"PBPS_TEST_PORT": "25330", "PBPS_TEST_EXPRESS_PORT": "25331",
                 "PBPS_TEST_MSSQL_SCRATCH_PORT": "25332", "PBPS_TEST_PG_PORT": "55320",
                 "PBPS_TEST_PG_OLD_PORT": "55321", "PBPS_TEST_PG_SCRATCH_PORT": "55322"}
        for runner in ("mssql", "pg", "resolver"):
            with self.subTest(runner=runner):
                result, calls, environments = self.named_fixture_script(runner, overrides | ports)
                self.assertEqual(result.returncode, 0, result.stderr)
                expected = self.fixture_names(runner, "lane.", ".fixture")
                self.assertEqual(self.started_names(calls), expected)
                self.assertEqual({container_of(c) for c in calls if c[:2] == ["docker", "exec"]},
                                 set(expected))
                checker = [c for c in calls if c[:2] == ["python3", "scripts/check-live-fixture.py"]]
                validators = [c for c in checker if "--cell" in c]
                # Each SQL Server fixture the runner starts is held through
                # its survival window; no other runner does that (#2875).
                held = [c[c.index("--container") + 1] for c in checker if "--survive" in c]
                self.assertEqual(held, expected[:2] if runner == "mssql" else [])
                checked = [c[c.index("--container") + 1] for c in validators]
                self.assertEqual(checked, expected if runner != "mssql" else
                                 [expected[0], expected[1], expected[0], expected[2]])
                for call in validators:
                    name = call[call.index("--container") + 1]
                    key = next(key for key, value in overrides.items() if value == name)
                    port_key = {"PBPS_TEST_MSSQL_NAME": "PBPS_TEST_PORT",
                                "PBPS_TEST_MSSQL_EXPRESS_NAME": "PBPS_TEST_EXPRESS_PORT"}.get(
                                    key, key.removesuffix("_NAME") + "_PORT")
                    self.assertEqual(call[call.index("--port") + 1], ports[port_key])
                if runner == "pg":
                    installs = [container_of(c) for c in calls if c[:2] == ["docker", "exec"]
                                and "partman" in " ".join(c)]
                    self.assertCountEqual(installs, expected[:2])
                    self.assertCountEqual([n for _, n in self.nondurable_steps(calls)], expected)
                    self.assertTrue(environments)
                    for env in environments:
                        self.assertEqual(env["PBPS_TEST_PG_CONTAINER"], expected[0])
                        self.assertEqual(env["PBPS_TEST_PG_OLD_CONTAINER"], expected[1])
                baseline, default_calls, _ = self.named_fixture_script(runner)
                self.assertEqual(baseline.returncode, 0, baseline.stderr)
                clients = lambda commands: [c for c in commands if c[0] == "cargo"
                                           or c[:2] == ["python3", "scripts/live-transport.py"]]
                self.assertEqual(clients(calls), clients(default_calls))
                self.assertTrue(all(c[-2:] == ["--exact", "fixture case"]
                                    for c in calls if c[0] == "cargo"))

    def test_history_extension_copy_uses_only_checked_fixture_names_before_clients(self):
        overrides = {key: "history." + value for key, value in FIXTURE_NAMES.items()}
        result, calls, _ = self.named_fixture_script("pg", overrides)
        self.assertEqual(result.returncode, 0, result.stderr)
        copies = [c for c in calls if c[:2] == ["docker", "cp"]]
        expected = self.fixture_names("pg", "history.")
        self.assertEqual([c[-1].split(":")[0] for c in copies], expected)
        self.assertEqual([c[-1].split(":")[1] for c in copies], [
            "/usr/share/postgresql/18/extension/", "/usr/share/postgresql/16/extension/",
            "/usr/share/postgresql/18/extension/",
        ])
        checked = [i for i, c in enumerate(calls)
                   if c[:2] == ["python3", "scripts/check-live-fixture.py"]]
        copied = [i for i, c in enumerate(calls) if c[:2] == ["docker", "cp"]]
        clients = [i for i, c in enumerate(calls) if c[0] == "cargo"]
        self.assertLess(max(checked), min(copied))
        self.assertLess(max(copied), min(clients))

    def test_history_extension_copy_failure_stops_before_pg_clients(self):
        result, calls, _ = self.named_fixture_script("pg", failing="copy")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("history fixture copy failure", result.stderr)
        self.assertFalse(any(c[0] == "cargo" for c in calls))

    def test_dotted_names_reuse_only_exact_existing_containers(self):
        overrides = {key: "lane." + value + ".fixture" for key, value in FIXTURE_NAMES.items()}
        for runner in ("mssql", "pg", "resolver"):
            expected = self.fixture_names(runner, "lane.", ".fixture")
            for exact in (False, True):
                with self.subTest(runner=runner, exact=exact):
                    # The regex-like neighbour is a valid container name too.
                    existing = expected if exact else [name.replace(".", "X") for name in expected]
                    result, calls, _ = self.named_fixture_script(runner, overrides, existing)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(self.started_names(calls), [] if exact else expected)
                    self.assertFalse(any(c[:2] == ["docker", "rm"] for c in calls))

    def test_mssql_scratch_defaults_to_the_resolved_primary_name(self):
        for runner in ("mssql", "resolver"):
            with self.subTest(runner=runner):
                result, calls, _ = self.named_fixture_script(
                    runner, {"PBPS_TEST_MSSQL_NAME": "lane.primary"})
                self.assertEqual(result.returncode, 0, result.stderr)
                expected = ["lane.primary", "lane.primary-scratch"]
                if runner == "mssql":
                    expected.insert(1, "pbps-test-mssql-express")
                self.assertEqual(self.started_names(calls), expected)

    def test_resolver_inherited_primary_precedes_the_name_override(self):
        result, calls, _ = self.named_fixture_script(
            "resolver", {"NAME": "caller.primary", "PBPS_TEST_MSSQL_NAME": "other.primary",
                         "PBPS_TEST_MSSQL_SCRATCH_NAME": "explicit.scratch"})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.started_names(calls), ["caller.primary", "explicit.scratch"])

    def test_custom_fixture_failures_log_the_selected_name_and_preserve_it(self):
        cases = [("mssql", "PBPS_TEST_MSSQL_EXPRESS_NAME"),
                 ("pg", "PBPS_TEST_PG_NAME"), ("pg", "PBPS_TEST_PG_OLD_NAME"),
                 ("pg", "PBPS_TEST_PG_SCRATCH_NAME"),
                 ("resolver", "PBPS_TEST_MSSQL_NAME"),
                 ("resolver", "PBPS_TEST_MSSQL_SCRATCH_NAME")]
        for runner, key in cases:
            with self.subTest(runner=runner, key=key):
                result, calls, _ = self.named_fixture_script(
                    runner, {key: "lane.failed"}, failing="lane.failed")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(["docker", "logs", "lane.failed"], calls)
                self.assertFalse(any(c[0] == "cargo" or c[:2] == ["docker", "rm"] for c in calls))

    def test_resolver_readiness_failures_do_not_start_a_slow_client_per_retry(self):
        names = {"PBPS_TEST_MSSQL_NAME": "lane.slow.primary",
                 "PBPS_TEST_MSSQL_SCRATCH_NAME": "lane.slow.scratch"}
        for failing in names.values():
            with self.subTest(failing=failing):
                # 180 Python clients at 0.2s each exceed the unchanged 30s
                # budget even on an idle host; shell-built-in mocks do not.
                result, calls, _ = self.named_fixture_script(
                    "resolver", names, existing=names.values(), failing=failing,
                    client_delay=0.2)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(["docker", "logs", failing], calls)
                self.assertEqual(self.builtin_calls.count("docker"), 90)
                self.assertEqual(self.builtin_calls.count("sleep"), 90)
                self.assertEqual(sum(c[:3] == ["docker", "exec", failing]
                                     for c in calls), 90)
                self.assertEqual([c for c in calls if c[0] == "sleep"],
                                 [["sleep", "2"]] * 90)
                self.assertFalse(self.started_names(calls))
                self.assertFalse(any(c[0] == "cargo" or c[:2] == ["docker", "rm"]
                                     for c in calls))

    @staticmethod
    def fixture_names(runner, prefix="", suffix=""):
        keys = list(FIXTURE_NAMES)
        selected = keys[3:] if runner == "pg" else keys[:3]
        if runner == "resolver":
            selected = [keys[0], keys[2]]
        return [prefix + FIXTURE_NAMES[key] + suffix for key in selected]

    @staticmethod
    def started_names(calls):
        return [c[c.index("--name") + 1] for c in calls if c[:2] == ["docker", "run"]]

    def named_fixture_script(self, runner, overrides=None, existing=(), failing="", *,
                             client_delay=0, cargo_statuses=None, cargo_signal=None,
                             ignore_sigint=False):
        # Exercise the real scripts, including the sourced helper. Every Docker,
        # checker, transport and cargo invocation is intercepted before execution.
        with tempfile.TemporaryDirectory(prefix="pbps-fixture-names-") as directory:
            root = Path(directory)
            fake = root / "client"
            fake.write_text(f"#!{sys.executable}\n" + DOCKER_STAND_IN_HELPERS + r'''
import json, os, signal, sys, time
from pathlib import Path
root = Path(os.environ["PBPS_NAMES_CONTROL"])
command = [Path(sys.argv[0]).name, *sys.argv[1:]]
time.sleep(float(os.environ["PBPS_NAMES_CLIENT_DELAY"]))
with (root / "calls").open("ab") as log:
    log.write(os.fsencode("\0".join([str(len(command)), *command, ""])))
if command[0] == "cargo":
    with (root / "environments").open("a") as log:
        log.write(json.dumps({key: os.environ.get(key) for key in
                             ("PBPS_TEST_PG_CONTAINER", "PBPS_TEST_PG_OLD_CONTAINER")}) + "\n")
    number = len((root / "environments").read_text().splitlines())
    if os.environ["PBPS_NAMES_CARGO_OUTPUT"] == "1":
        print(f"cargo {number} stdout")
        print(f"cargo {number} stderr", file=sys.stderr)
    interrupt = json.loads(os.environ["PBPS_NAMES_CARGO_SIGNAL"])
    if interrupt and number == interrupt[0]:
        # Background launchers can pass down SIG_IGN; this child must die
        # from its signal even when the runner inherited an ignored SIGINT.
        signal.signal(signal.SIGINT, signal.SIG_DFL)
        os.kill(os.getpid(), interrupt[1])
    sys.exit(json.loads(os.environ["PBPS_NAMES_CARGO_STATUSES"]).get(str(number), 0))
if command[:2] == ["docker", "ps"]:
    if os.environ["PBPS_NAMES_FAILING"] == "listing":
        print("controlled fixture listing failure", file=sys.stderr)
        sys.exit(19)
    print(os.environ["PBPS_NAMES_EXISTING"])
    if (root / "started").exists():
        print((root / "started").read_text())
elif command[:2] == ["docker", "run"]:
    with (root / "started").open("a") as started:
        started.write(command[command.index("--name") + 1] + "\n")
elif command[:2] == ["docker", "exec"]:
    if container_of(command) == os.environ["PBPS_NAMES_FAILING"]:
        sys.exit(1)
    if "SELECT CONVERT" in command[-1]:
        print("SQL_Latin1_General_CP1_CI_AS")
elif command[:2] == ["docker", "cp"]:
    if os.environ["PBPS_NAMES_FAILING"] == "copy":
        print("controlled history fixture copy failure", file=sys.stderr)
        sys.exit(1)
elif command[:2] == ["docker", "logs"]:
    print("controlled fixture not ready", file=sys.stderr)
elif command[:2] == ["python3", "scripts/live-transport.py"]:
    if os.environ["PBPS_NAMES_FAILING"] == "transport":
        print("controlled transport setup failure", file=sys.stderr)
        sys.exit(19)
elif command[0] not in ("cargo", "python3", "sleep"):
    raise RuntimeError("Unexpected external command: " + repr(command))
''')
            fake.chmod(0o755)
            for client in ("docker", "cargo", "python3", "sleep"):
                (root / client).symlink_to(fake)
            builtins = root / "builtins"
            # A failed wait must exercise every retry, but starting Python for
            # each probe and no-op sleep made that test depend on host load.
            # Counts plus NUL-separated arguments let Bash log the same calls
            # without a serializer process, including empty or multiline args.
            builtins.write_text(r'''
pbps_test_names_record() {
    printf '%s\0' "$#" "$@" >> "$PBPS_NAMES_CONTROL/calls"
    printf '%s\n' "$1" >> "$PBPS_NAMES_CONTROL/builtin-calls"
}
docker() {
    if [[ ${1-} == exec && ${2-} == "$PBPS_NAMES_FAILING" ]]; then
        pbps_test_names_record docker "$@"
        return 1
    fi
    command docker "$@"
}
sleep() {
    pbps_test_names_record sleep "$@"
}
''')
            env = fixture_environment(
                PATH=str(root) + os.pathsep + os.environ["PATH"],
                BASH_ENV=str(builtins), PBPS_NAMES_CLIENT_DELAY=str(client_delay),
                PBPS_NAMES_CONTROL=str(root), PBPS_NAMES_EXISTING="\n".join(existing),
                PBPS_NAMES_FAILING=failing,
                PBPS_NAMES_CARGO_STATUSES=json.dumps(cargo_statuses or {}),
                PBPS_NAMES_CARGO_SIGNAL=json.dumps(cargo_signal),
                PBPS_NAMES_CARGO_OUTPUT="1" if cargo_statuses is not None else "0")
            env.update(overrides or {})
            command = (["bash", "-c", "source scripts/resolver-mssql-fixtures.sh"]
                       if runner == "resolver" else
                       ["bash", "scripts/live-tests" + ("-pg" if runner == "pg" else "") + ".sh",
                        "--exact", "fixture case"])
            if ignore_sigint:
                command = ["bash", "-c", 'trap "" INT; exec "$@"', "ignored-sigint", *command]
            result = subprocess.run(command, cwd=ROOT, env=env, text=True,
                                    capture_output=True, timeout=30)
            fields = iter((root / "calls").read_bytes().split(b"\0")[:-1])
            calls = [[os.fsdecode(next(fields)) for _ in range(int(count))] for count in fields]
            builtin_calls = root / "builtin-calls"
            self.builtin_calls = builtin_calls.read_text().splitlines() if builtin_calls.exists() else []
            environments = root / "environments"
            return result, calls, [json.loads(line) for line in environments.read_text().splitlines()] \
                if environments.exists() else []

    def test_resolver_fixtures_inherit_the_primary_name_and_reuse_exact_matches(self):
        for primary in (None, "pbps2236.fixture"):
            for reuse in (False, True):
                with self.subTest(primary=primary, reuse=reuse):
                    name = primary or "pbps-test-mssql"
                    scratch = name + "-scratch"
                    existing = name if reuse else (
                        name.replace(".", "X") if primary else name + "-unrelated")
                    with tempfile.TemporaryDirectory(prefix="pbps-mssql-names-") as directory:
                        root = Path(directory)
                        fake = root / "client"
                        fake.write_text(f"#!{sys.executable}\n" + r'''
import json, os, sys
from pathlib import Path
root = Path(os.environ["PBPS_FIXTURE_CONTROL"])
command = [Path(sys.argv[0]).name, *sys.argv[1:]]
with (root / "calls").open("a") as log:
    log.write(json.dumps(command) + "\n")
if command[:2] == ["docker", "ps"]:
    print(os.environ["PBPS_FIXTURE_EXISTING"])
elif command[:2] == ["docker", "exec"]:
    if "SELECT CONVERT" in command[-1]:
        print("SQL_Latin1_General_CP1_CI_AS")
elif command[:2] != ["docker", "run"] and command[0] != "python3":
    raise RuntimeError("Unexpected external command: " + repr(command))
''')
                        fake.chmod(0o755)
                        for client in ("docker", "python3"):
                            (root / client).symlink_to(fake)
                        env = fixture_environment(
                                   PATH=str(root) + os.pathsep + os.environ["PATH"],
                                   PBPS_FIXTURE_CONTROL=str(root),
                                   PBPS_FIXTURE_EXISTING=existing)
                        env.pop("NAME", None)
                        if primary:
                            env["NAME"] = primary
                        # No fixtures or live suites run: only the sourced helper's
                        # real control flow reaches the fake external clients.
                        result = subprocess.run(
                            ["bash", "-c", "source scripts/resolver-mssql-fixtures.sh"],
                            cwd=ROOT, env=env, text=True, capture_output=True, timeout=10)
                        self.assertEqual(result.returncode, 0, result.stderr)
                        calls = [json.loads(line) for line in
                                 (root / "calls").read_text().splitlines()]
                        starts = [c[c.index("--name") + 1] for c in calls
                                  if c[:2] == ["docker", "run"]]
                        expected = [scratch] if reuse else [name, scratch]
                        self.assertEqual(starts, expected)
                        self.assertEqual({container_of(c) for c in calls if c[:2] == ["docker", "exec"]},
                                         {name, scratch})
                        validators = [c[c.index("--container") + 1] for c in calls
                                      if c[0] == "python3"]
                        self.assertEqual(validators, [name, scratch])

    def test_custom_collation_must_finish_before_clients_start(self):
        for runner in ('compatibility', 'local', 'ci'):
            with self.subTest(runner=runner):
                result, calls = self.collation_script(runner, 'initializing')
                self.assertEqual(result.returncode, 0, result.stderr)
                probes = [c for c in calls if c[:2] == ['docker', 'exec']
                          and 'express' in c[2]]
                self.assertEqual(len(probes), 3)
                self.assertTrue(any(c[0] == 'cargo' for c in calls))

    def test_missing_custom_collation_stops_before_clients_and_preserves_fixture(self):
        for runner, limit in (('compatibility', 90), ('local', 60), ('ci', 60)):
            with self.subTest(runner=runner):
                result, calls = self.collation_script(runner, 'never-ready')
                self.assertNotEqual(result.returncode, 0)
                probes = [c for c in calls if c[:2] == ['docker', 'exec']
                          and 'express' in c[2]]
                self.assertEqual(len(probes), limit)
                self.assertFalse(any(c[0] == 'cargo' for c in calls))
                self.assertTrue(any(c[:2] == ['docker', 'logs'] for c in calls))
                self.assertFalse(any(c[:2] == ['docker', 'rm'] for c in calls))

    def collation_script(self, runner, mode):
        # Execute each real shell path. The native measurement records a
        # successful login before the requested collation becomes visible.
        with tempfile.TemporaryDirectory(prefix='pbps-collation-admission-') as directory:
            root = Path(directory)
            fake = root / 'client'
            fake.write_text(f'#!{sys.executable}\n' + DOCKER_STAND_IN_HELPERS + r'''
import json, os, subprocess, sys
from pathlib import Path
root = Path(os.environ['PBPS_COLLATION_CONTROL'])
command = [Path(sys.argv[0]).name, *sys.argv[1:]]
with (root / 'calls').open('a') as log:
    log.write(json.dumps(command) + '\n')
if command[:2] == ['docker', 'ps']:
    pass
elif command[:2] == ['docker', 'run']:
    print('owned-fixture')
elif command[:2] == ['docker', 'exec']:
    if 'express' not in container_of(command):
        if "SERVERPROPERTY('Collation')" in command[command.index('-Q') + 1]:
            print('SQL_Latin1_General_CP1_CI_AS')
        sys.exit(0)
    count = bump(root / 'probes')
    query = command[command.index('-Q') + 1]
    guarded = ('-b' in command and "SERVERPROPERTY('Collation')" in query
               and 'Latin1_General_100_CS_AS' in query and 'THROW' in query)
    # The old SELECT 1 succeeds immediately, despite the wrong identity.
    sys.exit(1 if guarded and (count < 3 or os.environ['PBPS_COLLATION_MODE'] == 'never-ready') else 0)
elif command[:2] == ['docker', 'inspect']:
    # The readiness polls ask whether the fixture is still running.
    print('true')
elif command[:2] == ['docker', 'logs']:
    print('controlled collation change pending', file=sys.stderr)
elif command[:3] == ['python3', 'scripts/check-live-fixture.py', '--survive']:
    # The survival window of a fixture that stays up.
    pass
elif command[:2] == ['python3', '-c']:
    sys.exit(subprocess.run([sys.executable, *command[1:]]).returncode)
elif command[0] in ('cargo', 'python3'):
    if os.environ['PBPS_COLLATION_MODE'] == 'never-ready' or int((root / 'probes').read_text()) < 3:
        sys.exit('client reached the pre-collation server')
elif command[0] != 'sleep':
    raise RuntimeError('Unexpected external command: ' + repr(command))
''')
            fake.chmod(0o755)
            for name in ('docker', 'cargo', 'python3', 'sleep'):
                (root / name).symlink_to(fake)
            env = fixture_environment(PATH=str(root) + os.pathsep + os.environ['PATH'],
                       PBPS_COLLATION_CONTROL=str(root), PBPS_COLLATION_MODE=mode,
                       IMAGE='owned-image')
            if runner == 'ci':
                workflow = (ROOT / '.github/workflows/ci.yml').read_text()
                block = workflow.split('      - name: start the two SQL Servers, one after the other\n', 1)[1]
                block = block.split('        run: |\n', 1)[1].split('      # A name filter', 1)[0]
                command = ['bash', '-e', '-c', textwrap.dedent(block) + '\ncargo test\n']
            elif runner == 'local':
                command = ['bash', 'scripts/live-tests.sh']
            else:
                command = ['bash', 'scripts/compatibility-tests.sh', 'mssql2025-express']
            result = subprocess.run(command, cwd=ROOT, env=env, capture_output=True,
                                    text=True, timeout=30)
            calls = [json.loads(line) for line in (root / 'calls').read_text().splitlines()]
            return result, calls

    def test_postgresql_binary_invocations_exclude_sql_server_cases_and_keep_postgresql(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        result, calls = self.local_pg_script("initializing")
        self.assertEqual(result.returncode, 0, result.stderr)
        key = ("pbps-cli", "bin", "pbps")
        cases = (
            ("engine::mssql_live_tests::module_only_callers_use_catalog_collation_and_reversed_order_is_refused", False),
            ("deploy::tests::a_probe_is_answered_under_the_settings_the_statement_will_run_under", True),
        )
        for runner, commands in (("CI", job_commands(workflow, "live-pg")), ("local", calls)):
            selections = [inventory.cargo_selection(command) for command in commands]
            for name, expected in cases:
                with self.subTest(runner=runner, case=name):
                    self.assertEqual(any(inventory.selects(selection, key, name)
                                         for selection in selections), expected)

    def test_ci_history_fixture_copy_reaches_each_pinned_service(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        step = workflow.split("      - name: Install catalog-history extension fixtures\n", 1)[1].split("      - run:", 1)[0]
        # Not filtered by suite: `capture` and the `flow-*` shares install
        # these packages too, as the local script does for every run.
        self.assertNotIn("if:", step)
        for service in ("job.services.postgres.id", "job.services['postgres-old'].id",
                        "job.services['postgres-scratch'].id"):
            self.assertIn(service, step)
        command = textwrap.dedent(step.split("        run: |\n", 1)[1])
        with tempfile.TemporaryDirectory(prefix="pbps-history-ci-") as directory:
            root = Path(directory)
            fake = root / "docker"
            fake.write_text(f"#!{sys.executable}\n" +
                            "import json,os,sys\n" +
                            "from pathlib import Path\n" +
                            "with Path(os.environ['PBPS_HISTORY_CALLS']).open('a') as f:\n" +
                            " f.write(json.dumps(sys.argv[1:])+'\\n')\n")
            fake.chmod(0o755)
            env = fixture_environment(PATH=str(root) + os.pathsep + os.environ["PATH"],
                                      PBPS_HISTORY_CALLS=str(root / "calls"),
                                      PG_FIXTURE_18="owned18", PG_FIXTURE_16="owned16",
                                      PG_FIXTURE_SCRATCH="owned-scratch")
            result = subprocess.run(["bash", "-ec", command], cwd=ROOT, env=env,
                                    capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stderr)
            calls = [json.loads(line) for line in (root / "calls").read_text().splitlines()]
            self.assertEqual(calls, [["cp", "scripts/fixtures/pg-history695/.",
                                      f"{name}:/usr/share/postgresql/{major}/extension/"]
                                     for name, major in (("owned18", 18), ("owned16", 16),
                                                         ("owned-scratch", 18))])

    def test_driver_error_regressions_run_in_their_engine_jobs(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        for job, target in (("live", "live_mssql"), ("live-pg", "live_pg")):
            with self.subTest(job=job):
                command = ["cargo", "test", "-p", "pbps-db", "--test", target,
                           "--", "--ignored"]
                self.assertIn(command, job_commands(workflow, job))

    def test_a_comment_or_another_job_does_not_run_the_missing_target(self):
        command = "cargo test -p pbps-db --test live_pg -- --ignored"
        workflow = ("jobs:\n  live-pg:\n      # - run: " + command +
                    "\n  live:\n      - run: " + command + "\n")
        self.assertNotIn(shlex.split(command), job_commands(workflow, "live-pg"))
        self.assertEqual(job_commands(workflow, "absent"), [])

    def test_ci_postgresql_health_checks_refuse_the_initialization_server(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        commands = [shlex.split(value) for value in
                    re.findall(r'--health-cmd "(pg_isready[^"\n]+)"', workflow)]
        # The target, pre-17 server, resolver scratch and independent viewer fixture.
        self.assertEqual(len(commands), 4)
        for command in commands:
            with self.subTest(command=command):
                # Socket readiness is true while docker-entrypoint.sh is
                # initializing; the measured temporary server has no TCP.
                accepts_temporary = "-h" not in command or command[command.index("-h") + 1].startswith("/")
                self.assertFalse(accepts_temporary)
                self.assertEqual(command[command.index("-h") + 1], "127.0.0.1")

    def test_local_postgresql_deadlines_stop_before_any_client_suite(self):
        for mode, failing in (("deadline-new", "pbps-test-pg"),
                              ("deadline-old", "pbps-test-pg16"),
                              ("deadline-scratch", "pbps-test-pg-scratch")):
            with self.subTest(mode=mode):
                result, calls = self.local_pg_script(mode)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(failing + " did not become TCP-ready", result.stderr)
                self.assertFalse(any(c[0] in ("cargo", "python3") for c in calls))
                probes = [c for c in calls if c[:3] == ["docker", "exec", failing]]
                self.assertEqual(len(probes), 60)
                self.assertIn(["docker", "logs", failing], calls)
                self.assertFalse(any(c[:2] == ["docker", "rm"] for c in calls))

    def test_local_postgresql_clients_wait_for_both_final_tcp_servers(self):
        result, calls = self.local_pg_script("initializing")
        self.assertEqual(result.returncode, 0, result.stderr)
        first_client = next(i for i, c in enumerate(calls) if c[0] == "cargo")
        for name in ("pbps-test-pg", "pbps-test-pg16", "pbps-test-pg-scratch"):
            probes = [c for c in calls[:first_client]
                      if c[:4] == ["docker", "exec", name, "pg_isready"]]
            self.assertEqual(len(probes), 3)
        # pg_partman (#1533) goes onto the two servers the flow cases use,
        # once each is ready and before any client runs; never the scratch.
        last_probe = max(i for i, c in enumerate(calls) if c[3:4] == ["pg_isready"])
        installs = [(i, container_of(c)) for i, c in enumerate(calls)
                    if c[:2] == ["docker", "exec"] and "partman" in " ".join(c)]
        # In either order: the two run at once.
        self.assertCountEqual([name for _, name in installs], ["pbps-test-pg", "pbps-test-pg16"])
        self.assertTrue(all(last_probe < i < first_client for i, _ in installs), installs)
        # Each goes through the shared script, never `apt-get install`, which
        # would upgrade the server already running in the fixture (#2835).
        for i, name in installs:
            self.assertEqual(calls[i][:6], ["docker", "exec", "-i", name, "sh", "-s"], calls[i])
            self.assertNotIn("apt-get", " ".join(calls[i]))
        # Every fixture server, the supplied scratch included, is made
        # non-durable before any test runs, and only after its pinned identity
        # was checked: the setting persists in whatever container it reaches (#2864).
        nondurable = self.nondurable_steps(calls)
        self.assertCountEqual([name for _, name in nondurable],
                              ["pbps-test-pg", "pbps-test-pg16", "pbps-test-pg-scratch"])
        last_check = max(i for i, c in enumerate(calls)
                         if c[:2] == ["python3", "scripts/check-live-fixture.py"])
        self.assertTrue(all(last_check < i < first_client for i, _ in nondurable), nondurable)
        self.assertEqual([c for c in calls if c[0] in ("cargo", "python3")], [
            ["python3", "scripts/check-live-fixture.py", "--cell", "pg18", "--container", "pbps-test-pg", "--port", "54320"],
            ["python3", "scripts/check-live-fixture.py", "--cell", "pg16", "--container", "pbps-test-pg16", "--port", "54321"],
            ["python3", "scripts/check-live-fixture.py", "--cell", "pg18", "--container", "pbps-test-pg-scratch", "--port", "54322"],
            ["cargo", "test", "-p", "pbps-pg", "--test", "live", "--", "--ignored"],
            ["cargo", "test", "-p", "pbps-pg", "--test", "type_slots", "--", "--ignored"],
            ["cargo", "test", "--profile", "live-test", "-p", "pbps-pg", "--lib", "--", "--ignored", "--test-threads=1"],
            ["cargo", "test", "-p", "pbps-db", "--test", "live_pg", "--", "--ignored"],
            ["python3", "scripts/live-transport.py", "pg"],
            ["cargo", "test", "-p", "pbps-cli", "--bin", "pbps", "--", "--ignored", "--test-threads=1", "--skip", "engine::mssql_live_tests",
             "--skip", "plan_test::session::mssql_tests", "--skip", "test_scratch::tests::live_mssql"],
            ["cargo", "test", "--profile", "live-test", "-p", "pbps-cli", "--lib", "--", "--ignored", "--test-threads=1", "resolver::server::scratch::live_tests"],
            ["cargo", "test", "-p", "pbps-cli", "--test", "flow_pg", "--", "--ignored", "--test-threads=1"],
        ])

    def test_every_cli_run_that_starts_a_docker_scratch_gets_the_scratch_images(self):
        # `flow_pg` starts real runs whose Docker scratch needs the image, as
        # the resolver's own tests do; the sharded driver runs this script.
        script = (ROOT / "scripts" / "live-tests-pg.sh").read_text()
        images = [re.search(rf"^{name}=(\S+)", script, re.MULTILINE)[1]
                  for name in ("IMAGE", "OLD_IMAGE")]
        result, _ = self.local_pg_script("initializing")
        self.assertEqual(result.returncode, 0, result.stderr)
        runs = [(command, scratch, old) for command, scratch, old in self.cargo_images
                if "pbps-cli" in command and "--bin" not in command]
        self.assertEqual(
            [("flow_pg" if "flow_pg" in command else "lib") for command, _, _ in runs],
            ["lib", "flow_pg"])
        for command, scratch, old in runs:
            with self.subTest(command=command):
                self.assertEqual([scratch, old], images)

    def test_wrong_fixture_identity_stops_before_test_writes(self):
        result, calls = self.local_pg_script("wrong-identity")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(any(c[0] == "cargo" for c in calls))
        self.assertFalse(any(c[:2] == ["docker", "rm"] for c in calls))

    @staticmethod
    def nondurable_steps(calls):
        """The `docker exec -i <name> sh -s` calls with no arguments: the runner
        pipes scripts/live-pg-nondurable.sh into them (the pg_partman installs
        pass the package too)."""
        return [(i, container_of(c)) for i, c in enumerate(calls)
                if len(c) == 6 and c[:3] == ["docker", "exec", "-i"] and c[4:] == ["sh", "-s"]]

    def test_a_fixture_that_stays_durable_stops_the_run_before_any_client(self):
        for failing in ("pbps-test-pg", "pbps-test-pg16", "pbps-test-pg-scratch"):
            with self.subTest(failing=failing):
                result, calls = self.local_pg_script("nondurable-failed-" + failing)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("settings did not take effect", result.stderr)
                self.assertFalse(any(c[0] == "cargo" for c in calls))
                self.assertFalse(any(c[:2] == ["docker", "rm"] for c in calls))

    def test_a_container_that_is_not_the_pinned_fixture_keeps_its_durability(self):
        # Negative: a container that only has a fixture's name is rejected by
        # the identity check, and nothing was changed in it before that.
        result, calls = self.local_pg_script("wrong-identity")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.nondurable_steps(calls), [])

    def test_the_runner_pipes_the_checked_in_script_and_nothing_else(self):
        text = (ROOT / "scripts" / "live-tests-pg.sh").read_text()
        self.assertIn('docker exec -i "$name" sh -s < scripts/live-pg-nondurable.sh', text)
        # The product's own scratch containers are shipped behaviour (#2864):
        # no server argument may reach a `docker run` of this runner.
        self.assertNotRegex(text, r"-c\s+(fsync|synchronous_commit|full_page_writes)")

    def local_pg_script(self, mode):
        # Run the real shell control flow. Only external clients are replaced;
        # no database is started and the production loop limit is retained.
        with tempfile.TemporaryDirectory(prefix="pbps-pg-admission-") as directory:
            root = Path(directory)
            fake = root / "client"
            fake.write_text(f"#!{sys.executable}\n" + DOCKER_STAND_IN_HELPERS + r'''
import json, os, sys
from pathlib import Path
root = Path(os.environ["PBPS_ADMISSION_CONTROL"])
command = [Path(sys.argv[0]).name, *sys.argv[1:]]
with (root / "calls").open("a") as log:
    log.write(json.dumps(command) + "\n")
if command[0] == "cargo":
    with (root / "images").open("a") as log:
        log.write(json.dumps([command, os.environ.get("PBPS_TEST_PG_SCRATCH_IMAGE"),
                              os.environ.get("PBPS_TEST_PG_OLD_SCRATCH_IMAGE")]) + "\n")
if command[:2] == ["docker", "ps"]:
    print("pbps-test-pg\npbps-test-pg16\npbps-test-pg-scratch")
elif command[:2] == ["docker", "exec"]:
    name = container_of(command)
    count = bump(root / name)
    mode = os.environ["PBPS_ADMISSION_MODE"]
    if command[2:3] == ["-i"] and command[4:] == ["sh", "-s"] and mode == "nondurable-failed-" + name:
        print("live-pg-nondurable: settings did not take effect: fsync=on", file=sys.stderr)
        sys.exit(1)
    tcp = "-h" in command and command[command.index("-h") + 1] == "127.0.0.1"
    deadline = (mode == "deadline-new" and name == "pbps-test-pg" or
                mode == "deadline-old" and name == "pbps-test-pg16" or
                mode == "deadline-scratch" and name == "pbps-test-pg-scratch")
    sys.exit(2 if tcp and (deadline or mode == "initializing" and count <= 2) else 0)
elif command[:2] == ["docker", "cp"]:
    pass
elif command[:2] == ["docker", "logs"]:
    print("controlled server still initializing", file=sys.stderr)
elif command[:2] == ["python3", "scripts/check-live-fixture.py"]:
    sys.exit(1 if os.environ["PBPS_ADMISSION_MODE"] == "wrong-identity" else 0)
elif command[0] not in ("cargo", "python3", "sleep"):
    raise RuntimeError("Unexpected external command: " + repr(command))
''')
            fake.chmod(0o755)
            for name in ("docker", "cargo", "python3", "sleep"):
                (root / name).symlink_to(fake)
            env = fixture_environment(PATH=str(root) + os.pathsep + os.environ["PATH"],
                       PBPS_ADMISSION_CONTROL=str(root), PBPS_ADMISSION_MODE=mode)
            result = subprocess.run(["bash", "scripts/live-tests-pg.sh"], cwd=ROOT,
                                    env=env, text=True, capture_output=True, timeout=30)
            calls = [json.loads(line) for line in (root / "calls").read_text().splitlines()]
            # What the stand-in counted, by the file it used: one per container.
            self.admission_counters = {
                path.name: int(path.read_text()) for path in root.iterdir()
                if path.is_file() and not path.is_symlink() and path.read_text().isdigit()}
            images = root / "images"
            self.cargo_images = [json.loads(line) for line in images.read_text().splitlines()] \
                if images.exists() else []
            return result, calls

    def test_the_postgresql_stand_in_counts_each_container_in_its_own_file(self):
        # The two pg_partman installs are `docker exec -i <name>`; counted by
        # position they shared one file named "-i".
        result, _ = self.local_pg_script("initializing")
        self.assertEqual(result.returncode, 0, result.stderr)
        counters = self.admission_counters
        self.assertEqual(set(counters), {"pbps-test-pg", "pbps-test-pg16", "pbps-test-pg-scratch"})
        # The first two TCP probes of each are still refused, then admitted.
        self.assertTrue(all(count >= 3 for count in counters.values()), counters)


class DockerStandIn(unittest.TestCase):
    """The `docker exec` stand-ins read their container and count calls soundly (#2847)."""

    def test_the_container_is_the_first_argument_that_is_not_an_option(self):
        for command, name in (
                (["docker", "exec", "c1", "pg_isready"], "c1"),
                (["docker", "exec", "-i", "c1", "sh", "-s", "--", "pkg"], "c1"),
                (["docker", "exec", "-i", "-u", "root", "c1", "id"], "c1"),
                (["docker", "exec", "--env", "A=1", "-w", "/tmp", "c1", "env"], "c1")):
            with self.subTest(command=command):
                self.assertEqual(container_of(command), name)

    def test_a_docker_exec_without_a_container_is_an_error_and_not_an_option(self):
        for command in (["docker", "exec"], ["docker", "exec", "-i"],
                        ["docker", "exec", "-u", "root"]):
            with self.subTest(command=command):
                with self.assertRaises(ValueError):
                    container_of(command)

    def test_a_counter_counts_calls_in_order(self):
        with tempfile.TemporaryDirectory(prefix="pbps-counter-") as directory:
            path = Path(directory) / "c1"
            self.assertEqual([_helpers["bump"](path) for _ in range(4)], [1, 2, 3, 4])
            self.assertEqual(path.read_text(), "4")

    def test_a_counter_never_shows_a_reader_a_half_written_file(self):
        # Many stand-ins start together, as the two parallel pg_partman installs
        # do; with a truncating `write_text` one of them reads an empty file
        # and dies on int(""). Every call must get its own count.
        script = DOCKER_STAND_IN_HELPERS + (
            "import sys\nfrom pathlib import Path\nprint(bump(Path(sys.argv[1])))\n")
        with tempfile.TemporaryDirectory(prefix="pbps-counter-") as directory:
            path = Path(directory) / "c1"
            runs = 24
            start = time.monotonic() + 1.0
            code = f"import time; time.sleep(max(0, {start} - time.monotonic()))\n" + script
            procs = [subprocess.Popen([sys.executable, "-c", code, str(path)],
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                     for _ in range(runs)]
            results = [(p.communicate(), p.returncode) for p in procs]
            self.assertEqual([r for _, r in results], [0] * runs, results)
            counts = sorted(int(out.strip()) for (out, _), _ in results)
            self.assertEqual(counts, list(range(1, runs + 1)))


class PartmanInstall(unittest.TestCase):
    """scripts/install-pg-partman.sh must never move the running server (#2835)."""

    def run_script(self, *, installed=False, server_after="18.6-1"):
        # The package tools are replaced by logging stubs; the real shell
        # control flow of the script is what runs.
        package = "postgresql-18-partman"
        with tempfile.TemporaryDirectory(prefix="pbps-partman-") as directory:
            root = Path(directory)
            bin_dir = root / "bin"
            bin_dir.mkdir()
            work = root / "work"
            work.mkdir()
            stub = textwrap.dedent("""\
                #!/bin/sh
                echo "$(basename "$0") $*" >> "$PARTMAN_LOG"
                case "$(basename "$0") $1" in
                  "dpkg -s") [ -n "$PARTMAN_INSTALLED" ] || exit 1 ;;
                  "dpkg-query -W")
                    if [ -e "$PARTMAN_DIR/unpacked" ]; then echo "$2 $PARTMAN_AFTER"
                    else echo "$2 18.6-1"; fi ;;
                  "dpkg --force-depends") touch "$PARTMAN_DIR/unpacked" ;;
                  "apt-get download") touch "$3_1.0_amd64.deb" ;;
                esac
                exit 0
                """)
            for name in ("dpkg", "dpkg-query", "apt-get"):
                (bin_dir / name).write_text(stub)
                (bin_dir / name).chmod(0o755)
            env = os.environ | {
                "PATH": f"{bin_dir}:{os.environ['PATH']}",
                "TMPDIR": str(work),
                "PARTMAN_LOG": str(root / "log"),
                "PARTMAN_DIR": str(root),
                "PARTMAN_AFTER": server_after,
                "PARTMAN_INSTALLED": "1" if installed else "",
            }
            result = subprocess.run(["sh", str(ROOT / "scripts/install-pg-partman.sh"), package],
                                    env=env, text=True, capture_output=True)
            log = (root / "log").read_text().splitlines() if (root / "log").exists() else []
            return result, log

    def test_unpacks_the_downloaded_package_without_apt_resolving_dependencies(self):
        result, log = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("apt-get download -qq postgresql-18-partman", log)
        self.assertFalse(any(c.startswith("apt-get") and " install" in c for c in log), log)
        self.assertIn("dpkg --force-depends -i postgresql-18-partman_1.0_amd64.deb", log)

    def test_fails_when_the_server_package_version_moved(self):
        result, _ = self.run_script(server_after="18.7-1")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("changed the server package", result.stderr)

    def test_does_nothing_when_the_package_is_already_installed(self):
        result, log = self.run_script(installed=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([c for c in log if not c.startswith("dpkg -s")], [])


class NondurableFixtures(unittest.TestCase):
    """scripts/live-pg-nondurable.sh turns the settings off and proves it (#2864)."""

    SETTINGS = ("fsync", "synchronous_commit", "full_page_writes")

    def run_script(self, **env):
        # `psql` and `sleep` are replaced by stubs; the script's own shell
        # control flow is what runs. A stub `psql` answers the read-back from
        # VALUE_<setting> (`__fail__` exits non-zero, `__empty__` prints
        # nothing) and reports `on` for the first ON_READS_<setting> reads.
        with tempfile.TemporaryDirectory(prefix="pbps-nondurable-") as directory:
            root = Path(directory)
            bin_dir = root / "bin"
            bin_dir.mkdir()
            (bin_dir / "psql").write_text(textwrap.dedent("""\
                #!/bin/sh
                echo "$*" >> "$STUB_DIR/log"
                for sql; do :; done
                case "$sql" in
                  "ALTER SYSTEM"*) [ -z "$FAIL_ALTER" ] || exit 1 ;;
                  "SELECT pg_reload_conf"*) echo t ;;
                  "SELECT setting FROM pg_settings"*)
                    name=${sql##*name = \\'}; name=${name%\\'}
                    n=$(cat "$STUB_DIR/reads.$name" 2>/dev/null || echo 0); n=$((n + 1))
                    echo "$n" > "$STUB_DIR/reads.$name"
                    eval "value=\\${VALUE_$name:-off}; on_reads=\\${ON_READS_$name:-0}"
                    if [ "$n" -le "$on_reads" ]; then echo on
                    elif [ "$value" = __fail__ ]; then exit 2
                    elif [ "$value" != __empty__ ]; then echo "$value"; fi ;;
                  *) echo "unexpected statement: $sql" >&2; exit 3 ;;
                esac
                """))
            (bin_dir / "sleep").write_text("#!/bin/sh\necho sleep >> \"$STUB_DIR/log\"\n")
            for stub in bin_dir.iterdir():
                stub.chmod(0o755)
            environment = os.environ | {
                "PATH": f"{bin_dir}:{os.environ['PATH']}", "STUB_DIR": str(root),
                "FAIL_ALTER": "", "PBPS_FIXTURE_SETTLE_TRIES": "3"} | env
            result = subprocess.run(["sh", str(ROOT / "scripts/live-pg-nondurable.sh")],
                                    env=environment, text=True, capture_output=True, timeout=30)
            log = (root / "log").read_text().splitlines() if (root / "log").exists() else []
            return result, log

    def test_turns_each_setting_off_in_its_own_statement_then_reloads_then_reads_back(self):
        result, log = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        alters = [line for line in log if "ALTER SYSTEM" in line]
        self.assertEqual([line.rsplit(" ", 3)[-3:] for line in alters],
                         [[name, "=", "off"] for name in self.SETTINGS])
        # `ALTER SYSTEM` cannot run in a transaction block: no statement may
        # carry a second statement or open one.
        self.assertFalse(any(";" in line or "BEGIN" in line for line in log), log)
        self.assertEqual([i for i, line in enumerate(log) if "ALTER SYSTEM" in line], [0, 1, 2])
        self.assertIn("pg_reload_conf", log[3])
        reads = [line for line in log[4:] if "FROM pg_settings" in line]
        self.assertEqual(len(reads), 3)
        for name in self.SETTINGS:
            self.assertTrue(any(f"name = '{name}'" in line for line in reads), name)
        # A failed statement must fail the call rather than print an error.
        self.assertTrue(all("ON_ERROR_STOP=1" in line for line in log), log)

    def test_waits_out_an_asynchronous_reload(self):
        result, log = self.run_script(ON_READS_fsync="2")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(log.count("sleep"), 2)

    def test_fails_naming_each_setting_that_stays_on(self):
        for name in self.SETTINGS:
            with self.subTest(name=name):
                result, log = self.run_script(**{f"VALUE_{name}": "on"})
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(f"{name}=on", result.stderr)
                others = [other for other in self.SETTINGS if other != name]
                self.assertFalse(any(f"{other}=" in result.stderr for other in others), result.stderr)
                # It gave the reload every attempt before it gave up.
                self.assertEqual(log.count("sleep"), 2)

    def test_an_unreadable_or_empty_answer_is_a_failure_not_off(self):
        for answer in ("__fail__", "__empty__"):
            with self.subTest(answer=answer):
                result, _ = self.run_script(VALUE_full_page_writes=answer)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("full_page_writes=unreadable", result.stderr)

    def test_a_statement_the_server_refuses_stops_before_the_reload(self):
        result, log = self.run_script(FAIL_ALTER="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(any("pg_reload_conf" in line or "FROM pg_settings" in line for line in log), log)


SQL_SERVER_STAND_IN = r"""
import json, os, sys
from pathlib import Path
root = Path(os.environ["PBPS_SQL_CONTROL"])
matrix = json.loads(Path(os.environ["PBPS_SQL_MATRIX"]).read_text())["mssql2025"]
args = sys.argv[1:]
with (root / "calls").open("a") as log:
    log.write(json.dumps(["docker", *args]) + "\n")
state_path = root / "state.json"
state = json.loads(state_path.read_text()) if state_path.exists() else {"runs": [], "queries": {}, "gone": []}
plan = json.loads(os.environ["PBPS_SQL_PLAN"])


def save():
    state_path.write_text(json.dumps(state))


def outcome(name):
    # The primary's n-th start follows the plan; every other container stays up.
    if name != os.environ["PBPS_SQL_PRIMARY"]:
        return "stay"
    return plan[min(state["runs"].count(name) - 1, len(plan) - 1)]


def running(name, count):
    kind = outcome(name)
    if kind in ("early", "exit") or name in state["gone"]:
        return False
    if kind == "crash":
        n = state["queries"].get(name, 0)
        if count:
            state["queries"][name] = n + 1
        return n < 2
    return True


if args[:2] == ["ps", "-a"]:
    print("\n".join(os.environ["PBPS_SQL_EXISTING"].split() + [n for n in dict.fromkeys(state["runs"]) if n not in state["gone"]]))
elif args[0] == "run":
    name = args[args.index("--name") + 1]
    port = next(a for a in args if a.endswith(":1433")).split(":")[-2]
    state["runs"].append(name)
    state.setdefault("ports", {})[name] = port
    if name in state["gone"]:
        state["gone"].remove(name)
    state["queries"][name] = 0
    print("id-" + name)
elif args[0] == "rm":
    name = args[-1]
    state["gone"].append(name)
elif args[0] == "exec":
    name = next(a for a in args[1:] if not a.startswith("-"))
    query = args[args.index("-Q") + 1]
    if outcome(name) in ("early", "exit"):
        sys.exit(1)
    if "ProductVersion" in query:
        print("|".join([matrix["version"], matrix["edition"], str(matrix["engine_edition"]), matrix["collation"]]))
    elif "SERVERPROPERTY('Collation')" in query:
        print(matrix["collation"])
elif "inspect" in args[:2] and "--format" in args:
    name = args[-1]
    print("true" if running(name, True) else "false")
elif args[:2] == ["container", "inspect"]:
    name = args[2]
    print(json.dumps([{"Id": "id-" + name, "State": {"Running": running(name, False)}, "Image": "sha256:pinned",
                       "NetworkSettings": {"Ports": {"1433/tcp": [
                           {"HostIp": "0.0.0.0", "HostPort": state.get("ports", {}).get(name, "14330")}]}}}]))
elif args[:2] == ["image", "inspect"]:
    print(json.dumps([{"Id": "sha256:pinned", "Os": "linux", "Architecture": "amd64"}]))
elif args[0] == "logs":
    name = args[-1]
    kind = outcome(name)
    if kind in ("crash", "early"):
        print("This program has encountered a fatal error and cannot continue.")
        print("Dump already generated: /var/opt/mssql/log/core.sqlservr.11_15_2026_0_44_48.8")
    elif kind == "exit":
        print("Login failed for user 'sa'.")
    else:
        print("SQL Server is now ready for client connections.")
else:
    raise SystemExit("unexpected docker command: " + repr(args))
save()
"""


class SqlServerStartRetry(unittest.TestCase):
    """The SQL Server fixtures `live-tests.sh` starts survive a start-up crash (#2875).

    A stand-in `docker` plays the engine: `crash` stays up through the first
    two polls of the survival window and then exits with a `core.sqlservr`
    dump in its log, `early` exits before it ever answers, `exit` stops with an
    ordinary login failure and `stay` never stops. The real `live-tests.sh`,
    helper and `check-live-fixture.py` run against it; only Docker and Cargo
    are not real.
    """

    PRIMARY = "pbps-test-mssql"

    def run_runner(self, plan, existing=()):
        with tempfile.TemporaryDirectory(prefix="pbps-sql-retry-") as directory:
            root = Path(directory)
            fake = root / "docker"
            fake.write_text(f"#!{sys.executable}\n" + SQL_SERVER_STAND_IN)
            fake.chmod(0o755)
            cargo = root / "cargo"
            cargo.write_text(f"#!{sys.executable}\nimport json,os,sys\n"
                             "from pathlib import Path\n"
                             "with (Path(os.environ['PBPS_SQL_CONTROL']) / 'cargo-calls').open('a') as f:\n"
                             "    f.write(json.dumps(sys.argv[1:]) + '\\n')\n")
            cargo.chmod(0o755)
            env = fixture_environment(
                PATH=str(root) + os.pathsep + os.environ["PATH"],
                PBPS_SQL_CONTROL=str(root), PBPS_SQL_PLAN=json.dumps(plan),
                PBPS_SQL_PRIMARY=self.PRIMARY, PBPS_SQL_EXISTING=" ".join(existing),
                PBPS_SQL_MATRIX=str(ROOT / "scripts/compatibility-matrix.json"),
                # Shard 1 of 2 starts only the primary fixture; the survival
                # window is short so that the whole matrix of cases stays fast.
                PBPS_LIVE_SHARD="1/2", PBPS_LIVE_ACTIVE="1",
                PBPS_TEST_MSSQL_SURVIVAL_SECONDS="4")
            started = time.monotonic()
            result = subprocess.run(["bash", "scripts/live-tests.sh"], cwd=ROOT, env=env,
                                    capture_output=True, text=True, timeout=60)
            elapsed = time.monotonic() - started
            calls = [json.loads(line) for line in (root / "calls").read_text().splitlines()]
            clients = ((root / "cargo-calls").read_text().splitlines()
                       if (root / "cargo-calls").exists() else [])
            return result, calls, clients, elapsed

    def starts(self, calls):
        return [c[c.index("--name") + 1] for c in calls if c[:2] == ["docker", "run"]]

    def removals(self, calls):
        return [c for c in calls if c[:2] == ["docker", "rm"]]

    def test_a_crash_after_ready_is_reported_removed_and_started_again(self):
        result, calls, clients, _ = self.run_runner(["crash", "stay"])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.starts(calls).count(self.PRIMARY), 2)
        self.assertEqual(self.removals(calls), [["docker", "rm", "-f", "-v", self.PRIMARY]])
        self.assertIn("core.sqlservr", result.stdout, "the crash is on record before the removal")
        self.assertIn("attempt 1 of 3", result.stderr)
        self.assertTrue(clients, "the tests ran against the fresh fixture")

    def test_an_exit_before_the_first_answer_is_retried_without_polling_for_two_minutes(self):
        result, calls, clients, elapsed = self.run_runner(["early", "stay"])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.starts(calls).count(self.PRIMARY), 2)
        self.assertEqual(len(self.removals(calls)), 1)
        self.assertLess(elapsed, 30, "a stopped container is not polled for the full two minutes")
        self.assertTrue(clients)

    def test_three_crashes_fail_with_the_stopped_fixture_message_and_no_client(self):
        result, calls, clients, _ = self.run_runner(["crash", "crash", "crash"])
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.starts(calls).count(self.PRIMARY), 3)
        self.assertEqual(len(self.removals(calls)), 2, "the third crash is left in place")
        self.assertIn("not starting it again", result.stderr)
        self.assertIn("fixture is not running", result.stderr)
        self.assertEqual(clients, [])

    def test_another_exit_reason_is_never_retried(self):
        result, calls, clients, _ = self.run_runner(["exit", "stay"])
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.starts(calls).count(self.PRIMARY), 1)
        self.assertEqual(self.removals(calls), [])
        self.assertNotIn("attempt", result.stderr)
        self.assertIn("fixture is not running", result.stderr)
        self.assertEqual(clients, [])

    def test_a_fixture_that_was_already_there_is_not_held_or_restarted(self):
        result, calls, clients, _ = self.run_runner(["stay"], existing=[self.PRIMARY])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn(self.PRIMARY, self.starts(calls))
        self.assertEqual(self.removals(calls), [])
        self.assertTrue(clients)


if __name__ == "__main__":
    unittest.main()
