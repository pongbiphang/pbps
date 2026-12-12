#!/usr/bin/env python3
"""Regressions for resuming a stopped sharded gate by receipts (DEC-2553.1).

Every case runs the real driver, shard entry and cargo proxy from a copy of
`scripts/` inside a throwaway git repository, against a fake `cargo`, `docker`
and `free`. No fixture is started. Run: python3 scripts/live_shards_resume_test.py
"""

import contextlib
import datetime
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
# A caller may export it, as a gate does; every proof recorded here would then
# name one Cargo directory. A case that wants one sets it itself.
# `proof --python` of this very file exports both, on a Cargo that has a build
# directory; the fake Cargo would prefer them to `FAKE_BUILD_DIR` (#3164).
for _variable in ("CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"):
    os.environ.pop(_variable, None)
SCRIPTS = ("live-shards.py", "live-transport.py", "gate_rerun.py", "known_flakes.py", "ignored_test_inventory.py",
           "ci_release_scope.py", "live-test-status.sh")
GIT = ["git", "-c", "user.name=t", "-c", "user.email=t@t"]
CARGO = ["test", "-p", "demo", "--lib", "--"]
A_NAMES = [f"a{i:02}" for i in range(12)]
B_NAMES = [f"b{i:02}" for i in range(6)]
CURRENT_IMAGE = "example/current@sha256:" + "1" * 64
OLD_IMAGE = "example/old@sha256:" + "2" * 64
RUNNER_IMAGES = {"PBPS_TEST_PG_OLD_SCRATCH_IMAGE": OLD_IMAGE,
                 "PBPS_TEST_PG_SCRATCH_IMAGE": CURRENT_IMAGE,
                 "PBPS_TEST_DEV_IMAGE": CURRENT_IMAGE}

FAKE_CARGO = '''#!{python}
import json, os, signal, sys, time
from pathlib import Path
args = sys.argv[1:]
if args[:1] == ["metadata"]:
    assert args == ["metadata", "--format-version", "1", "--no-deps"], args
    if "FAKE_METADATA" in os.environ:
        sys.stdout.write(os.environ["FAKE_METADATA"])
        sys.exit(int(os.environ.get("FAKE_METADATA_CODE", "0")))
    # Cargo reads the build directory as a template, where a brace opens a variable,
    # from the variable and from the configuration alike (measured on Cargo 1.100).
    if "{{" in (os.environ.get("CARGO_BUILD_BUILD_DIR") or os.environ.get("FAKE_BUILD_DIR") or ""):
        sys.stderr.write("error: unexpected variable in build.build-dir path\\n")
        sys.exit(101)
    target = os.environ.get("CARGO_TARGET_DIR") or os.path.join(os.getcwd(), "target")
    report = {{"target_directory": target}}
    # Cargo reads `build.build-dir` from the variable first, then the configuration
    # (FAKE_BUILD_DIR here); before 1.91 it reports none.
    if not os.environ.get("FAKE_NO_BUILD_DIR"):
        report["build_directory"] = os.environ.get("CARGO_BUILD_BUILD_DIR") or os.environ.get("FAKE_BUILD_DIR") or target
    print(json.dumps(report))
    sys.exit(0)
if os.environ.get("FAKE_CARGO_ENV"):
    with open(os.environ["FAKE_CARGO_ENV"], "a") as log:
        log.write(json.dumps({{k: os.environ.get(k) for k in ("CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR")}}) + "\\n")
if "--workspace" in args:
    assert args == ["test", "--workspace", "--all-targets", "--no-fail-fast"], args
    assert os.environ["INSTA_UPDATE"] == "no" and os.environ["INSTA_FORCE_PASS"] == "0"
    if os.environ.get("FAKE_TRACE"):
        with open(os.environ["FAKE_TRACE"], "a") as log:
            log.write(json.dumps({{"event": "whole", "args": args,
                "run": os.environ.get("PBPS_LIVE_RUN", "proof"), "names": ["stable", "recovery"]}}) + "\\n")
    if os.environ.get("FAKE_CARGO_KILL"):
        os.kill(os.getppid(), signal.SIGKILL)
        sys.exit(137)
    failed = os.environ.get("FAKE_CARGO_FAIL") == "1"
    print("test stable ... ok\\ntest recovery ... " + ("FAILED" if failed else "ok"), flush=True)
    sys.exit(101 if failed else 0)
names = json.loads(os.environ["FAKE_A"]) if "--lib" in args else json.loads(os.environ["FAKE_B"])
if "--test" in args and args[args.index("--test") + 1] == "tls":
    names = [args[args.index("--exact") + 1]]
if "--list" in args:
    if "--lib" in args and os.environ.get("FAKE_SIGNAL_LIST"):
        os.kill(os.getpid(), int(os.environ["FAKE_SIGNAL_LIST"]))
    if args[args.index("-p") + 1] != "demo":
        names = json.loads(os.environ.get("FAKE_EXPRESS", "{{}}"))[args[args.index("-p") + 1]]
    print("\\n".join(n + ": test" for n in names))
    print(f"\\n{{len(names)}} tests, 0 benchmarks")
    sys.exit(0)
if os.environ.get("FAKE_STARTED"):
    Path(os.environ["FAKE_STARTED"]).touch()
if os.environ.get("FAKE_DUMP_ENV"):
    with open(os.environ["FAKE_DUMP_ENV"], "a") as log:
        log.write(json.dumps({{k: v for k, v in os.environ.items() if k.startswith("PBPS_TEST_")}}) + "\\n")
for name, expected in json.loads(os.environ.get("FAKE_REQUIRE_IMAGES", "{{}}")).items():
    assert os.environ.get(name) == expected, (name, os.environ.get(name), expected)
if os.environ.get("FAKE_SIGNAL_PARENT"):
    os.kill(os.getppid(), int(os.environ["FAKE_SIGNAL_PARENT"]))
    time.sleep(120)
ran = args[args.index("--color=never") + 1:]
fail = set(json.loads(os.environ.get("FAKE_FAIL", "[]")))
die = os.environ.get("FAKE_DIE")
state = (Path(os.environ["FAKE_LOSS_STATE"] + "-" + os.environ["PBPS_LIVE_SUITE"])
         if os.environ.get("FAKE_LOSS_STATE") else None)
rerun = state is not None and state.exists() and state.read_text() != os.environ["PBPS_LIVE_RUN"]
if rerun:
    if os.environ.get("FAKE_FAIL_ONCE"):
        fail.clear()
    fail |= set(json.loads(os.environ.get("FAKE_FAIL_AFTER_LOSS", "[]")))
trace = os.environ.get("FAKE_TRACE")
def record(event):
    if trace:
        with open(trace, "a") as log:
            log.write(json.dumps({{"event": event, "at": time.monotonic(), "run": os.environ["PBPS_LIVE_RUN"],
                                  "suite": os.environ["PBPS_LIVE_SUITE"], "shard": os.environ["PBPS_LIVE_SHARD"],
                                  "names": ran}}) + "\\n")
record("start")
print(f"\\nrunning {{len(ran)}} tests", flush=True)
for name in ran:
    print(f"test {{name}} ... {{'FAILED' if name in fail else 'ok'}}", flush=True)
    if name == die and (not state or not state.exists() or os.environ.get("FAKE_DIE_AGAIN")):
        if state and not state.exists():
            state.write_text(os.environ["PBPS_LIVE_RUN"])
        record("lost")
        if os.environ.get("FAKE_KILL_PROXY"):
            if os.environ.get("FAKE_WAIT_FAILED_LOG"):
                log=Path(os.environ["PBPS_LIVE_SHARD_DIR"]).parent/(os.environ["PBPS_LIVE_SHARD"].split("/")[0]+".log")
                deadline=time.monotonic()+5
                while "test a05 ... FAILED" not in log.read_text() and time.monotonic()<deadline:
                    time.sleep(0.001)
                assert "test a05 ... FAILED" in log.read_text()
            os.kill(os.getppid(), signal.SIGKILL)
        if os.environ.get("FAKE_SIGNAL_CHILD"):
            os.kill(os.getpid(), int(os.environ["FAKE_SIGNAL_CHILD"]))
        os._exit(137)
bad = sum(n in fail for n in ran)
print(f"\\ntest result: {{'FAILED' if bad else 'ok'}}. {{len(ran) - bad}} passed; {{bad}} failed; "
      "0 ignored; 0 measured; 0 filtered out; finished in 0.01s")
record("end")
sys.exit(101 if bad else 0)
'''

RUNNER = '''#!/usr/bin/env bash
set -euo pipefail
if [[ -n ${PBPS_LIVE_SHARD:-} && ${PBPS_LIVE_ACTIVE:-} != 1 ]]; then
    exec python3 scripts/live-shards.py shard pg "$@"
fi
IMAGE=CURRENT_PIN
OLD_IMAGE=OLD_PIN
export PBPS_TEST_PG_SCRATCH_IMAGE=${PBPS_TEST_PG_SCRATCH_IMAGE:-$IMAGE}
export PBPS_TEST_PG_OLD_SCRATCH_IMAGE=${PBPS_TEST_PG_OLD_SCRATCH_IMAGE:-$OLD_IMAGE}
export PBPS_TEST_DEV_IMAGE="${PBPS_TEST_DEV_IMAGE:-$IMAGE}"
cargo test -p demo --lib -- --ignored "$@"
cargo test -p demo --test second -- --ignored "$@"
'''.replace("CURRENT_PIN", CURRENT_IMAGE).replace("OLD_PIN", OLD_IMAGE)


# The real runners run the TLS helper after the sharded suites, on shard zero only.
RUNNER_TLS = RUNNER + '''if [[ -z ${PBPS_LIVE_SHARD:-} ]]; then
    python3 scripts/tls_case.py
elif [[ ${PBPS_LIVE_SHARD%%/*} == 0 ]]; then
    PBPS_LIVE_PINNED=1 python3 scripts/tls_case.py
fi
'''

# Drives the real `run_case` the way `live-transport.py main` does: one case, then one case three times.
TLS_CASE = '''import importlib.util, os
from pathlib import Path
spec = importlib.util.spec_from_file_location("transport", Path(__file__).with_name("live-transport.py"))
transport = importlib.util.module_from_spec(spec)
spec.loader.exec_module(transport)
cargo = ["cargo", "test", "-p", "demo", "--test", "tls", "--"]
transport.run_case(cargo, "tls_verified", dict(os.environ))
for _ in range(3):
    transport.run_case(cargo, "tls_untrusted", dict(os.environ))
'''


# One file per container, holding its image, so ownership and removal are visible.
FAKE_DOCKER = '''#!PYTHON
import json, sys
from pathlib import Path
args = sys.argv[1:]
state = Path(STATE)
with open(str(state) + ".log", "a") as log:
    log.write(json.dumps(args) + "\\n")
if args[0] == "ps":
    for container in sorted(state.iterdir()):
        print(container.name)
elif args[0] == "run":
    with (state / args[args.index("--name") + 1]).open("x") as container:
        container.write(args[-1])
elif args[0] == "rm":
    (state / args[-1]).unlink()
elif args[0] == "exec":
    if not (state / args[2 if args[1] == "-i" else 1]).exists():
        sys.exit(1)
    if "SELECT CONVERT" in args[-1]:
        print("SQL_Latin1_General_CP1_CI_AS")
elif args[0] == "cp":
    if not (state / args[-1].split(":")[0]).exists():
        sys.exit(1)
'''


def git(repo, *args):
    return subprocess.run([*GIT, *args], cwd=repo, text=True, capture_output=True, check=True).stdout.strip()


def load_shards(path):
    spec = importlib.util.spec_from_file_location("live_shards_copy", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


# A case makes several driver calls and expects them to agree on the inputs
# digest, which holds the UTC day (a registered flake expires by the day). A
# case that straddled 00:00 UTC was refused for "previous inputs != current"
# before it reached the refusal it tests (#3229). The driver has no seam for the
# day, and should not grow one: a way to fake the day is a way to revive an
# expired entry. So no case starts this close to midnight. The margin is far
# above the longest case, which takes about ten seconds.
MIDNIGHT_MARGIN = 120


def wait_before_utc_midnight(now):
    """Seconds to wait so that a case started at `now` cannot cross 00:00 UTC."""
    midnight = (now + datetime.timedelta(days=1)).replace(hour=0, minute=0, second=0, microsecond=0)
    left = (midnight - now).total_seconds()
    return left + 1 if left <= MIDNIGHT_MARGIN else 0


class MidnightGuard(unittest.TestCase):
    def at(self, *clock):
        return wait_before_utc_midnight(datetime.datetime(2026, 12, 2, *clock, tzinfo=datetime.timezone.utc))

    def test_a_case_about_to_cross_midnight_waits_until_the_next_day(self):
        self.assertEqual(self.at(23, 59, 30), 31)
        self.assertEqual(self.at(23, 58, 0), MIDNIGHT_MARGIN + 1)

    def test_a_case_clear_of_midnight_does_not_wait(self):
        self.assertEqual(self.at(23, 57, 59), 0)
        self.assertEqual(self.at(0, 0, 0), 0)
        self.assertEqual(self.at(12, 0, 0), 0)

    def test_every_case_waits_before_it_starts(self):
        events = []

        class Case(ClearOfMidnight):
            def test(self):
                events.append("ran")

        real = datetime.datetime
        with mock.patch.object(time, "sleep", side_effect=events.append), \
                mock.patch.object(datetime, "datetime", wraps=real) as clock:
            clock.now.return_value = real(2026, 12, 2, 23, 59, 30, tzinfo=datetime.timezone.utc)
            Case("test").run(unittest.TestResult())
        self.assertEqual(events, [31, "ran"])

    def test_no_case_in_this_script_is_outside_the_guard(self):
        # A class added straight on unittest.TestCase would read the digest unguarded.
        bare = [name for name, value in globals().items()
                if isinstance(value, type) and issubclass(value, unittest.TestCase)
                and value.__module__ == __name__ and not issubclass(value, ClearOfMidnight)]
        self.assertEqual(bare, ["MidnightGuard"])


class ClearOfMidnight(unittest.TestCase):
    """The base of every case here that reads the inputs digest, in a driver or in process."""

    def run(self, result=None):
        # Here and not in setUp: several subclasses define their own.
        time.sleep(wait_before_utc_midnight(datetime.datetime.now(datetime.timezone.utc)))
        return super().run(result)


class Harness(ClearOfMidnight):
    """A repository whose scripts/ is a copy of this one's, plus stubs on PATH."""

    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory(prefix="pbps-resume-")
        base = Path(cls.directory.name)
        cls.repo = base / "repo"
        (cls.repo / "scripts").mkdir(parents=True)
        for name in SCRIPTS:
            shutil.copy(ROOT / "scripts" / name, cls.repo / "scripts" / name)
        (cls.repo / "scripts/live-tests-pg.sh").write_text(RUNNER)
        (cls.repo / "scripts/live-tests.sh").write_text(RUNNER.replace("shard pg", "shard mssql"))
        (cls.repo / "scripts/known-flakes.json").write_text('{"version": 1, "flakes": []}\n')
        (cls.repo / ".gitignore").write_text("target/\n__pycache__/\n")
        git(cls.repo, "init", "-q", "-b", "main")
        git(cls.repo, "add", "-A")
        git(cls.repo, "commit", "-q", "-m", "base")
        cls.bin = base / "bin"
        cls.bin.mkdir()
        (cls.bin / "cargo").write_text(FAKE_CARGO.format(python=sys.executable))
        (cls.bin / "docker").write_text("#!/bin/sh\nexit 0\n")
        (cls.bin / "free").write_text("#!/bin/sh\necho 'Mem: 65536 0 65536 0 0 65536'\n")
        for stub in cls.bin.iterdir():
            stub.chmod(0o755)
        # The runner stub names python3; it must be the interpreter CI pins.
        (cls.bin / "python3").symlink_to(sys.executable)
        cls.shards = load_shards(cls.repo / "scripts/live-shards.py")
        cls.runs = base / "runs"
        cls.runs.mkdir()
        cls.counter = 0

    @classmethod
    def tearDownClass(cls):
        cls.directory.cleanup()

    def drive(self, *options, fail=(), die=None, shards=2, output=None, check=None, env=None, a_names=A_NAMES, suite="pg", python_flags=()):
        """Run the driver; returns (CompletedProcess, output directory)."""
        type(self).counter += 1
        output = output or self.runs / f"run{self.counter}"
        process_env = dict(os.environ, PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}",
                           FAKE_A=json.dumps(a_names), FAKE_B=json.dumps(B_NAMES), FAKE_FAIL=json.dumps(list(fail)))
        for key in [k for k in process_env if k.startswith(("PBPS_LIVE_", "PBPS_TEST_"))]:
            del process_env[key]
        self.trace = self.runs / f"trace{self.counter}.jsonl"
        process_env["FAKE_TRACE"] = str(self.trace)
        process_env["FAKE_EXPRESS"] = json.dumps({cargo[2]: sorted(names)
                                                for cargo, names in self.shards.EXPRESS_INVENTORY.items()})
        process_env.update(env or {})
        env = process_env
        if die:
            env["FAKE_DIE"] = die
        result = subprocess.run(
            [sys.executable, *python_flags, "scripts/live-shards.py", "--suite", suite, "--pg-shards", str(shards), "--mssql-shards", str(shards),
             "--prefix", "s2553", "--output", str(output), "--flakes-ref", "HEAD", *options],
            cwd=self.repo, env=env, text=True, capture_output=True, timeout=120)
        if check is not None:
            self.assertEqual(result.returncode, check, result.stdout + result.stderr)
        return result, output

    def summary(self, output):
        return json.loads((output / "summary.json").read_text())

    def stopped_run(self, **options):
        result, output = self.drive(die=options.pop("die", "a05"), **options)
        self.assertNotEqual(result.returncode, 0)
        # Legacy resume tests inspect the stopped pass, independently of the
        # new driver's one bounded attempt to finish it in this invocation.
        return output / "original" if (output / "original").exists() else output

    def receipts(self, output):
        return {p: json.loads(p.read_text()) for p in sorted(output.glob("pg/*/*.json"))}

    def copy(self, output):
        target = self.runs / f"copy{self.counter}-{output.name}"
        type(self).counter += 1
        shutil.copytree(output, target)
        return target

    def set_register(self, entries):
        (self.repo / "scripts/known-flakes.json").write_text(json.dumps({"version": 1, "flakes": entries}))
        git(self.repo, "commit", "-q", "-am", "register")

    def tearDown(self):
        # Leave the repository at its recorded state for the next case.
        (self.repo / "scripts/known-flakes.json").write_text('{"version": 1, "flakes": []}\n')
        subprocess.run([*GIT, "commit", "-q", "-am", "reset"], cwd=self.repo, capture_output=True)
        subprocess.run([*GIT, "clean", "-fdq", "-e", "target"], cwd=self.repo, capture_output=True)
        subprocess.run([*GIT, "checkout", "-q", "--", "."], cwd=self.repo, capture_output=True)


class ContinuedTestFailures(Harness):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        # Keep the existing loss/resume fixtures unchanged. These two-command
        # runners use the same sourced wrapper as both canonical live runners.
        for filename in ("live-tests.sh", "live-tests-pg.sh"):
            path = cls.repo / "scripts" / filename
            text = path.read_text().replace("fi\n", "fi\nsource scripts/live-test-status.sh\n", 1)
            path.write_text(text + '\nexit "$live_test_status"\n')
        git(cls.repo, "commit", "-q", "-am", "continue ordinary cargo failures")

    def test_killed_listing_stops_the_shard_before_its_later_invocation(self):
        for suite in ("pg", "mssql"):
            for signum in (signal.SIGINT, signal.SIGKILL, signal.SIGTERM):
                with self.subTest(suite=suite, signum=signum):
                    _, output = self.drive(suite=suite, shards=1, check=1,
                                           env={"FAKE_SIGNAL_LIST": str(signum)})
                    events = self.trace.read_text().splitlines() if self.trace.exists() else []
                    self.assertEqual(events, [], "no later cargo may start after a killed listing")
                    summary = self.summary(output)
                    # No listing means no receipts; the existing empty-shard
                    # proof fails even though the shell stopped on the signal.
                    self.assertEqual(list((output / suite).glob("*/*.json")), [])
                    self.assertEqual(summary[suite]["union"], "failed")
                    self.assertNotIn("automatic_rerun", summary["run"])

    def test_killed_cargo_stops_the_shard_before_its_later_invocation(self):
        for suite in ("pg", "mssql"):
            for signum in (signal.SIGINT, signal.SIGKILL, signal.SIGTERM):
                with self.subTest(suite=suite, signum=signum):
                    result, output = self.drive(
                        suite=suite, shards=1, die="a05", check=0,
                        env={"FAKE_SIGNAL_CHILD": str(signum),
                             "FAKE_LOSS_STATE": str(self.runs / f"signal-{suite}-{signum}")})
                    original = self.summary(output / "original")
                    events = [json.loads(line) for line in self.trace.read_text().splitlines()]
                    starts = [e["names"] for e in events if e["event"] == "start"
                              and e["run"] == original["run"]["run_id"]]
                    self.assertEqual(starts, [A_NAMES])
                    self.assertEqual(original[suite]["exits"], [128 + signum])
                    # The invalid receipt remains loss evidence, not a pass.
                    receipts = list((output / "original" / suite).glob("*/*.json"))
                    self.assertEqual(len(receipts), 1)
                    receipt = json.loads(receipts[0].read_text())
                    self.assertFalse(receipt["valid"])
                    self.assertTrue(receipt["interrupted"])
                    # The existing bounded continuation runs only after drain.
                    final = self.summary(output)
                    self.assertEqual((final[suite]["passed"], final[suite]["failed"],
                                      final[suite]["union"]), (18, 0, "exact"))
                    self.assertIn("automatic_rerun", final["run"])

    def test_a_failed_invocation_still_produces_every_assigned_receipt(self):
        for suite in ("pg", "mssql"):
            for fail in ((), ("a05",)):
                with self.subTest(suite=suite, fail=fail):
                    result, output = self.drive(suite=suite, fail=fail, check=int(bool(fail)))
                    row = self.summary(output)[suite]
                    self.assertEqual((row["union"], row["passed"], row["failed"]),
                                     ("exact", 18 - len(fail), len(fail)))
                    self.assertEqual(sorted(row["exits"]), [0, 101] if fail else [0, 0])
                    receipts = [json.loads(p.read_text()) for p in output.glob(f"{suite}/*/*.json")]
                    self.assertEqual(len(receipts), 4)
                    self.assertTrue(all(r["valid"] and set(r["assigned"]) == set(r["reported"])
                                        for r in receipts))
                    self.assertCountEqual([name for r in receipts for name in r["reported"]],
                                          A_NAMES + B_NAMES)
                    missing = {}
                    self.shards.audit(output / suite, 2, expected_invocations=2, missing=missing)
                    self.assertEqual(missing, {})
                    self.assertNotIn("automatic_rerun", self.summary(output)["run"])
                    if fail:
                        self.assertIn("FAILED in the first pass forbids automatic rerun", result.stdout)


class IndependentFailures(Harness):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        (cls.repo / "src").mkdir()
        (cls.repo / "fixtures").mkdir()
        (cls.repo / "src/cases.rs").write_text("\n".join(f"fn {n}() {{}}" for n in A_NAMES) + "\n")
        (cls.repo / "fixtures/data.sql").write_text("SELECT 1;\n")
        (cls.repo / "scripts/check_demo.py").write_text(
            "import json, os, sys\n"
            "if os.environ.get('FAKE_CARGO_ENV'):\n"
            "    keys = ('CARGO_TARGET_DIR', 'CARGO_BUILD_BUILD_DIR')\n"
            "    open(os.environ['FAKE_CARGO_ENV'], 'a').write(json.dumps({k: os.environ.get(k) for k in keys}) + '\\n')\n"
            "sys.exit(int(os.environ.get('FAKE_PY_FAIL', '0')))\n")
        (cls.repo / ".github/workflows").mkdir(parents=True)
        (cls.repo / ".github/workflows/ci.yml").write_text(
            "jobs:\n  lint:\n    steps:\n      - run: python3 scripts/check_demo.py\n"
            "  quick:\n    steps:\n      - run: cargo test --workspace\n")
        git(cls.repo, "add", "-A")
        git(cls.repo, "commit", "-q", "-m", "test module and Python check")
        cls.master = git(cls.repo, "rev-parse", "HEAD")
        git(cls.repo, "update-ref", "refs/remotes/origin/master", cls.master)

    def setUp(self):
        # This is an owned throwaway repository, not the checkout under test.
        git(self.repo, "reset", "--hard", self.master)
        (self.repo / "notes.md").write_text(f"unrelated PR: {self.id()}\n")
        git(self.repo, "add", "notes.md")
        git(self.repo, "commit", "-q", "-m", "unrelated PR")

    def evidence(self, output, name="a05", python=False):
        manifest = json.loads((output / "manifest.json").read_text())
        cargo = ["python", name] if python else CARGO
        source = name if python else "src/cases.rs"
        passes = {}
        for label, commit in (("master", self.master), ("head", git(self.repo, "rev-parse", "HEAD"))):
            path = self.runs / f"{label}-{self.counter}.json"
            tree = git(self.repo, "rev-parse", commit + "^{tree}")
            path.write_text(json.dumps({"version": 3, "commit": commit,
                "tree": tree, "inputs": manifest["inputs"],
                "cargo": cargo, "test": name, "status": "ok", "returncode": 0, "valid": True,
                "cargo_directories": [str(self.runs / f"target-{label}" / "pbps-proof" / tree)]}))
            passes[label] = str(path)
        path = self.runs / f"evidence-{self.counter}.json"
        path.write_text(json.dumps({"version": 1, "pr": "https://github.com/o/r/pull/1#issuecomment-1",
            "names": [{"cargo": cargo, "test": name, "source": source,
                "paths": [source, "fixtures/data.sql"], "scope_review": "Defining module and its only fixture.",
                "issue": 2650, "master_pass": passes["master"], "head_pass": passes["head"]}]}))
        return path

    def test_a_pr_that_changes_a_runner_cannot_compare_two_images(self):
        # `proof` reads its image pins from each proved tree's runners, so a PR
        # that edits one would compare a master pass and a head pass on two
        # different images (#3107). The evidence's reviewed scope omits the
        # runner; the driver adds it.
        for script in ("live-tests.sh", "live-tests-pg.sh"):
            with self.subTest(script=script):
                head = git(self.repo, "rev-parse", "HEAD")
                try:
                    runner = self.repo / "scripts" / script
                    runner.write_text(runner.read_text() + "# pin changed by the PR\n")
                    git(self.repo, "commit", "-q", "-am", f"touch {script}")
                    _, before = self.drive(fail=["a05"], shards=1, check=1)
                    result, after = self.drive("--resume", str(before), "--rerun-unregistered",
                                               str(self.evidence(before)), shards=1, check=1)
                    self.assertIn("PR diff touches", result.stderr)
                    self.assertIn(f"scripts/{script}", result.stderr)
                    self.assertFalse(after.exists())
                finally:
                    git(self.repo, "reset", "-q", "--hard", head)

    def test_an_independent_failure_reruns_only_that_name_and_carries_the_exact_union(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        evidence = self.evidence(before)
        _, after = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence), shards=1, check=0)
        self.assertEqual(self.summary(after)["pg"]["union"], "exact")
        self.assertEqual(self.summary(after)["pg"]["carried"], 11)
        # The fake runner stopped before its second invocation, which has no
        # earlier proof and must still run rather than disappear from the union.
        self.assertCountEqual([n for r in self.receipts(after).values() for n in r["reported"]],
                              ["a05", *B_NAMES])
        self.assertEqual(self.summary(after)["run"]["targeted"][0]["issue"], 2650)
        _, carried = self.drive("--resume", str(after), shards=1, check=0)
        self.assertEqual(self.summary(carried)["pg"]["carried"], 18)

    def test_a_failed_targeted_rerun_cannot_be_retried_even_from_the_original_output(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        evidence = self.evidence(before)
        _, after = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence),
                              fail=["a05"], shards=1, check=1)
        result, _ = self.drive("--resume", str(after), shards=1, check=1)
        self.assertIn("targeted rerun failed", result.stderr)
        result, _ = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence), shards=1, check=1)
        self.assertIn("already attempted", result.stderr)

    def test_a_later_register_cannot_bypass_a_targeted_attempt_in_the_shared_ledger(self):
        for suite, lost, broken_ledger in (("pg", False, False), ("pg", True, False),
                                          ("python", False, False), ("pg", False, True)):
            with self.subTest(suite=suite, lost=lost, broken_ledger=broken_ledger):
                # Each case owns a distinct tree and starts with no registration.
                self.setUp()
                with (self.repo / "notes.md").open("a") as out:
                    out.write(f"{suite} {lost} {broken_ledger}\n")
                git(self.repo, "commit", "-q", "-am", "distinct attempted head")
                head = git(self.repo, "rev-parse", "HEAD")
                name = "scripts/check_demo.py" if suite == "python" else "a05"
                cargo = ["python", name] if suite == "python" else CARGO
                failing = {"env": {"FAKE_PY_FAIL": "1"}} if suite == "python" else {"fail": [name]}
                _, before = self.drive(suite=suite, shards=1, check=1, **failing)
                evidence = self.evidence(before, name, python=suite == "python")
                _, after = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence),
                    suite=suite, shards=1, check=1, **({"die": name} if lost else failing))
                self.assertEqual(len(self.summary(after)["run"]["targeted"]), 1)
                self.assertEqual(self.summary(before)["run"].get("targeted", []), [])
                # Publish the later register on origin/master while keeping the
                # PR tree and original output unchanged, with no rerun evidence.
                self.set_register([{"test": name, "cargo": cargo, "issue": 2650,
                                    "expires": Resume.soon(self)}])
                register = git(self.repo, "rev-parse", "HEAD")
                git(self.repo, "reset", "--hard", head)
                git(self.repo, "update-ref", "refs/remotes/origin/master", register)
                ledger = Path(git(self.repo, "rev-parse", "--git-common-dir"))
                ledger = (self.repo / ledger / "pbps-targeted-reruns").resolve()
                saved = ledger.with_name(ledger.name + "-saved")
                if broken_ledger:
                    ledger.rename(saved)
                    ledger.symlink_to(ledger.with_name("missing-ledger"), target_is_directory=True)
                try:
                    result, refused = self.drive("--resume", str(before), "--flakes-ref", "origin/master",
                                                 suite=suite, shards=1, check=1)
                    self.assertIn("unreadable targeted-rerun ledger" if broken_ledger
                                  else "targeted rerun already attempted", result.stderr)
                    self.assertFalse(refused.exists())
                    self.assertFalse(self.trace.exists(), "a refused waiver must execute no tests")
                finally:
                    if broken_ledger:
                        ledger.unlink(); saved.rename(ledger)
                    git(self.repo, "update-ref", "refs/remotes/origin/master", self.master)

    def test_a_lost_targeted_rerun_cannot_get_another_attempt(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        evidence = self.evidence(before)
        _, after = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence),
                              die="a05", shards=1, check=1)
        result, _ = self.drive("--resume", str(after), shards=1, check=1)
        self.assertIn("targeted rerun has no passing receipt", result.stderr)

    def refuse_scope_path(self, value):
        rerun = self.shards.RERUN
        tracked = {PurePosixPath("src/cases.rs"), PurePosixPath("fixtures/data.sql")}
        with self.assertRaisesRegex(rerun.ScopePathError, "invalid evidence scope path"):
            rerun.path_name(value, tracked)
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        for field in ("source", "paths"):
            with self.subTest(field=field):
                evidence = self.evidence(before)
                data = json.loads(evidence.read_text())
                if field == "source":
                    data["names"][0][field] = value
                else:
                    data["names"][0][field].append(value)
                evidence.write_text(json.dumps(data))
                result, output = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence),
                                             shards=1, check=1)
                self.assertIn("invalid evidence scope path", result.stderr)
                self.assertFalse(output.exists())
                self.assertFalse(self.trace.exists())

    def test_root_scope_is_refused_at_parse_time(self):
        self.refuse_scope_path(".")

    def test_dot_prefixed_scope_is_refused_at_parse_time(self):
        self.refuse_scope_path("./src/cases.rs")

    def test_parent_scope_is_refused_at_parse_time(self):
        self.refuse_scope_path("../src/cases.rs")

    def test_absolute_scope_is_refused_at_parse_time(self):
        for value in ("/src/cases.rs", "C:/src/cases.rs"):
            with self.subTest(value=value):
                self.refuse_scope_path(value)

    def test_empty_scope_is_refused_at_parse_time(self):
        self.refuse_scope_path("")

    def test_glob_scope_is_refused_at_parse_time(self):
        for value in ("fixtures/*", "fixtures/?", "fixtures/[x]", "fixtures/{x,y}"):
            with self.subTest(value=value):
                self.refuse_scope_path(value)

    def test_trailing_slash_scope_is_refused_at_parse_time(self):
        self.refuse_scope_path("fixtures/")

    def test_noncanonical_components_are_refused_at_parse_time(self):
        for value in ("src//cases.rs", "src/./cases.rs", "src/../src/cases.rs", "src\\cases.rs"):
            with self.subTest(value=value):
                self.refuse_scope_path(value)

    def test_scope_must_be_a_literal_tracked_file_or_directory_prefix(self):
        rerun = self.shards.RERUN
        tracked = {PurePosixPath("src/cases.rs")}
        self.assertEqual(rerun.path_name("src", tracked), PurePosixPath("src"))
        self.assertEqual(rerun.path_name("src/cases.rs", tracked), PurePosixPath("src/cases.rs"))
        for value in ("missing", ":(top)src/cases.rs", ":(exclude)notes.md"):
            with self.subTest(value=value):
                with self.assertRaisesRegex(rerun.ScopePathError, "untracked evidence scope path"):
                    rerun.path_name(value, tracked)

    def test_directory_scope_never_matches_a_sibling_prefix(self):
        rerun = self.shards.RERUN
        self.assertTrue(rerun.overlaps(PurePosixPath("scripts/check.py"), PurePosixPath("scripts")))
        self.assertFalse(rerun.overlaps(PurePosixPath("scripts2/check.py"), PurePosixPath("scripts")))
        (self.repo / "scripts2").mkdir()
        (self.repo / "scripts2/check.py").write_text("# changed sibling, outside scripts scope\n")
        git(self.repo, "add", "scripts2")
        git(self.repo, "commit", "-q", "-m", "unrelated sibling")
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        evidence = self.evidence(before)
        data = json.loads(evidence.read_text()); data["names"][0]["paths"].append("scripts")
        evidence.write_text(json.dumps(data))
        _, after = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence), shards=1, check=0)
        self.assertEqual(self.summary(after)["pg"]["union"], "exact")

    def test_root_scope_cannot_waive_the_reviewers_notes_change(self):
        self.assertIn("notes.md", git(self.repo, "diff", "--name-only", self.master, "HEAD"))
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        evidence = self.evidence(before)
        data = json.loads(evidence.read_text()); data["names"][0]["paths"].append(".")
        evidence.write_text(json.dumps(data))
        result, refused = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence), shards=1, check=1)
        self.assertIn("invalid evidence scope path", result.stderr)
        self.assertFalse(refused.exists())

    def test_a_root_mod_rs_protects_every_changed_path(self):
        original = self.master
        git(self.repo, "reset", "--hard", original)
        (self.repo / "mod.rs").write_text("fn a05() {}\n")
        git(self.repo, "add", "mod.rs"); git(self.repo, "commit", "-q", "-m", "root module")
        self.master = git(self.repo, "rev-parse", "HEAD")
        git(self.repo, "update-ref", "refs/remotes/origin/master", self.master)
        try:
            self.setUp()
            _, before = self.drive(fail=["a05"], shards=1, check=1)
            evidence = self.evidence(before)
            data = json.loads(evidence.read_text())
            data["names"][0].update(source="mod.rs", paths=["mod.rs"])
            evidence.write_text(json.dumps(data))
            result, refused = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence), shards=1, check=1)
            self.assertIn("PR diff touches", result.stderr)
            self.assertIn("notes.md", result.stderr)
            self.assertFalse(refused.exists())
        finally:
            self.master = original
            git(self.repo, "update-ref", "refs/remotes/origin/master", original)

    def test_duplicate_evidence_scope_fields_are_refused(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        evidence = self.evidence(before)
        evidence.write_text(evidence.read_text().replace('"paths": [', '"paths": ["notes.md"], "paths": [', 1))
        result, refused = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence), shards=1, check=1)
        self.assertIn("duplicate rerun evidence field: paths", result.stderr)
        self.assertFalse(refused.exists())

    def test_duplicate_manifest_identity_is_refused_before_a_waiver(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        evidence = self.evidence(before)
        manifest = before / "manifest.json"
        manifest.write_text(manifest.read_text().replace('"tree": ', '"tree": "other", "tree": ', 1))
        result, refused = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence), shards=1, check=1)
        self.assertIn("duplicate rerun evidence field: tree", result.stderr)
        self.assertFalse(refused.exists())

    def test_duplicate_register_fields_cannot_grant_an_ambiguous_waiver(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        head = git(self.repo, "rev-parse", "HEAD")
        entry = {"test": "a05", "cargo": CARGO, "issue": 1, "expires": Resume.soon(self)}
        text = json.dumps({"version": 1, "flakes": [entry]})
        (self.repo / "scripts/known-flakes.json").write_text(text.replace('"expires": ', '"expires": "2000-01-01", "expires": ', 1))
        git(self.repo, "commit", "-q", "-am", "ambiguous later register")
        register = git(self.repo, "rev-parse", "HEAD")
        git(self.repo, "reset", "--hard", head)
        git(self.repo, "update-ref", "refs/remotes/origin/master", register)
        try:
            result, refused = self.drive("--resume", str(before), "--flakes-ref", "origin/master", shards=1, check=1)
            self.assertIn("repeats field: expires", result.stderr)
            self.assertFalse(refused.exists())
        finally:
            git(self.repo, "update-ref", "refs/remotes/origin/master", self.master)

    def test_duplicate_pass_proof_status_is_refused(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        evidence = self.evidence(before)
        proof = Path(json.loads(evidence.read_text())["names"][0]["head_pass"])
        proof.write_text(proof.read_text().replace('"status": "ok"', '"status": "FAILED", "status": "ok"'))
        result, refused = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence), shards=1, check=1)
        self.assertIn("duplicate rerun evidence field: status", result.stderr)
        self.assertFalse(refused.exists())

    def test_a_python_resume_cannot_carry_an_optimized_away_assertion_into_strict_checks(self):
        (self.repo / "scripts/check_demo.py").write_text("assert False, 'strict check must run'\n")
        git(self.repo, "commit", "-q", "-am", "Python optimization affects the verdict")
        _, before = self.drive(suite="python", env={"PYTHONOPTIMIZE": "1"}, check=0)
        result, refused = self.drive("--resume", str(before), suite="python", env={"PYTHONOPTIMIZE": "0"}, check=1)
        self.assertIn("previous inputs", result.stderr)
        self.assertFalse(refused.exists())

    def test_a_python_resume_refuses_changed_interpreter_flags(self):
        _, before = self.drive(suite="python", python_flags=("-O",), check=0)
        result, refused = self.drive("--resume", str(before), suite="python", env={"FAKE_PY_FAIL": "1"}, check=1)
        self.assertIn("previous inputs", result.stderr)
        self.assertFalse(refused.exists())

    def test_unreadable_register_never_becomes_unregistered_permission(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        evidence = self.evidence(before)
        result, refused = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence),
            "--flakes-ref", "refs/does-not-exist", shards=1, check=1)
        self.assertIn("git show failed", result.stderr)
        self.assertFalse(refused.exists())
        # A register read failure must neither grant permission nor consume it.
        self.drive("--resume", str(before), "--rerun-unregistered", str(evidence), shards=1, check=0)

    def test_a_changed_test_file_module_or_fixture_is_never_eligible(self):
        for path in ("src/cases.rs", "src/cases/helper.rs", "fixtures/data.sql"):
            with self.subTest(path=path):
                self.setUp()
                target = self.repo / path
                target.parent.mkdir(parents=True, exist_ok=True)
                with target.open("a") as out:
                    out.write("// changed\n")
                git(self.repo, "add", "-A")
                git(self.repo, "commit", "-q", "-m", "touch test scope")
                _, before = self.drive(fail=["a05"], shards=1, check=1)
                result, after = self.drive("--resume", str(before), "--rerun-unregistered",
                                           str(self.evidence(before)), shards=1, check=1)
                self.assertIn("PR diff touches", result.stderr)
                self.assertFalse(after.exists())

    def test_missing_empty_or_malformed_evidence_is_refused(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        path = self.runs / "bad-evidence.json"
        for body in (None, "", "{}", '{"version":1,"pr":"x","names":[]}'):
            with self.subTest(body=body):
                if body is not None:
                    path.write_text(body)
                result, after = self.drive("--resume", str(before), "--rerun-unregistered", str(path),
                                           shards=1, check=1)
                self.assertFalse(after.exists())
                self.assertIn("evidence", result.stderr)

    def test_a_stale_or_failed_pass_proof_refuses(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        for field, value in (("commit", "0" * 40), ("inputs", "other"), ("test", "a06"),
                             ("valid", False), ("status", "FAILED"), ("returncode", 1)):
            with self.subTest(field=field):
                path = self.evidence(before)
                entry = json.loads(path.read_text())["names"][0]
                proof_path = Path(entry["head_pass"])
                proof = json.loads(proof_path.read_text())
                proof[field] = value
                proof_path.write_text(json.dumps(proof))
                result, after = self.drive("--resume", str(before), "--rerun-unregistered", str(path),
                                           shards=1, check=1)
                self.assertIn("pass proof", result.stderr)
                self.assertFalse(after.exists())

    def test_a_proof_runs_the_exact_test_and_can_prove_a_separate_master_worktree(self):
        master_tree = Path(self.directory.name) / "master-proof"
        git(self.repo, "worktree", "add", "--detach", str(master_tree), self.master)
        proof_path = self.runs / "recorded-master.json"
        env = dict(os.environ, PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}",
                   FAKE_A=json.dumps(A_NAMES), FAKE_B=json.dumps(B_NAMES))
        command = [sys.executable, str(self.repo / "scripts/live-shards.py"), "proof",
                   "--worktree", str(master_tree), "--output", str(proof_path), "--name", "a05", *CARGO,
                   "--ignored"]
        result = subprocess.run(command, env=env, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("running 1 test", result.stdout)
        data = json.loads(proof_path.read_text())
        self.assertEqual((data["commit"], data["cargo"], data["test"], data["status"]),
                         (self.master, CARGO, "a05", "ok"))
        result = subprocess.run(command, env=env, text=True, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("already exists", result.stderr)
        failed = self.runs / "failed-proof.json"
        command[command.index(str(proof_path))] = str(failed)
        result = subprocess.run(command, env=dict(env, FAKE_FAIL='["a05"]'), text=True, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(json.loads(failed.read_text())["status"], "FAILED")

    def image_proof(self, *, worktree=None, env=None, check_args=None):
        type(self).counter += 1
        path = self.runs / f"image-proof-{self.counter}.json"
        process_env = {k: v for k, v in os.environ.items()
                       if not k.startswith(("PBPS_LIVE_", "PBPS_TEST_"))}
        process_env.update(PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}",
                           FAKE_A=json.dumps(A_NAMES), FAKE_B=json.dumps(B_NAMES),
                           FAKE_REQUIRE_IMAGES=json.dumps(RUNNER_IMAGES))
        process_env.update(env or {})
        result = subprocess.run([sys.executable, str(self.repo / "scripts/live-shards.py"), "proof",
            "--worktree", str(worktree or self.repo), "--output", str(path),
            *(check_args or ["--name", "a05", *CARGO, "--ignored"])],
            env=process_env, text=True, capture_output=True, timeout=30)
        return result, path

    def test_runner_dependent_proofs_match_gate_inputs_and_qualify_for_resume(self):
        expected = {"FAKE_REQUIRE_IMAGES": json.dumps(RUNNER_IMAGES)}
        _, before = self.drive(fail=["a05"], shards=1, env=expected, check=1)
        manifest = json.loads((before / "manifest.json").read_text())
        self.assertTrue(set(RUNNER_IMAGES).isdisjoint(manifest["inputs_env"]))
        evidence = self.evidence(before)
        data = json.loads(evidence.read_text())
        master_tree = self.runs / f"master-images-{self.counter}"
        git(self.repo, "worktree", "add", "--detach", str(master_tree), self.master)
        for label, worktree in (("master", master_tree), ("head", self.repo)):
            result, path = self.image_proof(worktree=worktree)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            proof = json.loads(path.read_text())
            self.assertEqual(proof["inputs"], manifest["inputs"])
            self.assertEqual(proof["status"], "ok")
            data["names"][0][label + "_pass"] = str(path)
        evidence.write_text(json.dumps(data))
        _, after = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence),
                              shards=1, env=expected, check=0)
        self.assertEqual(self.summary(after)["pg"]["union"], "exact")
        self.assertEqual(self.summary(after)["run"]["targeted"][0]["test"], "a05")

    def test_proof_defaults_come_from_the_proved_worktree_instead_of_shell_pin_variables(self):
        other = self.runs / f"other-images-{self.counter}"
        git(self.repo, "worktree", "add", "--detach", str(other), self.master)
        image = "example/another-tree@sha256:" + "3" * 64
        runner = other / "scripts/live-tests-pg.sh"
        runner.write_text(runner.read_text().replace(OLD_IMAGE, image))
        git(other, "commit", "-q", "-am", "different tree pin")
        result, path = self.image_proof(worktree=other, env={
            "OLD_IMAGE": "caller value", "IMAGE": "caller value",
            "FAKE_REQUIRE_IMAGES": json.dumps(dict(RUNNER_IMAGES, PBPS_TEST_PG_OLD_SCRATCH_IMAGE=image))})
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(json.loads(path.read_text())["tree"], git(other, "rev-parse", "HEAD^{tree}"))

    def test_explicit_image_overrides_match_the_runner_and_remain_caller_inputs(self):
        for value in ("example/override@sha256:" + "4" * 64, ""):
            with self.subTest(value=value):
                overrides = dict.fromkeys(RUNNER_IMAGES, value)
                expected = overrides if value else RUNNER_IMAGES
                env = dict(overrides, FAKE_REQUIRE_IMAGES=json.dumps(expected))
                _, before = self.drive(shards=1, env=env, check=0)
                result, path = self.image_proof(env=env)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                manifest = json.loads((before / "manifest.json").read_text())
                self.assertEqual(json.loads(path.read_text())["inputs"], manifest["inputs"])
                self.assertTrue(set(RUNNER_IMAGES).issubset(manifest["inputs_env"]))

    def test_a_proof_with_an_extra_caller_pbps_input_cannot_qualify_for_the_gate(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        result, path = self.image_proof(env={"PBPS_SOMETHING_NEW": "changed verdict"})
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertNotEqual(json.loads(path.read_text())["inputs"],
                            json.loads((before / "manifest.json").read_text())["inputs"])
        evidence = self.evidence(before)
        data = json.loads(evidence.read_text())
        data["names"][0]["head_pass"] = str(path)
        evidence.write_text(json.dumps(data))
        result, refused = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence),
                                     shards=1, check=1)
        self.assertIn("pass proof does not prove this exact isolated check", result.stderr)
        self.assertFalse(refused.exists())

    def test_an_unreadable_or_unrecognized_runner_default_refuses_before_the_proof_child(self):
        for name, script, pin in (("PBPS_TEST_PG_SCRATCH_IMAGE", "live-tests-pg.sh", "IMAGE"),
                                  ("PBPS_TEST_PG_OLD_SCRATCH_IMAGE", "live-tests-pg.sh", "OLD_IMAGE"),
                                  ("PBPS_TEST_DEV_IMAGE", "live-tests.sh", "IMAGE")):
            runner = self.repo / "scripts" / script
            original = runner.read_text()
            export = next(line for line in original.splitlines() if line.startswith(f"export {name}="))
            assignment = next(line for line in original.splitlines() if line.startswith(pin + "="))
            changes = {"missing script": None, "non-UTF8 script": b"\xff",
                       "ignored runner": original,
                       "missing pin": original.replace(assignment, ""),
                       "floating pin": original.replace(assignment, pin + "=floating:latest"),
                       "missing export": original.replace(export, ""),
                       "unknown default": original.replace(export, f"export {name}=${{{name}:-caller-default}}"),
                       "duplicate pin": original + assignment + "\n", "duplicate export": original + export + "\n"}
            if pin == "IMAGE":
                changes["symlink runner"] = original
            for kind, change in changes.items():
                with self.subTest(name=name, kind=kind):
                    head = git(self.repo, "rev-parse", "HEAD")
                    try:
                        if kind == "ignored runner":
                            with (self.repo / ".gitignore").open("a") as ignore:
                                ignore.write(f"scripts/{script}\n")
                            git(self.repo, "rm", "--cached", f"scripts/{script}")
                        elif kind == "symlink runner":
                            external = self.runs / f"external-runner-{self.counter}"
                            external.write_text(original)
                            runner.unlink()
                            runner.symlink_to(external)
                        elif change is None:
                            runner.unlink()
                        elif isinstance(change, bytes):
                            runner.write_bytes(change)
                        else:
                            runner.write_text(change)
                        git(self.repo, "add", "-A")
                        git(self.repo, "commit", "-q", "-m", "unrecognized runner default")
                        started = self.runs / f"unexpected-child-{self.counter}"
                        result, path = self.image_proof(env={name: "explicit override", "FAKE_STARTED": str(started)})
                        self.assertNotEqual(result.returncode, 0)
                        self.assertIn(name, result.stderr)
                        self.assertIn(script, result.stderr)
                        self.assertFalse(path.exists())
                        self.assertFalse(started.exists())
                    finally:
                        git(self.repo, "reset", "--hard", head)

    def recorded(self, *, master=None, head=None):
        """A stopped run and its evidence, with both passes recorded by `proof`
        under the extra environment given for each tree."""
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        evidence = self.evidence(before)
        data = json.loads(evidence.read_text())
        master_tree = self.runs / f"master-dirs-{self.counter}"
        git(self.repo, "worktree", "add", "--detach", str(master_tree), self.master)
        proofs = {}
        for label, worktree, env in (("master", master_tree, master), ("head", self.repo, head)):
            result, path = self.image_proof(worktree=worktree, env=env)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            data["names"][0][label + "_pass"] = str(path)
            proofs[label] = json.loads(path.read_text())
        evidence.write_text(json.dumps(data))
        return before, evidence, proofs

    def refused_evidence(self, before, evidence, message):
        result, after = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence),
                                   shards=1, check=1)
        self.assertIn(message, result.stderr)
        self.assertFalse(after.exists())
        self.assertFalse(self.trace.exists(), "refused evidence must execute no tests")
        return result

    def accepted_evidence(self, before, evidence):
        _, after = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence),
                              shards=1, check=0)
        self.assertEqual(self.summary(after)["pg"]["union"], "exact")

    def own_directory(self, name):
        path = self.runs / f"{name}-{self.counter}"
        path.mkdir()
        return path

    def proof_directory(self, base, tree):
        return Path(base).resolve() / "pbps-proof" / tree

    def own_directories(self, proofs, **bases):
        return [[str(self.proof_directory(bases[label], proofs[label]["tree"]))] for label in ("master", "head")]

    def test_proofs_in_one_target_directory_per_tree_are_accepted(self):
        # The caller's directory is the base: each tree builds into its own below it.
        master, head = self.own_directory("own-master"), self.own_directory("own-head")
        before, evidence, proofs = self.recorded(master={"CARGO_TARGET_DIR": str(master)},
                                                 head={"CARGO_TARGET_DIR": str(head)})
        self.assertEqual([proofs[label]["cargo_directories"] for label in ("master", "head")],
                         self.own_directories(proofs, master=master, head=head))
        self.accepted_evidence(before, evidence)

    def test_trees_given_one_base_directory_still_build_into_their_own(self):
        # The route of #3164 cannot arise: one `CARGO_TARGET_DIR` for both trees, or
        # one configured build directory, no longer puts two trees in one place.
        shared = self.own_directory("shared")
        before, evidence, proofs = self.recorded(
            master={"CARGO_TARGET_DIR": str(shared), "FAKE_BUILD_DIR": str(shared)},
            head={"CARGO_TARGET_DIR": str(shared), "FAKE_BUILD_DIR": str(shared)})
        self.assertNotEqual(proofs["master"]["tree"], proofs["head"]["tree"])
        self.assertEqual([proofs[label]["cargo_directories"] for label in ("master", "head")],
                         self.own_directories(proofs, master=shared, head=shared))
        self.accepted_evidence(before, evidence)

    def test_a_base_directory_reached_through_a_symlink_records_the_resolved_one(self):
        real = self.own_directory("real")
        link = self.runs / f"link-{self.counter}"
        link.symlink_to(real, target_is_directory=True)
        before, evidence, proofs = self.recorded(master={"CARGO_TARGET_DIR": str(real)},
                                                 head={"CARGO_TARGET_DIR": str(link)})
        self.assertEqual(proofs["head"]["cargo_directories"],
                         [str(self.proof_directory(real, proofs["head"]["tree"]))])
        self.accepted_evidence(before, evidence)

    def separated_build_directories(self, master, head):
        # `build.build-dir` can put the test executables outside the target directory.
        before, evidence, proofs = self.recorded(master=master, head=head)
        build = master["FAKE_BUILD_DIR"]
        for label in ("master", "head"):
            self.assertIn(str(self.proof_directory(build, proofs[label]["tree"])),
                          proofs[label]["cargo_directories"])
        self.accepted_evidence(before, evidence)

    def test_a_build_directory_configured_alike_is_still_separated_per_tree(self):
        build = str(self.own_directory("build"))
        self.separated_build_directories({"FAKE_BUILD_DIR": build}, {"FAKE_BUILD_DIR": build})

    def test_one_trees_build_directory_that_is_the_others_target_is_still_separated(self):
        build = str(self.own_directory("build"))
        self.separated_build_directories({"FAKE_BUILD_DIR": build},
                                         {"FAKE_BUILD_DIR": build, "CARGO_TARGET_DIR": build})

    def test_two_commits_of_one_tree_may_share_a_target_directory(self):
        git(self.repo, "reset", "-q", "--hard", self.master)
        git(self.repo, "commit", "-q", "--allow-empty", "-m", "the same tree")
        shared = {"CARGO_TARGET_DIR": str(self.own_directory("same-tree"))}
        before, evidence, proofs = self.recorded(master=shared, head=shared)
        self.assertNotEqual(proofs["master"]["commit"], proofs["head"]["commit"])
        self.assertEqual(proofs["master"]["tree"], proofs["head"]["tree"])
        self.assertEqual(proofs["master"]["cargo_directories"], proofs["head"]["cargo_directories"])
        self.accepted_evidence(before, evidence)

    def recorded_with(self, label, directories, *, base=None):
        """`recorded` proofs, then `label`'s directories replaced by `directories(trees)`."""
        before, evidence, proofs = self.recorded(**({"master": base, "head": base} if base else {}))
        trees = {name: proof["tree"] for name, proof in proofs.items()}
        path = Path(json.loads(evidence.read_text())["names"][0][label + "_pass"])
        proof = json.loads(path.read_text())
        proof["cargo_directories"] = directories(trees)
        path.write_text(json.dumps(proof))
        return before, evidence, trees

    def test_a_proof_in_a_directory_that_is_not_its_trees_own_is_refused(self):
        # #3164's route: a pair was refused for sharing a directory, the head proof
        # was recorded again elsewhere, and the master proof kept the formerly shared
        # one, which a third run may have built the head's tree into. The pair no
        # longer shares it, so only the proof's own name can refuse it.
        formerly_shared = str(self.own_directory("formerly-shared"))
        for label in ("master", "head"):
            with self.subTest(label=label):
                before, evidence, _ = self.recorded_with(label, lambda trees: [formerly_shared])
                result = self.refused_evidence(before, evidence, "its own tree's directory")
                self.assertIn(f"built into {formerly_shared}", result.stderr)
                self.assertIn("record the proof again with the current `live-shards.py proof`", result.stderr)
                self.assertNotIn("name the same Cargo directory", result.stderr)

    def test_a_proof_in_a_directory_named_for_another_tree_is_refused(self):
        base = {"CARGO_TARGET_DIR": str(self.own_directory("named"))}
        for label, other in (("master", "head"), ("head", "master")):
            with self.subTest(label=label):
                before, evidence, trees = self.recorded_with(
                    label, lambda trees: [str(self.proof_directory(base["CARGO_TARGET_DIR"], trees[other]))],
                    base=base)
                directory = str(self.proof_directory(base["CARGO_TARGET_DIR"], trees[other]))
                result = self.refused_evidence(before, evidence, f"built into {directory}")
                self.assertIn(f"pbps-proof/{trees[label]}", result.stderr)

    def test_one_of_several_recorded_directories_outside_the_trees_own_refuses_the_proof(self):
        base = {"CARGO_TARGET_DIR": str(self.own_directory("several"))}
        stray = str(self.own_directory("stray"))
        before, evidence, trees = self.recorded_with(
            "head", lambda trees: [str(self.proof_directory(base["CARGO_TARGET_DIR"], trees["head"])), stray],
            base=base)
        self.refused_evidence(before, evidence, f"built into {stray}")

    def test_a_directory_that_only_looks_like_the_trees_own_is_refused(self):
        # Only the adjacent components `pbps-proof/<tree>` name the tree's directory.
        base = self.own_directory("looks-like")
        for label in ("master", "head"):
            for shape in ("{tree}/pbps-proof", "pbps-proof-{tree}", "pbps-proof/{tree}x", "pbps-proof/x{tree}",
                          "pbps-proof/x/{tree}", "other/{tree}"):
                with self.subTest(label=label, shape=shape):
                    before, evidence, _ = self.recorded_with(
                        label, lambda trees: [str(base / shape.format(tree=trees[label]))])
                    self.refused_evidence(before, evidence, "its own tree's directory")

    def test_a_directory_nested_under_two_trees_names_is_still_refused_for_a_pair_sharing_it(self):
        # #3163's check holds beyond the per-tree name: a directory below both
        # `pbps-proof/<master tree>` and `pbps-proof/<head tree>` passes each proof's
        # own-name test, and two proofs of different trees naming it are still refused.
        base = self.own_directory("nested")
        def both(trees):
            return [str(base / "pbps-proof" / trees["master"] / "pbps-proof" / trees["head"])]
        before, evidence, proofs = self.recorded()
        data = json.loads(evidence.read_text())
        trees = {label: proof["tree"] for label, proof in proofs.items()}
        for label in ("master", "head"):
            path = Path(data["names"][0][label + "_pass"])
            proof = json.loads(path.read_text())
            proof["cargo_directories"] = both(trees)
            path.write_text(json.dumps(proof))
        result = self.refused_evidence(before, evidence, "name the same Cargo directory")
        self.assertIn(both(trees)[0], result.stderr)
        self.assertIn("one Cargo target (and build) directory per proved tree", result.stderr)

    def altered_proof(self, label, change, message):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        evidence = self.evidence(before)
        path = Path(json.loads(evidence.read_text())["names"][0][label + "_pass"])
        proof = json.loads(path.read_text())
        change(proof)
        path.write_text(json.dumps(proof))
        self.refused_evidence(before, evidence, message)

    def test_a_pass_proof_without_usable_cargo_directories_is_refused(self):
        absent = object()
        for label in ("master", "head"):
            for value in (absent, None, [], "/", {"/target": True}, [""], ["target"], ["/target", 7]):
                with self.subTest(label=label, value=value):
                    def change(proof):
                        if value is absent:
                            del proof["cargo_directories"]
                        else:
                            proof["cargo_directories"] = value
                    self.altered_proof(label, change, "does not name the Cargo directories")

    def test_an_old_version_pass_proof_is_refused(self):
        # The field is present, so only the version can refuse it.
        for label in ("master", "head"):
            for version in (1, 2, None, "3"):
                with self.subTest(label=label, version=version):
                    self.altered_proof(label, lambda proof: proof.update(version=version),
                                       "pass proof is not version 3; record it again")

    def test_a_version_2_proof_whose_directories_match_the_per_tree_name_is_refused(self):
        # An operator's shared `/cache` target gave the old master proof exactly
        # `<base>/pbps-proof/<master tree>`, so the path rule alone passes it; only
        # the version says the recorder never isolated the build.
        shared = self.own_directory("shared-v2")
        before, evidence, proofs = self.recorded(master={"CARGO_TARGET_DIR": str(shared)},
                                                 head={"CARGO_TARGET_DIR": str(shared)})
        data = json.loads(evidence.read_text())
        path = Path(data["names"][0]["master_pass"])
        proof = json.loads(path.read_text())
        self.assertEqual(proof["cargo_directories"], [str(self.proof_directory(shared, proofs["master"]["tree"]))])
        proof["version"] = 2
        path.write_text(json.dumps(proof))
        self.refused_evidence(before, evidence, "pass proof is not version 3; record it again")

    def test_a_version_3_proof_recorded_by_the_isolating_recorder_is_accepted(self):
        shared = self.own_directory("shared-v3")
        before, evidence, proofs = self.recorded(master={"CARGO_TARGET_DIR": str(shared)},
                                                 head={"CARGO_TARGET_DIR": str(shared)})
        self.assertEqual({proof["version"] for proof in proofs.values()}, {3})
        self.accepted_evidence(before, evidence)

    def test_every_kind_of_proof_builds_and_records_per_tree_directories(self):
        target, build = self.own_directory("reported-target"), self.own_directory("reported-build")
        link = self.runs / f"reported-link-{self.counter}"
        link.symlink_to(target, target_is_directory=True)
        env = {"CARGO_TARGET_DIR": str(link), "FAKE_BUILD_DIR": str(build)}
        tree = git(self.repo, "rev-parse", "HEAD^{tree}")
        own_target = str(self.proof_directory(target, tree))
        own_build = str(self.proof_directory(build, tree))
        for check_args in (None, ["--python", "scripts/check_demo.py"]):
            with self.subTest(check_args=check_args):
                seen = self.runs / f"cargo-env-{self.counter}-{'python' if check_args else 'test'}"
                result, path = self.image_proof(env=dict(env, FAKE_CARGO_ENV=str(seen)), check_args=check_args)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                proof = json.loads(path.read_text())
                self.assertEqual((proof["version"], proof["cargo_directories"]), (3, sorted([own_target, own_build])))
                # The child built where the proof says: the operator's directory is
                # the base, and the build directory Cargo reported is too.
                # It is told the spelling Cargo reported, a link included (#3510).
                self.assertEqual({tuple(json.loads(line).items()) for line in seen.read_text().splitlines()},
                                 {(("CARGO_TARGET_DIR", str(link / "pbps-proof" / tree)),
                                   ("CARGO_BUILD_BUILD_DIR", str(build.resolve() / "pbps-proof" / tree)))})
        # Cargo before 1.91 reports no build directory, so none is set for it, and
        # an unset target directory may not exist yet.
        unbuilt = self.runs / f"unbuilt-{self.counter}"
        seen = self.runs / f"cargo-env-old-{self.counter}"
        result, path = self.image_proof(env={"FAKE_NO_BUILD_DIR": "1", "FAKE_CARGO_ENV": str(seen),
                                             "CARGO_TARGET_DIR": str(unbuilt)})
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(json.loads(path.read_text())["cargo_directories"], [str(self.proof_directory(unbuilt, tree))])
        self.assertEqual(json.loads(seen.read_text()),
                         {"CARGO_TARGET_DIR": str(self.proof_directory(unbuilt, tree)), "CARGO_BUILD_BUILD_DIR": None})

    def test_a_target_with_braces_is_not_exported_as_a_build_directory_template(self):
        # Cargo reads `CARGO_TARGET_DIR` literally and `CARGO_BUILD_BUILD_DIR` as a
        # template: a build directory that follows the target is left to follow it.
        tree = git(self.repo, "rev-parse", "HEAD^{tree}")
        braced = self.own_directory("{literal}")
        for check_args in (None, ["--python", "scripts/check_demo.py"]):
            for stale in (False, True):
                with self.subTest(check_args=check_args, inherited_build_directory=stale):
                    seen = self.runs / f"braced-env-{self.counter}"
                    env = {"CARGO_TARGET_DIR": str(braced), "FAKE_CARGO_ENV": str(seen)}
                    if stale:
                        # An inherited value equal to the target would keep the old directory.
                        env["CARGO_BUILD_BUILD_DIR"] = str(self.own_directory("plain"))
                        env["CARGO_TARGET_DIR"] = env["CARGO_BUILD_BUILD_DIR"]
                    result, path = self.image_proof(env=env, check_args=check_args)
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    own = str(self.proof_directory(env["CARGO_TARGET_DIR"], tree))
                    self.assertEqual(json.loads(path.read_text())["cargo_directories"], [own])
                    self.assertEqual(json.loads(seen.read_text().splitlines()[0]),
                                     {"CARGO_TARGET_DIR": own, "CARGO_BUILD_BUILD_DIR": None})
        # Negative: a build directory configured on its own is still moved per tree and
        # recorded, whatever the target's name.
        build = self.own_directory("own-build")
        seen = self.runs / f"braced-own-build-{self.counter}"
        result, path = self.image_proof(env={"CARGO_TARGET_DIR": str(braced), "FAKE_BUILD_DIR": str(build),
                                             "FAKE_CARGO_ENV": str(seen)})
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        own_target, own_build = str(self.proof_directory(braced, tree)), str(self.proof_directory(build, tree))
        self.assertEqual(json.loads(path.read_text())["cargo_directories"], sorted([own_target, own_build]))
        self.assertEqual(json.loads(seen.read_text().splitlines()[0]),
                         {"CARGO_TARGET_DIR": own_target, "CARGO_BUILD_BUILD_DIR": own_build})

    def test_a_build_directory_through_a_brace_free_link_to_a_braced_path_is_told_as_spelled(self):
        # Cargo reads the build directory as a template. The link's resolved path has
        # a brace and fails there, so the child is told the spelling Cargo reported
        # and only the recorded, canonical path names the destination (#3510).
        tree = git(self.repo, "rev-parse", "HEAD^{tree}")
        braced = self.own_directory("{ssd}")
        (braced / "build").mkdir()
        link = self.runs / f"build-link-{self.counter}"
        link.symlink_to(braced / "build", target_is_directory=True)
        target = self.own_directory("link-target")
        for check_args in (None, ["--python", "scripts/check_demo.py"]):
            with self.subTest(check_args=check_args):
                seen = self.runs / f"link-env-{self.counter}"
                result, path = self.image_proof(env={"CARGO_TARGET_DIR": str(target), "FAKE_BUILD_DIR": str(link),
                                                     "FAKE_CARGO_ENV": str(seen)}, check_args=check_args)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                own_target = str(self.proof_directory(target, tree))
                own_build = str(self.proof_directory(braced / "build", tree))
                self.assertIn("{ssd}", own_build)
                self.assertEqual(json.loads(path.read_text())["cargo_directories"], sorted([own_target, own_build]))
                self.assertEqual(json.loads(seen.read_text().splitlines()[0]),
                                 {"CARGO_TARGET_DIR": own_target, "CARGO_BUILD_BUILD_DIR": str(link / "pbps-proof" / tree)})
        # Negative: the same link whose per-tree leaf is redirected is still refused
        # before any child runs, judged on the resolved path.
        other = self.own_directory("link-other")
        (other / "pbps-proof" / ("0" * 40)).mkdir(parents=True)
        (braced / "build" / "pbps-proof").mkdir()
        (braced / "build" / "pbps-proof" / tree).symlink_to(other / "pbps-proof" / ("0" * 40),
                                                            target_is_directory=True)
        seen = self.runs / f"link-redirect-env-{self.counter}"
        result, path = self.image_proof(env={"CARGO_TARGET_DIR": str(target), "FAKE_BUILD_DIR": str(link),
                                             "FAKE_CARGO_ENV": str(seen)})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("CARGO_BUILD_BUILD_DIR ", result.stderr)
        self.assertIn(f"pbps-proof/{tree}, this tree's own directory", result.stderr)
        self.assertNotIn("Traceback", result.stderr)
        self.assertFalse(path.exists())
        self.assertFalse(seen.exists(), "the child must not have run")

    def test_a_build_directory_that_resolves_to_a_braced_target_is_told_its_own_spelling(self):
        # Configured through a brace-free link to the very directory a braced target
        # names, the build directory does not follow the new target, so it is set. It
        # is set from its own spelling: the target's text is not a valid template.
        tree = git(self.repo, "rev-parse", "HEAD^{tree}")
        braced = self.own_directory("{ssd}") / "cache"
        braced.mkdir()
        link = self.runs / f"same-directory-link-{self.counter}"
        link.symlink_to(braced, target_is_directory=True)
        for check_args in (None, ["--python", "scripts/check_demo.py"]):
            with self.subTest(check_args=check_args):
                seen = self.runs / f"same-link-env-{self.counter}"
                result, path = self.image_proof(env={"CARGO_TARGET_DIR": str(braced), "FAKE_BUILD_DIR": str(link),
                                                     "FAKE_CARGO_ENV": str(seen)}, check_args=check_args)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                own = str(self.proof_directory(braced, tree))
                self.assertIn("{ssd}", own)
                self.assertEqual(json.loads(path.read_text())["cargo_directories"], [own])
                self.assertEqual(json.loads(seen.read_text().splitlines()[0]),
                                 {"CARGO_TARGET_DIR": own, "CARGO_BUILD_BUILD_DIR": str(link / "pbps-proof" / tree)})
        # Negative: a build directory configured with braces of its own is Cargo's
        # refusal, raised on the configuration itself, before any child runs.
        broken = self.own_directory("{configured}")
        seen = self.runs / f"same-link-refused-env-{self.counter}"
        result, path = self.image_proof(env={"CARGO_TARGET_DIR": str(braced), "FAKE_BUILD_DIR": str(broken),
                                             "FAKE_CARGO_ENV": str(seen)})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("cargo metadata failed", result.stderr)
        self.assertFalse(path.exists())
        self.assertFalse(seen.exists(), "the child must not have run")

    def test_a_build_directory_variable_a_cargo_without_one_ignores_is_not_checked(self):
        # Before 1.91 Cargo reports no build directory: an inherited variable moves
        # nothing, so it is removed and not held to the per-tree name.
        tree = git(self.repo, "rev-parse", "HEAD^{tree}")
        base = self.own_directory("old-cargo")
        seen = self.runs / f"old-cargo-env-{self.counter}"
        result, path = self.image_proof(env={"FAKE_NO_BUILD_DIR": "1", "CARGO_TARGET_DIR": str(base),
                                             "CARGO_BUILD_BUILD_DIR": str(self.own_directory("ignored")),
                                             "FAKE_CARGO_ENV": str(seen)})
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        own = str(self.proof_directory(base, tree))
        self.assertEqual(json.loads(path.read_text())["cargo_directories"], [own])
        self.assertEqual(json.loads(seen.read_text()), {"CARGO_TARGET_DIR": own, "CARGO_BUILD_BUILD_DIR": None})

    def test_a_build_directory_configured_to_the_target_path_is_set_and_a_braced_one_refused(self):
        # Configured to equal the target, it does not follow the new target, so it is
        # set, from its own spelling. Braces in a configured build directory are
        # Cargo's own refusal (measured on 1.100), raised before any child runs.
        tree = git(self.repo, "rev-parse", "HEAD^{tree}")
        base = self.own_directory("configured-equal")
        seen = self.runs / f"configured-equal-env-{self.counter}"
        result, path = self.image_proof(env={"CARGO_TARGET_DIR": str(base), "FAKE_BUILD_DIR": str(base),
                                             "FAKE_CARGO_ENV": str(seen)})
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        own = str(self.proof_directory(base, tree))
        self.assertEqual(json.loads(path.read_text())["cargo_directories"], [own])
        self.assertEqual(json.loads(seen.read_text().splitlines()[0]),
                         {"CARGO_TARGET_DIR": own, "CARGO_BUILD_BUILD_DIR": own})
        braced = self.own_directory("{configured-equal}")
        seen = self.runs / f"configured-braced-env-{self.counter}"
        result, path = self.image_proof(env={"CARGO_TARGET_DIR": str(braced), "FAKE_BUILD_DIR": str(braced),
                                             "FAKE_CARGO_ENV": str(seen)})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("cargo metadata failed", result.stderr)
        self.assertNotIn("Traceback", result.stderr)
        self.assertFalse(path.exists())
        self.assertFalse(seen.exists(), "the child must not have run")

    def test_a_redirected_per_tree_directory_is_refused_before_any_child_runs(self):
        # `pbps-proof/<A>` linked to `pbps-proof/<B>` would build A into B's directory,
        # which the evidence check after the build cannot undo.
        tree = git(self.repo, "rev-parse", "HEAD^{tree}")
        kinds = {"test": None, "python": ["--python", "scripts/check_demo.py"]}
        for kind, check_args in kinds.items():
            for variable in ("CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"):
                for redirect in ("leaf", "parent"):
                    with self.subTest(kind=kind, variable=variable, redirect=redirect):
                        base = self.own_directory("redirect-base")
                        other = self.own_directory("redirect-other")
                        if redirect == "leaf":
                            (base / "pbps-proof").mkdir()
                            (other / "pbps-proof" / ("0" * 40)).mkdir(parents=True)
                            (base / "pbps-proof" / tree).symlink_to(other / "pbps-proof" / ("0" * 40),
                                                                    target_is_directory=True)
                        else:
                            (base / "pbps-proof").symlink_to(other, target_is_directory=True)
                        seen = self.runs / f"redirect-env-{self.counter}"
                        env = {variable: str(base), "FAKE_CARGO_ENV": str(seen)}
                        if variable == "CARGO_BUILD_BUILD_DIR":
                            env["CARGO_TARGET_DIR"] = str(self.own_directory("redirect-target"))
                        result, path = self.image_proof(env=env, check_args=check_args)
                        self.assertNotEqual(result.returncode, 0)
                        self.assertIn(f"{variable} ", result.stderr)
                        self.assertIn(f"pbps-proof/{tree}, this tree's own directory", result.stderr)
                        self.assertNotIn("Traceback", result.stderr)
                        self.assertFalse(path.exists())
                        self.assertFalse(seen.exists(), "the child must not have run")
        # Negative: a base reached through a symlink resolves to its own directory.
        real = self.own_directory("redirect-real")
        link = self.runs / f"redirect-link-{self.counter}"
        link.symlink_to(real, target_is_directory=True)
        result, path = self.image_proof(env={"CARGO_TARGET_DIR": str(link)})
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(json.loads(path.read_text())["cargo_directories"],
                         [str(self.proof_directory(real, tree))])

    def test_the_per_tree_directory_leaves_the_inputs_digest_to_the_callers_environment(self):
        # The digest is what the gate's own run is compared against. A caller's build
        # directory is an input, as DEC-3106.1 says; the one `proof` adds is not.
        build = str(self.own_directory("digest-build"))
        _, before = self.drive(shards=1, env={"CARGO_BUILD_BUILD_DIR": build}, check=0)
        result, path = self.image_proof(env={"CARGO_BUILD_BUILD_DIR": build})
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(json.loads(path.read_text())["inputs"],
                         json.loads((before / "manifest.json").read_text())["inputs"])

    def test_a_proof_refuses_cargo_options_that_build_elsewhere(self):
        elsewhere = str(self.own_directory("elsewhere"))
        for option in (["--target-dir", elsewhere], [f"--target-dir={elsewhere}"],
                       ["--config", f"build.target-dir='{elsewhere}'"],
                       [f"--config=build.build-dir='{elsewhere}'"],
                       ["--manifest-path", str(self.repo / "Cargo.toml")]):
            with self.subTest(option=option):
                selector = [CARGO[0], *option, *CARGO[1:], "--ignored"]
                result, path = self.image_proof(check_args=["--name", "a05", *selector])
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("set it in the environment", result.stderr)
                self.assertNotIn("Traceback", result.stderr)
                self.assertFalse(path.exists())
        # Negative: an ordinary selector still records its proof.
        result, path = self.image_proof()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue(path.exists())

    def test_unreadable_cargo_metadata_records_no_proof(self):
        usable = str(self.own_directory("usable"))
        cases = [("", 101, "cargo metadata failed"),
                 (json.dumps({"target_directory": usable}), 101, "cargo metadata failed")]
        cases += [(body, 0, "no usable Cargo directories") for body in (
            "", "not json", "[]", "{}",
            *(json.dumps({"target_directory": value}) for value in ("", "target", None, 7)),
            *(json.dumps({"target_directory": usable, "build_directory": value}) for value in ("", None, 7)))]
        for body, code, message in cases:
            with self.subTest(body=body, code=code):
                result, path = self.image_proof(env={"FAKE_METADATA": body, "FAKE_METADATA_CODE": str(code)})
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)
                self.assertNotIn("Traceback", result.stderr)
                self.assertFalse(path.exists())

    def test_the_check_scope_and_tracking_evidence_are_required(self):
        _, before = self.drive(fail=["a05"], shards=1, check=1)
        for field, value in (("source", "fixtures/data.sql"), ("paths", []),
                             ("paths", ["src/cases.rs", "missing.sql"]), ("scope_review", ""),
                             ("issue", 0), ("master_pass", "missing-proof.json")):
            with self.subTest(field=field, value=value):
                path = self.evidence(before)
                data = json.loads(path.read_text())
                data["names"][0][field] = value
                path.write_text(json.dumps(data))
                _, after = self.drive("--resume", str(before), "--rerun-unregistered", str(path),
                                      shards=1, check=1)
                self.assertFalse(after.exists())

    def test_a_python_resume_refuses_changed_gate_context(self):
        context = {"EVENT": "pull_request", "BASE_SHA": self.master, "ProgramFiles": r"C:\Program Files"}
        _, before = self.drive(suite="python", env=context, check=0)
        # A changed outcome in the stub must not execute a previously proven check.
        context["FAKE_PY_FAIL"] = "1"
        _, carried = self.drive("--resume", str(before), suite="python", env=context, check=0)
        receipt, = (carried / "python/0").glob("*.json")
        row = json.loads(receipt.read_text())
        self.assertEqual(row["reported"], {})
        self.assertEqual(set(row["carried"]), {"scripts/check_demo.py"})
        for name, value in (("EVENT", "schedule"), ("BASE_SHA", "1" * 40),
                            ("ProgramFiles", r"D:\Program Files")):
            with self.subTest(name=name):
                result, refused = self.drive("--resume", str(before), suite="python",
                    env=dict(context, **{name: value}), check=1)
                self.assertIn("previous inputs", result.stderr)
                self.assertFalse(refused.exists())

    def test_a_python_check_reruns_once_as_a_whole_and_a_second_failure_blocks(self):
        for fails in (False, True):
            with self.subTest(fails=fails):
                # Distinct heads have distinct allowances.
                with (self.repo / "notes.md").open("a") as out:
                    out.write(str(fails) + "\n")
                git(self.repo, "commit", "-q", "-am", "next head")
                _, before = self.drive(suite="python", env={"FAKE_PY_FAIL": "1"}, check=1)
                evidence = self.evidence(before, "scripts/check_demo.py", python=True)
                _, after = self.drive("--resume", str(before), "--rerun-unregistered", str(evidence),
                    suite="python", env={"FAKE_PY_FAIL": str(int(fails))}, check=int(fails))
                self.assertEqual(self.summary(after)["python"]["union"], "exact")
                result, _ = self.drive("--resume", str(after), suite="python", check=int(fails))
                if fails:
                    self.assertIn("targeted rerun failed", result.stderr)


class FixtureProofs(Harness):
    """A proof of a live test runs it as a shard does (DEC-3088.1, DEC-3105.1).

    Both runners' set-up and the resolver fixtures script are the real ones; only
    their cargo calls, `docker`, `cargo` and the scripts that look inside a
    container are stand-ins.
    """

    SCRIPT = "scripts/resolver-mssql-fixtures.sh"
    RUNNER_OF = {"pg": "scripts/live-tests-pg.sh", "mssql": "scripts/live-tests.sh"}
    HOOK = "if [[ ${1:-} == --proof-command ]]; then\n    shift\n    exec \"$@\"\nfi\n"
    SETS = ("pg", "mssql", "mssql-express", "resolver-mssql")
    EXPRESS = "binding619::a_global_temporary_table_marks_one_instance_to_every_login_on_it"
    # The fixture kinds each set starts, as the names' last parts.
    KINDS = {"pg": ("pg", "pg16", "pg-scratch"), "mssql": ("mssql", "mssql-scratch"),
             "mssql-express": ("mssql", "mssql-express", "mssql-scratch"),
             "resolver-mssql": ("mssql", "mssql-scratch")}
    # One image variable a caller can export for each set.
    IMAGE_VARIABLE = {"pg": "PBPS_TEST_PG_SCRATCH_IMAGE", "mssql": "PBPS_TEST_DEV_IMAGE",
                      "mssql-express": "PBPS_TEST_DEV_IMAGE",
                      "resolver-mssql": "PBPS_TEST_RESOLVER_MSSQL_IMAGE"}
    OTHER_IMAGE = "example/another-server@sha256:" + "5" * 64

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        for name in (cls.SCRIPT, "scripts/live-sqlserver-start.sh"):
            shutil.copy(ROOT / name, cls.repo / name)
        for name in cls.RUNNER_OF.values():
            real = (ROOT / name).read_text()
            setup, hook, _ = real.partition(cls.HOOK)
            assert hook, name
            (cls.repo / name).write_text(setup + hook + 'cargo test -p demo --lib -- --ignored "$@"\n'
                'cargo test -p demo --test second -- --ignored "$@"\nexit "$live_test_status"\n')
        (cls.repo / "scripts/check-live-fixture.py").write_text(
            "import os, sys\nsys.exit(int(os.environ.get('FAKE_FIXTURE_REFUSE', '0')))\n")
        for name in ("install-pg-partman.sh", "live-pg-nondurable.sh", "fixtures/pg-history695/a.sql"):
            path = cls.repo / "scripts" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("# stand-in\n")
        (cls.repo / "src").mkdir()
        (cls.repo / "fixtures").mkdir()
        cls.names = [*A_NAMES, cls.EXPRESS]
        (cls.repo / "src/cases.rs").write_text(
            "\n".join(f"fn {n.split('::')[-1]}() {{}}" for n in cls.names) + "\n")
        (cls.repo / "fixtures/data.sql").write_text("SELECT 1;\n")
        git(cls.repo, "add", "-A")
        git(cls.repo, "commit", "-q", "-m", "live fixtures and a test module")
        cls.master = git(cls.repo, "rev-parse", "HEAD")
        git(cls.repo, "update-ref", "refs/remotes/origin/master", cls.master)
        cls.containers = Path(cls.directory.name) / "containers"
        cls.docker_log = Path(str(cls.containers) + ".log")
        (cls.bin / "docker").write_text(FAKE_DOCKER.replace("PYTHON", sys.executable)
                                        .replace("STATE", repr(str(cls.containers))))

    evidence = IndependentFailures.evidence

    def setUp(self):
        IndependentFailures.setUp(self)
        self.reset_docker()

    def reset_docker(self):
        shutil.rmtree(self.containers, ignore_errors=True)
        self.containers.mkdir()
        self.docker_log.unlink(missing_ok=True)

    def drive(self, *options, **settings):
        result, output = super().drive(*options, **settings)
        self.last_error = result.stderr
        return result, output

    def gate(self, selected, *options, check, env=None, **settings):
        self.reset_docker()
        return self.drive(*options, suite="pg" if selected == "pg" else "mssql", shards=1,
                          a_names=self.names, env=env, check=check, **settings)[1]

    def proof(self, selected, *, name="a05", worktree=None, env=None, check_args=None):
        type(self).counter += 1
        path = self.runs / f"fixture-proof-{self.counter}.json"
        self.seen = self.runs / f"fixture-env-{self.counter}.jsonl"
        process_env = {k: v for k, v in os.environ.items()
                       if not k.startswith(("PBPS_LIVE_", "PBPS_TEST_"))}
        process_env.update(PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}",
                           FAKE_A=json.dumps(self.names), FAKE_B=json.dumps(B_NAMES),
                           FAKE_DUMP_ENV=str(self.seen))
        process_env.update(env or {})
        self.docker_log.unlink(missing_ok=True)
        result = subprocess.run([sys.executable, str(self.repo / "scripts/live-shards.py"), "proof",
            "--worktree", str(worktree or self.repo), "--output", str(path),
            *(["--fixtures", selected] if selected else []),
            *(check_args or ["--name", name, *CARGO, "--ignored"])],
            env=process_env, text=True, capture_output=True, timeout=60)
        return result, path

    def passed(self, result, path):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        proof = json.loads(path.read_text())
        self.assertEqual(proof["status"], "ok")
        return proof

    def refused(self, result, path, message):
        """Refused before any server, test or proof."""
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(message, result.stderr)
        self.assertNotIn("Traceback", result.stderr)
        self.assertFalse(self.docker_log.exists())
        self.assertFalse(self.seen.exists())
        self.assertFalse(path.exists())

    def variables(self, path, name):
        """The connection and image variables the runs of one dump gave their tests."""
        rows = [json.loads(line) for line in path.read_text().splitlines()]
        assigned = {k for fixtures in self.shards.FIXTURES.values() for row in fixtures for k in row[:2]}
        # Container names differ by owner; everything else a test connects with must not.
        values = [{k: v for k, v in row.items() if k not in assigned and not k.endswith("_CONTAINER")}
                  for row in rows]
        self.assertTrue(values and all(v == values[0] for v in values), (name, values))
        return values[0]

    def docker_calls(self, verb):
        if not self.docker_log.exists():
            return []
        return [c for c in map(json.loads, self.docker_log.read_text().splitlines()) if c[0] == verb]

    def started(self):
        return {c[c.index("--name") + 1]: c[-1] for c in self.docker_calls("run")}

    def assertOwned(self, selected, names, prefix="pbps-proof"):
        """One proof's default names: its process id, shard zero, this set's kinds."""
        pattern = re.compile(re.escape(prefix) + r"([0-9]+)-s0-(.+)")
        matches = [pattern.fullmatch(n) for n in names]
        self.assertTrue(all(matches), names)
        self.assertEqual(sorted(m[2] for m in matches), sorted(self.KINDS[selected]), names)
        self.assertEqual(len({m[1] for m in matches}), 1, names)

    def remaining(self):
        return sorted(p.name for p in self.containers.iterdir())

    def server(self, selected, port):
        if selected == "pg":
            return f"host=localhost port={port} user=postgres password=Pbps!Test12345 dbname=pbps_test sslmode=disable"
        return f"Server=localhost,{port};User Id=sa;Password=Pbps!Test12345;TrustServerCertificate=true"

    def pin(self, name, variable):
        return re.search(rf"^{variable}=(.+)$", (ROOT / name).read_text(), re.MULTILINE)[1]

    def expected(self, selected):
        """What a test of this set connects with, on shard zero's default ports."""
        if selected == "pg":
            current, old = (self.pin(self.RUNNER_OF["pg"], v) for v in ("IMAGE", "OLD_IMAGE"))
            return {"PBPS_TEST_PG_DB": self.server(selected, 27320),
                    "PBPS_TEST_PG_OLD_DB": self.server(selected, 27321),
                    "PBPS_TEST_PG_SCRATCH_DB": self.server(selected, 27322),
                    "PBPS_TEST_PG_SCRATCH_IMAGE": current, "PBPS_TEST_PG_OLD_SCRATCH_IMAGE": old,
                    # `proof` supplies the three image defaults to every child (DEC-2749.1).
                    "PBPS_TEST_DEV_IMAGE": self.pin(self.RUNNER_OF["mssql"], "IMAGE")}
        values = {"PBPS_TEST_DB": self.server(selected, 26330),
                  "PBPS_TEST_MSSQL_SCRATCH_DB": self.server(selected, 26332),
                  "PBPS_TEST_RESOLVER_MSSQL_IMAGE": self.pin(self.SCRIPT, "PBPS_RM_IMAGE"),
                  "PBPS_TEST_DEV_IMAGE": self.pin(self.RUNNER_OF["mssql"], "IMAGE"),
                  "PBPS_TEST_PG_SCRATCH_IMAGE": self.pin(self.RUNNER_OF["pg"], "IMAGE"),
                  "PBPS_TEST_PG_OLD_SCRATCH_IMAGE": self.pin(self.RUNNER_OF["pg"], "OLD_IMAGE")}
        if selected == "mssql-express":
            values["PBPS_TEST_EXPRESS_DB"] = self.server(selected, 26331)
        return values

    def test_a_fixture_backed_proof_is_accepted_by_the_resume(self):
        for selected in self.SETS:
            with self.subTest(selected=selected):
                name = self.EXPRESS if selected == "mssql-express" else "a05"
                with (self.repo / "notes.md").open("a") as out:
                    out.write(selected + "\n")
                # Distinct heads have distinct targeted-rerun allowances.
                git(self.repo, "commit", "-q", "-am", f"head for {selected}")
                gate_saw = self.runs / f"gate-env-{selected}-{self.counter}.jsonl"
                before = self.gate(selected, fail=[name], check=1, env={"FAKE_DUMP_ENV": str(gate_saw)})
                manifest = json.loads((before / "manifest.json").read_text())
                evidence = self.evidence(before, name)
                data = json.loads(evidence.read_text())
                master_tree = self.runs / f"master-{selected}-{self.counter}"
                git(self.repo, "worktree", "add", "--detach", str(master_tree), self.master)
                # The gate's shard zero also has Express, which another shard's test does not see.
                shard = self.variables(gate_saw, "gate")
                if selected in ("mssql", "resolver-mssql"):
                    del shard["PBPS_TEST_EXPRESS_DB"]
                for label, worktree in (("master", master_tree), ("head", self.repo)):
                    self.reset_docker()
                    result, path = self.proof(selected, name=name, worktree=worktree)
                    proof = self.passed(result, path)
                    self.assertEqual(proof["inputs"], manifest["inputs"])
                    seen = self.variables(self.seen, selected)
                    expected = self.expected(selected)
                    self.assertEqual(seen, expected)
                    # What the gate's own test saw, plus the defaults only `proof` adds.
                    self.assertEqual({k: seen[k] for k in shard}, shard)
                    started = self.started()
                    self.assertOwned(selected, started)
                    if selected == "pg":
                        row = json.loads(self.seen.read_text())
                        for variable, kind in (("PBPS_TEST_PG_CONTAINER", "-pg"), ("PBPS_TEST_PG_OLD_CONTAINER", "-pg16")):
                            self.assertIn(row[variable], started)
                            self.assertTrue(row[variable].endswith("s0" + kind), row)
                    self.assertEqual(self.remaining(), [])
                    data["names"][0][label + "_pass"] = str(path)
                evidence.write_text(json.dumps(data))
                after = self.gate(selected, "--resume", str(before), "--rerun-unregistered",
                                  str(evidence), check=0)
                suite = "pg" if selected == "pg" else "mssql"
                self.assertEqual(self.summary(after)[suite]["union"], "exact")
                self.assertEqual(self.summary(after)["run"]["targeted"][0]["test"], name)

    def refused_by_the_resume(self, selected, before, path):
        evidence = self.evidence(before)
        data = json.loads(evidence.read_text())
        data["names"][0]["head_pass"] = str(path)
        evidence.write_text(json.dumps(data))
        after = self.gate(selected, "--resume", str(before), "--rerun-unregistered", str(evidence), check=1)
        self.assertIn("pass proof does not prove this exact isolated check", self.last_error)
        self.assertFalse(after.exists())

    def test_a_proof_under_a_different_image_is_refused(self):
        for selected in self.SETS:
            with self.subTest(selected=selected):
                before = self.gate(selected, fail=["a05"], check=1)
                # A caller's image marks the proof as taken in another environment,
                # even where the fixtures then override it, as in a shard.
                result, path = self.proof(selected, env={self.IMAGE_VARIABLE[selected]: self.OTHER_IMAGE})
                self.passed(result, path)
                self.refused_by_the_resume(selected, before, path)
                # A tree that pins another image is another tree.
                other = self.runs / f"other-{selected}-{self.counter}"
                git(self.repo, "worktree", "add", "--detach", str(other), "HEAD")
                script = self.SCRIPT if selected == "resolver-mssql" else self.RUNNER_OF[
                    "pg" if selected == "pg" else "mssql"]
                pins = ("PBPS_RM_IMAGE",) if selected == "resolver-mssql" else ("IMAGE",)
                text = (other / script).read_text()
                for variable in pins:
                    text, count = re.subn(rf"^{variable}=.+$", f"{variable}={self.OTHER_IMAGE}", text,
                                          flags=re.MULTILINE)
                    self.assertEqual(count, 1)
                (other / script).write_text(text)
                git(other, "commit", "-q", "-am", "another image")
                result, path = self.proof(selected, worktree=other)
                self.passed(result, path)
                self.assertIn(self.OTHER_IMAGE, self.started().values())
                self.refused_by_the_resume(selected, before, path)

    def test_connection_variables_exported_by_hand_still_change_the_inputs(self):
        for selected in ("pg", "mssql-express"):
            before = self.gate(selected, fail=["a05"], check=1)
            for name, value in self.expected(selected).items():
                if not name.endswith("_DB"):
                    continue
                with self.subTest(selected=selected, name=name):
                    result, path = self.proof(selected, env={name: value})
                    self.passed(result, path)
                    self.refused_by_the_resume(selected, before, path)
            # An operator's own servers, exported by hand instead of the option (#3088).
            with self.subTest(selected=selected, option=None):
                result, path = self.proof(None, env=self.expected(selected))
                self.passed(result, path)
                self.refused_by_the_resume(selected, before, path)

    def test_without_the_fixtures_no_server_is_started_and_no_connection_is_given(self):
        result, path = self.proof(None)
        self.passed(result, path)
        self.assertFalse(self.docker_log.exists())
        self.assertFalse([k for k in self.variables(self.seen, None) if k.endswith("_DB")])

    def test_an_express_test_is_proved_only_with_the_express_fixture(self):
        self.assertIn(self.EXPRESS, self.shards.EXPRESS_TESTS)
        for selected in (None, "pg", "mssql", "resolver-mssql"):
            for name in sorted(self.shards.EXPRESS_TESTS):
                with self.subTest(selected=selected, name=name):
                    self.refused(*self.proof(selected, name=name), "prove it with --fixtures mssql-express")

    def test_an_unknown_fixture_set_is_refused(self):
        for selected in ("mysql", "express", "pg16", "mssql-scratch"):
            with self.subTest(selected=selected):
                self.refused(*self.proof(selected), "invalid choice")

    def test_a_whole_check_proof_refuses_every_fixture_set(self):
        for selected in self.SETS:
            for check_args in (["--cargo-check"], ["--python", "scripts/check-live-fixture.py"]):
                with self.subTest(selected=selected, check_args=check_args):
                    self.refused(*self.proof(selected, check_args=check_args),
                                 "--fixtures serves one exact Rust test")

    def test_a_tree_whose_runner_has_no_proof_entry_is_refused_before_its_suite_runs(self):
        # Such a runner would take the check for libtest arguments and go on through its suite.
        for runner in self.RUNNER_OF.values():
            path = self.repo / runner
            path.write_text(path.read_text().replace(self.HOOK, ""))
        git(self.repo, "commit", "-q", "-am", "runners from before the proof entry")
        for selected in ("pg", "mssql", "mssql-express"):
            with self.subTest(selected=selected):
                self.refused(*self.proof(selected), "has no --proof-command entry")
        # The resolver script alone needs no runner entry.
        self.passed(*self.proof("resolver-mssql"))

    def test_a_fixture_that_does_not_start_runs_no_test_and_leaves_no_container(self):
        for selected in self.SETS:
            with self.subTest(selected=selected):
                result, path = self.proof(selected, env={"FAKE_FIXTURE_REFUSE": "1"})
                self.assertNotEqual(result.returncode, 0)
                proof = json.loads(path.read_text())
                self.assertEqual((proof["status"], proof["valid"]), ("FAILED", False))
                self.assertTrue(self.started())
                self.assertFalse(self.seen.exists())
                self.assertEqual(self.remaining(), [])

    def test_a_missing_resolver_script_runs_no_test(self):
        git(self.repo, "rm", "-q", self.SCRIPT)
        git(self.repo, "commit", "-q", "-m", "no resolver fixtures here")
        result, path = self.proof("resolver-mssql")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(json.loads(path.read_text())["status"], "FAILED")
        self.assertFalse(self.seen.exists())

    def test_a_failed_test_is_recorded_and_its_fixtures_are_removed(self):
        for selected in self.SETS:
            with self.subTest(selected=selected):
                result, path = self.proof(selected, env={"FAKE_FAIL": '["a05"]'})
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(json.loads(path.read_text())["status"], "FAILED")
                self.assertOwned(selected, self.started())
                self.assertEqual(self.remaining(), [])

    def test_an_interrupted_proof_removes_its_fixtures_and_records_nothing(self):
        for selected in self.SETS:
            for signum in (signal.SIGINT, signal.SIGTERM):
                with self.subTest(selected=selected, signum=signum):
                    result, path = self.proof(selected, env={"FAKE_SIGNAL_PARENT": str(int(signum))})
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("fixture run interrupted", result.stderr)
                    self.assertOwned(selected, self.started())
                    self.assertEqual(self.remaining(), [])
                    self.assertFalse(path.exists())

    def test_two_proofs_never_share_a_container_name_even_under_one_prefix_or_name(self):
        # Another proof's servers under the same prefix or names, or under an older
        # driver's fixed names: none is reused or removed (draft review rounds 1, 2).
        for selected in self.SETS:
            variables = [row[0] for row in self.shards.FIXTURES["pg" if selected == "pg" else "mssql"]
                         if row[2] in self.KINDS[selected]]
            for env in ({}, {"PBPS_LIVE_PREFIX": "pbps-proof"}, dict.fromkeys(variables[:1], "mine"),
                        {v: f"mine{i}" for i, v in enumerate(variables)}):
                with self.subTest(selected=selected, env=env):
                    self.reset_docker()
                    others = sorted(["pbps-proof1-s0-pg", "pbps-proof1-s0-mssql", "pbps-proofs0-mssql",
                                     "mine", "mine-s0", "mine0-s0", "mine0-s0-scratch", "mine1-s0"])
                    for name in others:
                        (self.containers / name).write_text("another owner")
                    runs = []
                    for _ in range(2):
                        self.passed(*self.proof(selected, env=env))
                        names = set(self.started())
                        self.assertEqual(len(names), len(self.KINDS[selected]), names)
                        self.assertFalse(names & set(others), names)
                        self.assertFalse({c[-1] for c in self.docker_calls("rm")} - names)
                        runs.append(names)
                    self.assertFalse(runs[0] & runs[1])
                    self.assertEqual(self.remaining(), others)

    def test_an_inherited_name_cannot_point_the_proof_at_another_container(self):
        for selected in self.SETS:
            with self.subTest(selected=selected):
                self.reset_docker()
                (self.containers / "unrelated").write_text("another owner")
                self.passed(*self.proof(selected, env={"NAME": "unrelated"}))
                self.assertOwned(selected, self.started())
                used = {c[2] if c[1] == "-i" else c[1] for c in self.docker_calls("exec")}
                self.assertLessEqual(used, set(self.started()))
                self.assertEqual(self.remaining(), ["unrelated"])

    def test_caller_chosen_fixture_names_and_ports_do_not_change_the_inputs(self):
        for selected, ports, env in (
                ("pg", (26350, 26351, 26352), {"PBPS_TEST_PG_NAME": "mine", "PBPS_TEST_PG_PORT": "26350",
                    "PBPS_TEST_PG_OLD_PORT": "26351", "PBPS_TEST_PG_SCRATCH_PORT": "26352"}),
                ("mssql", (26350, 26352), {"PBPS_TEST_MSSQL_NAME": "mine", "PBPS_TEST_PORT": "26350",
                    "PBPS_TEST_MSSQL_SCRATCH_PORT": "26352"})):
            with self.subTest(selected=selected):
                before = self.gate(selected, check=0)
                result, path = self.proof(selected, env=env)
                proof = self.passed(result, path)
                self.assertEqual(proof["inputs"], json.loads((before / "manifest.json").read_text())["inputs"])
                published = sorted(c[c.index("-p") + 1].split(":")[-2] for c in self.docker_calls("run"))
                self.assertEqual(published, sorted(map(str, ports)))
                self.assertTrue(any(n.startswith("mine-") for n in self.started()), self.started())
                self.assertEqual(self.remaining(), [])

    def test_a_port_only_the_unused_express_fixture_would_take_is_allowed(self):
        # A set without Express starts none, so the Express default port must
        # not refuse a primary moved onto it (draft review round 3).
        for selected in ("mssql", "resolver-mssql"):
            with self.subTest(selected=selected):
                self.passed(*self.proof(selected, env={"PBPS_TEST_PORT": "26331"}))
                self.assertEqual(self.remaining(), [])
        self.refused(*self.proof("mssql-express", env={"PBPS_TEST_PORT": "26331"}), "fixture ports collide")

    def test_each_runners_proof_entry_follows_every_export_and_precedes_every_test(self):
        # An export below the entry, or a test above it, would let a proof and a shard differ.
        for name in self.RUNNER_OF.values():
            with self.subTest(runner=name):
                before, hook, after = (ROOT / name).read_text().partition(self.HOOK)
                self.assertTrue(hook, name)
                self.assertNotRegex(after, r"(?m)^\s*(export|unset) ")
                self.assertNotRegex(before, r"(?m)^\s*(PBPS_LIVE_PINNED=1 )?(cargo (test|run)|python3 scripts/live-transport)")
                self.assertRegex(before, r"(?m)^\s*export PBPS_TEST_")
                self.assertRegex(after, r"(?m)^cargo test ")

    def test_a_pr_that_changes_what_a_proofs_fixtures_read_cannot_compare_two_servers(self):
        for name in (self.SCRIPT, "scripts/live-sqlserver-start.sh", "scripts/fixtures/pg-history695/a.sql"):
            with self.subTest(name=name):
                git(self.repo, "reset", "-q", "--hard", self.master)
                path = self.repo / name
                path.write_text(path.read_text() + "# changed by the PR\n")
                git(self.repo, "commit", "-q", "-am", f"touch {name}")
                before = self.gate("mssql", fail=["a05"], check=1)
                # The evidence's reviewed scope omits the file; the driver adds it.
                after = self.gate("mssql", "--resume", str(before), "--rerun-unregistered",
                                  str(self.evidence(before)), check=1)
                self.assertIn("PR diff touches", self.last_error)
                self.assertIn(name, self.last_error)
                self.assertFalse(after.exists())

    def test_a_proofs_test_group_is_drained_before_its_leader_is_reaped(self):
        # Reaping first frees the group id, and the cleanup's signal could
        # then reach a reused one (draft review round 3).
        seen = []
        with self.shards.FixtureRun(()) as fixtures:
            def settle(process):
                seen.append(process.returncode)
                fixtures.settle(process)
            ran = self.shards.run_tests(
                [sys.executable, "-c", "print('running 0 tests')"], [],
                start=fixtures.start, settle=settle)
            self.assertEqual(seen, [None])
            self.assertEqual(fixtures.processes, [])
        self.assertEqual(ran[1], 0)


# Named by a script of the live closure, yet no live run reads the head's copy,
# so it is not a runner input and the walk does not go on from it.
NOT_RUNNER_INPUTS = {
    "scripts/known-flakes.json": "read from `--flakes-ref` (default origin/master), never from the head",
    "scripts/ignored_test_inventory.py": "imported only for the `python` and `cargo` suites and the register check",
    "scripts/ci_release_scope.py": "imported only by known_flakes.changed_since, which only the register check calls",
}


LIST_DECLARATION = re.compile(r"^(RUNNER_INPUTS|SHARED_INPUTS) = \(.*?\)$", re.DOTALL | re.MULTILINE)


def live_reads(root):
    """Every file under `root`/scripts that the two live runners lead to.

    A file counts wherever its name is written outside a comment line (after
    `source`, `python3` or `<`, below `$(dirname ...)`, in `with_name(...)`) and
    as a Python import. A `.sh` or `.py` file is followed. A directory under
    `fixtures/` is one input. A name assembled from variables is invisible here."""
    scripts = root / "scripts"
    names = [path.relative_to(scripts).as_posix() for pattern in ("*", "fixtures/*")
             for path in scripts.glob(pattern) if path.name not in ("fixtures", "__pycache__")]
    queue = ["live-tests.sh", "live-tests-pg.sh"]
    found = {"scripts/" + name for name in queue}
    while queue:
        lines = (scripts / queue.pop()).read_text(encoding="utf-8").splitlines()
        code = "\n".join(line for line in lines if not line.lstrip().startswith("#"))
        # The lists this walk checks name every input; were they read as code,
        # each entry would vouch for itself and a lost read could never show.
        code = LIST_DECLARATION.sub("", code)
        for name in names:
            written = re.search(rf"(?<![\w.-]){re.escape(name)}(?![\w-])", code)
            imported = name.endswith(".py") and re.search(
                rf"^\s*(import|from) {re.escape(name[:-3])}\b", code, re.MULTILINE)
            if (written or imported) and "scripts/" + name not in found:
                found.add("scripts/" + name)
                if "scripts/" + name not in NOT_RUNNER_INPUTS and name.endswith((".sh", ".py")):
                    queue.append(name)
    return found


class RunnerInputs(ClearOfMidnight):
    """`RUNNER_INPUTS` is what the live runners read, no less and no more (DEC-3105.1, DEC-3177.1)."""

    RERUN = load_shards(ROOT / "scripts/live-shards.py").RERUN

    def unlisted(self, root):
        return sorted(live_reads(root) - set(self.RERUN.RUNNER_INPUTS) - set(NOT_RUNNER_INPUTS))

    def test_every_file_a_live_run_reads_is_a_listed_runner_input(self):
        self.assertEqual(self.unlisted(ROOT), [])

    def test_no_listed_input_or_exclusion_has_lost_its_reader(self):
        found = live_reads(ROOT)
        self.assertEqual(sorted(set(self.RERUN.RUNNER_INPUTS) - found), [])
        self.assertEqual(sorted(set(NOT_RUNNER_INPUTS) - found), [])
        self.assertEqual(sorted(set(NOT_RUNNER_INPUTS) & set(self.RERUN.RUNNER_INPUTS)), [])

    def test_a_read_that_is_gone_is_found_though_the_file_and_its_entry_stay(self):
        # Negative: the file stays in the tree and in `RUNNER_INPUTS`; only its
        # one real reader stops naming it, and the list alone must not count.
        with tempfile.TemporaryDirectory(prefix="pbps-reads-") as directory:
            scripts = Path(directory) / "scripts"
            shutil.copytree(ROOT / "scripts", scripts, ignore=shutil.ignore_patterns("__pycache__"))
            self.assertIn("scripts/compatibility-matrix.json", live_reads(Path(directory)))
            reader = scripts / "check-live-fixture.py"
            text = reader.read_text()
            self.assertIn('with_name("compatibility-matrix.json")', text)
            reader.write_text(text.replace('with_name("compatibility-matrix.json")', 'with_name("x")'))
            self.assertIn("compatibility-matrix.json", (scripts / "gate_rerun.py").read_text())
            self.assertNotIn("scripts/compatibility-matrix.json", live_reads(Path(directory)))

    def test_every_runner_input_is_a_shared_gate_input(self):
        self.assertLessEqual(set(self.RERUN.RUNNER_INPUTS), set(self.RERUN.SHARED_INPUTS))

    def test_a_new_read_that_is_not_listed_is_found_in_every_shape(self):
        with tempfile.TemporaryDirectory(prefix="pbps-reads-") as directory:
            scripts = Path(directory) / "scripts"
            shutil.copytree(ROOT / "scripts", scripts, ignore=shutil.ignore_patterns("__pycache__"))
            self.assertEqual(self.unlisted(Path(directory)), [])
            added = {"new-source.sh": "cat scripts/new-deeper.yaml\n", "new-deeper.yaml": "",
                     "new_tool.py": "import new_module\n", "new_module.py": 'Path(__file__).with_name("new.toml")\n',
                     "new.toml": "", "new-stdin.sql": "", "fixtures/new-set/a.sql": "",
                     "new-unread.sh": "", "new-commented.sh": ""}
            for name, text in added.items():
                (scripts / name).parent.mkdir(parents=True, exist_ok=True)
                (scripts / name).write_text(text)
            runner = scripts / "live-tests-pg.sh"
            runner.write_text(runner.read_text() + 'source scripts/new-source.sh\n'
                'python3 scripts/new_tool.py\ndocker exec -i x psql < scripts/new-stdin.sql\n'
                'docker cp "$(dirname -- "${BASH_SOURCE[0]}")/fixtures/new-set/." x:/tmp\n'
                '# scripts/new-commented.sh\n')
            self.assertEqual(self.unlisted(Path(directory)), sorted(
                "scripts/" + name for name in ("new-source.sh", "new-deeper.yaml", "new_tool.py", "new_module.py",
                                               "new.toml", "new-stdin.sql", "fixtures/new-set")))


class WholeCargoChecks(Harness):
    """The #2680 failure is one whole-step obligation (DEC-2698.1)."""

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        (cls.repo / "src").mkdir()
        (cls.repo / "fixtures").mkdir()
        (cls.repo / "src/cases.rs").write_text("fn recovery() {}\n")
        (cls.repo / "fixtures/data.sql").write_text("SELECT 1;\n")
        (cls.repo / ".github/workflows").mkdir(parents=True)
        (cls.repo / ".github/workflows/ci.yml").write_text(
            "jobs:\n  quick:\n    steps:\n      - run: cargo test --workspace --all-targets\n")
        git(cls.repo, "add", "-A")
        git(cls.repo, "commit", "-q", "-m", "whole Cargo check and recovery source")
        cls.master = git(cls.repo, "rev-parse", "HEAD")
        git(cls.repo, "update-ref", "refs/remotes/origin/master", cls.master)
        cls.master_copy = cls.repo.parent / "master"
        git(cls.repo, "worktree", "add", "--detach", str(cls.master_copy), cls.master)

    setUp = IndependentFailures.setUp

    def cargo_run(self, *options, failing=False, interrupted=False, **kwargs):
        return self.drive("--suite", "cargo", *options, suite="pg", shards=1,
            env={"FAKE_CARGO_FAIL": str(int(failing)), **({"FAKE_CARGO_KILL": "1"} if interrupted else {}),
                 **kwargs.pop("env", {})}, **kwargs)

    def evidence(self, output):
        selector = self.shards.RERUN.cargo_check(self.repo)
        name = self.shards.RERUN.CARGO_CHECK
        proofs = {}
        for label, worktree in (("master", self.master_copy), ("head", self.repo)):
            path = self.runs / f"cargo-proof-{label}-{self.counter}.json"
            result = subprocess.run([sys.executable, str(self.repo / "scripts/live-shards.py"),
                "proof", "--cargo-check", "--worktree", str(worktree), "--output", str(path)],
                env=dict(os.environ, PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}"),
                text=True, capture_output=True, timeout=60)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            proof = json.loads(path.read_text())
            self.assertEqual(proof["cargo"], selector)
            self.assertEqual(proof["inputs"], json.loads((output / "manifest.json").read_text())["inputs"])
            proofs[label] = str(path)
        path = self.runs / f"cargo-evidence-{self.counter}.json"
        path.write_text(json.dumps({"version": 1, "pr": "https://github.com/o/r/pull/1#issuecomment-1",
            "names": [{"cargo": selector, "test": name, "source": "src/cases.rs",
                "paths": ["src/cases.rs", "fixtures/data.sql"],
                "scope_review": "All failures are the recovery module and its only fixture; the PR edits notes only.",
                "issue": 2697, "master_pass": proofs["master"], "head_pass": proofs["head"]}]}))
        return path

    def attempted(self, *, failing=False, interrupted=False):
        _, before = self.cargo_run(failing=True, check=1)
        evidence = self.evidence(before)
        result, after = self.cargo_run("--resume", str(before), "--rerun-unregistered", str(evidence),
            failing=failing, interrupted=interrupted, check=int(failing or interrupted))
        return before, evidence, after

    def test_an_independent_unit_failure_reruns_the_whole_step_and_carries_live_receipts(self):
        before, _, after = self.attempted()
        summary = self.summary(after)
        self.assertEqual((summary["cargo"]["passed"], summary["cargo"]["union"]), (1, "exact"))
        self.assertEqual((summary["pg"]["passed"], summary["pg"]["carried"], summary["pg"]["union"]),
                         (18, 18, "exact"))
        events = [json.loads(line) for line in self.trace.read_text().splitlines()]
        self.assertEqual(len(events), 1, "no live or successful test subset may run independently")
        self.assertEqual(events[0]["names"], ["stable", "recovery"])
        self.assertEqual(events[0]["args"], ["test", "--workspace", "--all-targets", "--no-fail-fast"])
        self.assertEqual(len(summary["run"]["targeted"]), 1)
        _, carried = self.cargo_run("--resume", str(after), check=0)
        self.assertEqual(self.summary(carried)["cargo"]["carried"], 1)
        self.assertEqual(self.summary(carried)["pg"]["carried"], 18)
        self.assertFalse(self.trace.exists())
        self.assertNotEqual(str(before), str(after))

    def test_a_second_whole_step_attempt_from_the_original_output_is_refused(self):
        before, evidence, _ = self.attempted()
        result, refused = self.cargo_run("--resume", str(before), "--rerun-unregistered", str(evidence), check=1)
        self.assertIn("already attempted", result.stderr)
        self.assertFalse(refused.exists())
        self.assertFalse(self.trace.exists())

    def test_touched_recovery_scope_refuses_the_whole_step_attempt(self):
        (self.repo / "src/cases.rs").write_text("fn recovery() { /* PR changed it */ }\n")
        git(self.repo, "commit", "-q", "-am", "touch failing scope")
        _, before = self.cargo_run(failing=True, check=1)
        evidence = self.evidence(before)
        result, refused = self.cargo_run("--resume", str(before), "--rerun-unregistered", str(evidence), check=1)
        self.assertIn("diff touches", result.stderr)
        self.assertFalse(refused.exists())

    def test_a_whole_step_resume_refuses_a_changed_tree(self):
        _, before = self.cargo_run(check=0)
        (self.repo / "notes.md").write_text("new PR tree\n")
        git(self.repo, "commit", "-q", "-am", "changed tree")
        result, refused = self.cargo_run("--resume", str(before), check=1)
        self.assertIn("previous tree", result.stderr)
        self.assertFalse(refused.exists())

    def test_a_whole_step_resume_refuses_changed_inputs(self):
        _, before = self.cargo_run(check=0)
        for change in ({"PBPS_TEST_INPUT": "changed"}, {"TMPDIR": str(self.repo.parent)}):
            with self.subTest(change=change):
                result, refused = self.cargo_run("--resume", str(before), env=change, check=1)
                self.assertIn("previous inputs", result.stderr)
                self.assertFalse(refused.exists())

    def test_a_failed_whole_step_attempt_requires_a_fix_and_new_full_gate(self):
        before, _, after = self.attempted(failing=True)
        result, refused = self.cargo_run("--resume", str(after), check=1)
        self.assertIn("targeted rerun failed", result.stderr)
        self.assertFalse(refused.exists())
        self.assertEqual(self.summary(after)["cargo"]["failed"], 1)

    def test_an_interrupted_whole_step_attempt_cannot_resume_an_older_output(self):
        before, evidence, after = self.attempted(interrupted=True)
        result, refused = self.cargo_run("--resume", str(before), "--rerun-unregistered", str(evidence), check=1)
        self.assertIn("already attempted", result.stderr)
        self.assertFalse(refused.exists())
        self.assertFalse(self.trace.exists())
        result, refused = self.cargo_run("--resume", str(after), check=1)
        self.assertIn("targeted rerun has no passing receipt", result.stderr)

    def test_registration_after_a_failed_whole_step_attempt_cannot_bypass_the_ledger(self):
        before, _, _ = self.attempted(failing=True)
        head = git(self.repo, "rev-parse", "HEAD")
        self.set_register([{"cargo": self.shards.RERUN.cargo_check(self.repo),
            "test": self.shards.RERUN.CARGO_CHECK, "issue": 2697, "expires": Resume.soon(self)}])
        registered = git(self.repo, "rev-parse", "HEAD")
        git(self.repo, "reset", "--hard", head)
        git(self.repo, "update-ref", "refs/remotes/origin/master", registered)
        try:
            result, refused = self.cargo_run("--resume", str(before), "--flakes-ref", "origin/master", check=1)
            self.assertIn("already attempted", result.stderr)
            self.assertFalse(refused.exists())
            self.assertFalse(self.trace.exists())
        finally:
            git(self.repo, "update-ref", "refs/remotes/origin/master", self.master)

    def test_a_cargo_proof_builds_and_records_the_per_tree_directories(self):
        seen = self.runs / f"cargo-check-env-{self.counter}"
        path = self.runs / f"cargo-check-proof-{self.counter}.json"
        base = self.runs / f"cargo-check-base-{self.counter}"
        result = subprocess.run([sys.executable, str(self.repo / "scripts/live-shards.py"),
            "proof", "--cargo-check", "--output", str(path)], cwd=self.repo, text=True, capture_output=True,
            env=dict(os.environ, PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}", FAKE_CARGO_ENV=str(seen),
                     CARGO_TARGET_DIR=str(base)), timeout=60)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        proof = json.loads(path.read_text())
        own = str(base.resolve() / "pbps-proof" / proof["tree"])
        self.assertEqual(proof["cargo_directories"], [own])
        self.assertEqual(json.loads(seen.read_text()),
                         {"CARGO_TARGET_DIR": own, "CARGO_BUILD_BUILD_DIR": None})

    def test_a_cargo_proof_refuses_a_redirected_per_tree_directory_before_it_builds(self):
        tree = git(self.repo, "rev-parse", "HEAD^{tree}")
        for redirect in ("leaf", "parent"):
            with self.subTest(redirect=redirect):
                base = self.runs / f"cargo-redirect-base-{redirect}-{self.counter}"
                other = self.runs / f"cargo-redirect-other-{redirect}-{self.counter}"
                (base / "pbps-proof").parent.mkdir()
                (other / "pbps-proof" / "elsewhere").mkdir(parents=True)
                if redirect == "leaf":
                    (base / "pbps-proof").mkdir()
                    (base / "pbps-proof" / tree).symlink_to(other / "pbps-proof" / "elsewhere",
                                                            target_is_directory=True)
                else:
                    (base / "pbps-proof").symlink_to(other, target_is_directory=True)
                seen = self.runs / f"cargo-redirect-env-{redirect}-{self.counter}"
                path = self.runs / f"cargo-redirect-proof-{redirect}-{self.counter}.json"
                result = subprocess.run([sys.executable, str(self.repo / "scripts/live-shards.py"),
                    "proof", "--cargo-check", "--output", str(path)], cwd=self.repo, text=True,
                    capture_output=True, timeout=60,
                    env=dict(os.environ, PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}",
                             FAKE_CARGO_ENV=str(seen), CARGO_TARGET_DIR=str(base)))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(f"pbps-proof/{tree}, this tree's own directory", result.stderr)
                self.assertFalse(path.exists())
                self.assertFalse(seen.exists(), "the child must not have run")

    def test_a_cargo_proof_cannot_select_only_one_unit_test(self):
        result = subprocess.run([sys.executable, "scripts/live-shards.py", "proof", "--cargo-check",
            "--name", "recovery", "--output", str(self.runs / f"invalid-{self.counter}.json")],
            cwd=self.repo, text=True, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("whole CI quick check", result.stderr)


class PlainRun(Harness):
    def test_a_plain_run_writes_the_identity_and_audits_exactly_as_before(self):
        result, output = self.drive(check=0)
        summary = self.summary(output)
        self.assertEqual(summary["pg"]["union"], "exact")
        self.assertEqual(summary["pg"]["passed"], len(A_NAMES) + len(B_NAMES))
        self.assertNotIn("carried", summary["pg"])
        tree = git(self.repo, "rev-parse", "HEAD^{tree}")
        manifest = json.loads((output / "manifest.json").read_text())
        self.assertEqual((manifest["tree"], manifest["suites"], manifest["resumed_from"]), (tree, ["pg"], None))
        self.assertRegex(manifest["inputs"], "^[0-9a-f]{64}$")
        self.assertEqual(summary["run"]["run_id"], manifest["run_id"])
        for row in self.receipts(output).values():
            self.assertEqual((row["tree"], row["inputs"], row["carried"]), (tree, manifest["inputs"], {}))

    def test_old_shaped_receipts_still_audit_and_no_temporary_file_is_left(self):
        _, output = self.drive(check=0)
        self.assertEqual(list(output.glob("pg/*/*.tmp")), [])
        for path, row in self.receipts(output).items():
            for field in ("tree", "inputs", "carried"):
                del row[field]
            path.write_text(json.dumps(row))
        for directory in output.glob("pg/*/expected"):
            shutil.rmtree(directory)  # old outputs predate durable assignments too
        result, _ = self.shards_audit(output)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), {"failed": 0, "passed": 18, "union": "exact"})

    def shards_audit(self, output, count=2):
        result = subprocess.run([sys.executable, "scripts/live-shards.py", "audit", str(output / "pg"), str(count)],
                                cwd=self.repo, text=True, capture_output=True)
        return result, output

    def test_a_dirty_worktree_gives_the_run_no_identity(self):
        (self.repo / "scripts/stray.py").write_text("x = 1\n")
        _, output = self.drive(check=0)
        self.assertIsNone(json.loads((output / "manifest.json").read_text())["tree"])
        self.assertTrue(all(row["tree"] is None for row in self.receipts(output).values()))


class Automatic(Harness):
    """The same real resume/proxy path, with one controlled process loss."""

    def once(self, *options, **kwargs):
        state = self.runs / f"loss{self.counter}"
        env = dict(FAKE_LOSS_STATE=str(state), **kwargs.pop("env", {}))
        return self.drive(*options, die=kwargs.pop("die", "a05"), env=env, **kwargs)

    def events(self):
        return [json.loads(line) for line in self.trace.read_text().splitlines()]

    def metadata(self, output):
        summary = self.summary(output)
        self.assertIn("automatic_rerun", summary["run"],
                      "both passes must remain recorded even when the continuation fails")
        return summary, summary["run"]["automatic_rerun"]

    def test_a_killed_shards_unproven_names_rerun_once_and_the_combined_union_is_exact(self):
        _, output = self.once(check=0)
        summary, rerun = self.metadata(output)
        original = output / "original"
        self.assertEqual((summary["pg"]["passed"], summary["pg"]["failed"], summary["pg"]["union"]),
                         (18, 0, "exact"))
        self.assertEqual(summary["run"]["shards"], {"pg": 1})
        self.assertEqual(rerun["missed_definition"], "no valid receipt")
        self.assertEqual(rerun["original_run_id"], self.summary(original)["run"]["run_id"])
        self.assertEqual(rerun["rerun_run_id"], summary["run"]["run_id"])
        self.assertNotEqual(rerun["original_run_id"], rerun["rerun_run_id"])
        self.assertEqual(Path(rerun["original_summary"]), original / "summary.json")
        proven = {n for row in self.receipts(original).values() if row["valid"] for n in row["reported"]}
        ran = [n for row in self.receipts(output).values() for n in row["reported"]]
        self.assertCountEqual(ran, (set(A_NAMES) | set(B_NAMES)) - proven)
        # a05 printed ok, but its invocation never supplied a valid summary.
        self.assertIn("a05", ran)
        self.assertNotIn("a05", proven)
        self.assertCountEqual(ran, [n for ns in rerun["names"]["pg"].values() for n in ns])
        events = self.events()
        self.assertEqual({e["run"] for e in events}, {rerun["original_run_id"], rerun["rerun_run_id"]})
        self.assertTrue(all(e["shard"] == "0/1" for e in events if e["run"] == rerun["rerun_run_id"]))
        audited, _ = PlainRun.shards_audit(self, output, count=1)
        self.assertEqual(audited.returncode, 0, audited.stderr)
        manifest = json.loads((output / "manifest.json").read_text())
        self.assertEqual(manifest["resumed_from"]["summary_sha256"],
                         hashlib.sha256((original / "summary.json").read_bytes()).hexdigest())
        self.assertGreaterEqual(summary["run"]["seconds"], self.summary(original)["run"]["seconds"])
        self.assertLessEqual(summary["run"]["minimum_available_gib"],
                             self.summary(original)["run"]["minimum_available_gib"])
        # The final output remains the usual resumable format, not a new chain mechanism.
        _, again = self.drive("--resume", str(output), check=0)
        self.assertEqual(self.summary(again)["pg"]["carried"], 18)
        self.assertFalse(any(row["reported"] for row in self.receipts(again).values()))

    def test_a_killed_proxy_without_a_receipt_reuses_the_resume_path(self):
        _, output = self.once(env={"FAKE_KILL_PROXY": "1"}, check=0)
        summary, rerun = self.metadata(output)
        original = output / "original"
        self.assertIn("missing invocation receipt", self.summary(original)["pg"]["error"])
        self.assertEqual((summary["pg"]["passed"], summary["pg"]["union"]), (18, "exact"))
        self.assertTrue(all(row["valid"] for row in self.receipts(original).values()))
        self.assertEqual(len({e["run"] for e in self.events()}), 2)

    def test_single_shard_loss_keeps_the_assignment_without_any_result_receipt(self):
        # Earlier work completes, but the next invocation has no receipt in
        # any shard. Its durable obligation must still drive the one rerun.
        for suite in ("pg", "mssql"):
            with self.subTest(suite=suite):
                _, output = self.once(shards=1, suite=suite, die="b02",
                                      env={"FAKE_KILL_PROXY": "1"}, check=0)
                summary, rerun = self.metadata(output)
                original = output / "original" / suite / "0"
                rows = [json.loads(p.read_text()) for p in original.glob("*.json")]
                self.assertEqual(len(rows), 1, "only the earlier invocation has a receipt")
                expected = {p.stem: json.loads(p.read_text()) for p in (original / "expected").glob("*.json")}
                lost = next(key for key, row in expected.items() if "--test" in row["args"])
                self.assertEqual(expected[lost]["assigned"], B_NAMES)
                self.assertFalse((original / (lost + ".json")).exists())
                self.assertIn(lost, self.summary(output / "original")[suite]["error"])
                self.assertEqual(rerun["names"][suite][lost], B_NAMES)
                self.assertEqual(summary[suite]["union"], "exact")
                self.assertEqual(summary[suite]["passed"], 18)
                self.assertEqual([e["names"] for e in self.events() if e["run"] == rerun["rerun_run_id"] and e["event"] == "start"],
                                 [B_NAMES])

    def test_assignment_is_not_a_pass_and_disagreement_refuses_a_resume(self):
        _, output = self.drive(shards=1, check=0)
        directory = output / "pg/0"
        path = next(directory.glob("*.json"))
        key = path.stem
        original = path.read_text()
        expected = directory / "expected" / path.name
        assignment = expected.read_text()
        path.unlink()
        with self.assertRaisesRegex(ValueError, "missing invocation receipt " + key):
            self.shards.audit(output / "pg", 1)
        gaps = {}
        checked, _ = self.shards.audit(output / "pg", 1, missing=gaps)
        self.assertEqual(gaps[key], json.loads(expected.read_text())["assigned"])
        self.assertLess(checked["passed"], 18)
        # Corrupt or disagreeing assignments are errors, never a missing result.
        for value in ("{", json.dumps(dict(json.loads(expected.read_text()), inputs="different"))):
            expected.write_text(value)
            result, _ = self.drive("--resume", str(output))
            self.assertNotEqual(result.returncode, 0)
        expected.write_text(assignment)
        path.write_text(json.dumps(dict(json.loads(original), listed=["wrong"])))
        result, _ = self.drive("--resume", str(output))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("receipt disagrees with invocation assignment", result.stderr)

    def test_loss_after_the_last_printed_ok_still_proves_nothing_without_a_valid_summary(self):
        _, output = self.once(die="a11", check=0)
        summary, rerun = self.metadata(output)
        lost = [r for r in self.receipts(output / "original").values() if not r["valid"]]
        self.assertEqual(len(lost), 1)
        self.assertEqual(set(lost[0]["reported"]), set(lost[0]["assigned"]))
        ran = {n for r in self.receipts(output).values() for n in r["reported"]}
        self.assertTrue(set(lost[0]["assigned"]) <= ran)
        self.assertEqual(summary["pg"]["union"], "exact")

    def test_missing_and_present_weight_files_keep_the_resume_path_usable(self):
        for present in (False, True):
            with self.subTest(present=present):
                weights = self.runs / f"weights{self.counter}.json"
                if present:
                    weights.write_text('{"old:case": 1}')
                _, output = self.once("--weights", str(weights), check=0)
                self.assertEqual(self.summary(output)["pg"]["union"], "exact")

    def test_failed_result_survives_a_killed_proxy_without_a_final_receipt(self):
        for registered in (False, True):
            with self.subTest(registered=registered):
                if registered:
                    self.set_register([{"test": "a05", "cargo": CARGO, "issue": 1,
                                        "expires": Resume.soon(self)}])
                result, output = self.once(fail=["a05"], check=1, env={
                    "FAKE_KILL_PROXY": "1", "FAKE_WAIT_FAILED_LOG": "1", "FAKE_FAIL_ONCE": "1"})
                self.assertFalse((output / "original").exists())
                self.assertEqual(len({e["run"] for e in self.events()}), 1)
                failed = [row for row in self.receipts(output).values()
                          if row["reported"].get("a05", {}).get("status") == "FAILED"]
                self.assertEqual(len(failed), 1)
                self.assertFalse(failed[0]["valid"], "an unfinished invocation proves no ok names")
                self.assertEqual(self.summary(output)["pg"]["failed"], 1)
                self.assertIn("test a05 ... FAILED", "".join(p.read_text() for p in output.glob("pg/*.log")))

    def test_a_missed_name_failed_on_rerun_stays_failed_and_is_named(self):
        result, output = self.once(env={"FAKE_FAIL_AFTER_LOSS": '["a05"]'})
        self.assertNotEqual(result.returncode, 0)
        summary, rerun = self.metadata(output)
        self.assertEqual((summary["pg"]["failed"], summary["pg"]["union"]), (1, "exact"))
        failed = [n for row in self.receipts(output).values() for n, r in row["reported"].items()
                  if r["status"] == "FAILED"]
        self.assertEqual(failed, ["a05"])
        self.assertIn("test a05 ... FAILED", (output / "pg/0.log").read_text())
        self.assertEqual(len({e["run"] for e in self.events()}), 2)
        self.assertFalse((output / "original/original").exists())

    def test_a_second_loss_fails_without_a_third_pass(self):
        result, output = self.once(env={"FAKE_DIE_AGAIN": "1"})
        self.assertNotEqual(result.returncode, 0)
        summary, rerun = self.metadata(output)
        self.assertEqual(summary["pg"]["union"], "failed")
        self.assertIn("a05", [n for ns in rerun["names"]["pg"].values() for n in ns])
        self.assertEqual(len({e["run"] for e in self.events()}), 2)
        self.assertFalse((output / "original/original").exists())

    def test_any_first_pass_failed_forbids_the_rerun_even_if_registered_or_also_lost(self):
        for registered in (False, True):
            if registered:
                self.set_register([{"test": "a03", "cargo": CARGO, "issue": 1,
                                    "expires": Resume.soon(self)}])
            for lost in (False, True):
                with self.subTest(registered=registered, lost=lost):
                    result, output = self.drive(fail=["a03"], die="a05" if lost else None)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse((output / "original").exists())
                    self.assertNotIn("automatic_rerun", self.summary(output)["run"])
                    self.assertEqual(len({e["run"] for e in self.events()}), 1)

    def test_a_complete_pass_launches_nothing_extra_and_keeps_the_summary_shape(self):
        _, output = self.drive(check=0)
        self.assertFalse((output / "original").exists())
        summary = self.summary(output)
        self.assertEqual(set(summary), {"pg", "run"})
        self.assertEqual(set(summary["pg"]), {"passed", "failed", "union", "seconds", "shards", "exits",
                                             "shard_seconds", "start_seconds", "end_seconds"})
        self.assertEqual(set(summary["run"]), {"seconds", "available_gib", "shards", "minimum_available_gib",
                                              "memory_samples", "memory_sample_seconds", "memory_errors",
                                              "run_id", "tree", "inputs", "resumed_from", "express_tests_on_shard_zero"})
        self.assertEqual(len({e["run"] for e in self.events()}), 1)

    def test_both_engines_continue_serially_with_one_shard_each(self):
        _, output = self.once(suite="all", check=0)
        summary, rerun = self.metadata(output)
        self.assertEqual(summary["run"]["shards"], {"mssql": 1, "pg": 1})
        for suite in ("mssql", "pg"):
            self.assertEqual((summary[suite]["passed"], summary[suite]["union"]), (18, "exact"))
        events = [e for e in self.events() if e["run"] == rerun["rerun_run_id"]]
        self.assertTrue(events)
        self.assertTrue(all(e["shard"] == "0/1" for e in events))
        starts = {s: min(e["at"] for e in events if e["suite"] == s) for s in ("mssql", "pg")}
        ends = {s: max(e["at"] for e in events if e["suite"] == s) for s in ("mssql", "pg")}
        self.assertLess(ends["mssql"], starts["pg"])

    def test_disagreeing_unreadable_or_invalid_receipts_are_not_loss(self):
        original = self.stopped_run()
        manifest = json.loads((original / "manifest.json").read_text())
        def edited(directory, **changes):
            path = next(p for p, row in self.receipts(directory).items() if not row["valid"])
            row = json.loads(path.read_text())
            row.update(changes)
            path.write_text(json.dumps(row))
        def memory_error(directory):
            path = directory / "summary.json"
            summary = json.loads(path.read_text())
            summary["run"]["memory_errors"] = ["unreadable memory"]
            path.write_text(json.dumps(summary))
        mutations = {
            "memory error": memory_error,
            "disagreement": lambda d: edited(d, listed=["other"]),
            "malformed summary": lambda d: edited(d, interrupted=False),
            "extra result": lambda d: edited(d, reported={"extra": {"status": "ok", "seconds": 1}}),
            "unreadable receipt": lambda d: next(iter(self.receipts(d))).write_text("{"),
            "identity": lambda d: edited(d, tree="0" * 40),
            "inputs": lambda d: edited(d, inputs="1" * 64),
            "invalid completion": lambda d: edited(d, valid=True),
        }
        for name, mutate in mutations.items():
            with self.subTest(name=name):
                copy = self.copy(original)
                mutate(copy)
                with self.assertRaises((ValueError, KeyError)):
                    self.shards.lost_tests(copy, self.summary(copy), manifest["tree"], manifest["inputs"])
                self.assertFalse((copy / "original").exists())


class Resume(Harness):
    def test_resume_over_a_stopped_shard_runs_only_what_was_not_proven(self):
        stopped = self.stopped_run()
        (stopped / "summary.json").unlink()  # an interrupted driver never writes it
        proven = sum(r["status"] == "ok" for row in self.receipts(stopped).values() if row["valid"]
                     for r in row["reported"].values())
        result, output = self.drive("--resume", str(stopped), check=0)
        summary = self.summary(output)
        total = len(A_NAMES) + len(B_NAMES)
        self.assertEqual((summary["pg"]["union"], summary["pg"]["passed"], summary["pg"]["failed"]),
                         ("exact", total, 0))
        self.assertEqual(summary["pg"]["carried"], proven)
        self.assertLess(0, proven)
        ran = sum(len(row["reported"]) for row in self.receipts(output).values())
        self.assertEqual(ran + proven, total)
        resumed = summary["run"]["resumed_from"]
        self.assertEqual(resumed["run_id"], json.loads((stopped / "manifest.json").read_text())["run_id"])
        self.assertIsNone(resumed["summary_sha256"])
        audited, _ = PlainRun.shards_audit(self, output)
        self.assertEqual(json.loads(audited.stdout)["union"], "exact")

    def test_resume_may_use_another_shard_count(self):
        stopped = self.stopped_run(shards=3)
        _, output = self.drive("--resume", str(stopped), shards=2, check=0)
        self.assertEqual(self.summary(output)["pg"]["union"], "exact")

    def test_a_name_failed_in_run_one_and_ok_in_run_two_counts_once(self):
        self.set_register([{"test": "a03", "cargo": CARGO, "issue": 1, "expires": self.soon()}])
        first, failed = self.drive(fail=["a03"])
        self.assertNotEqual(first.returncode, 0)
        _, output = self.drive("--resume", str(failed), check=0)
        summary = self.summary(output)
        self.assertEqual(summary["pg"]["passed"], len(A_NAMES) + len(B_NAMES))
        self.assertEqual(summary["run"]["resumed_from"]["flakes"],
                         [{"test": "a03", "cargo": CARGO, "issue": 1}])
        reported = [n for row in self.receipts(output).values() for n in row["reported"]]
        self.assertEqual(reported.count("a03"), 1)
        self.assertNotIn("a03", [n for row in self.receipts(output).values() for n in row["carried"]])

    def soon(self, days=10):
        return (datetime.datetime.now(datetime.timezone.utc).date() + datetime.timedelta(days=days)).isoformat()

    def test_a_resumed_run_can_be_resumed_again_and_keeps_provenance(self):
        stopped = self.stopped_run()
        again, second = self.drive("--resume", str(stopped), die="b03")
        self.assertNotEqual(again.returncode, 0)
        _, third = self.drive("--resume", str(second), check=0)
        summary = self.summary(third)
        self.assertEqual((summary["pg"]["union"], summary["pg"]["passed"]), ("exact", 18))
        runs = {r["run"] for row in self.receipts(third).values() for r in row["carried"].values()}
        self.assertEqual(len(runs), 2)

    def test_a_flake_failing_again_fails_the_run_and_a_third_failure_refuses(self):
        self.set_register([{"test": "a03", "cargo": CARGO, "issue": 1, "expires": self.soon()}])
        _, one = self.drive(fail=["a03"])
        two_result, two = self.drive("--resume", str(one), fail=["a03"])
        self.assertNotEqual(two_result.returncode, 0)
        self.assertEqual(self.summary(two)["pg"]["failed"], 1)
        three, third = self.drive("--resume", str(two), fail=["a03"])
        self.assertNotEqual(three.returncode, 0)
        refused, _ = self.drive("--resume", str(third))
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("more than 2 times", refused.stderr)

    def test_refused_resumes(self):
        stopped = self.stopped_run()
        # Each case mutates a copy and states the fragment the refusal must name.
        def edit_manifest(**changes):
            def mutate(copy):
                path = copy / "manifest.json"
                manifest = json.loads(path.read_text())
                manifest.update(changes)
                path.write_text(json.dumps(manifest))
            return mutate

        def edit_receipt(**changes):
            def mutate(copy):
                path = sorted(copy.glob("pg/*/*.json"))[0]
                row = json.loads(path.read_text())
                row.update(changes)
                path.write_text(json.dumps(row))
            return mutate

        cases = {
            "another head tree": (edit_manifest(tree="0" * 40), "previous tree"),
            "another inputs digest": (edit_manifest(inputs="1" * 64, inputs_env=["PBPS_TEST_DEV_IMAGE"]),
                                      "PBPS_TEST_DEV_IMAGE"),
            "no tree identity": (edit_manifest(tree=None), "no tree identity"),
            "unknown version": (edit_manifest(version=2), "unsupported previous manifest"),
            "other suites": (edit_manifest(suites=["mssql", "pg"]), "covered"),
            "no manifest": (lambda copy: (copy / "manifest.json").unlink(), "unreadable manifest"),
            "malformed manifest": (lambda copy: (copy / "manifest.json").write_text("{"), "unreadable manifest"),
            "no suite receipts": (lambda copy: shutil.rmtree(copy / "pg"), "no pg receipts"),
            "truncated receipt": (lambda copy: sorted(copy.glob("pg/*/*.json"))[0].write_text('{"args"'),
                                  "unreadable receipt"),
            "receipt without identity": (lambda copy: edit_receipt(tree=None)(copy), "another head"),
            "receipt of other inputs": (edit_receipt(inputs="2" * 64), "another head or inputs"),
            "receipt of the old shape": (lambda copy: [
                p.write_text(json.dumps({k: v for k, v in json.loads(p.read_text()).items() if k != "tree"}))
                for p in copy.glob("pg/*/*.json")], "lacks the head identity"),
            "result of an unknown status": (edit_receipt(reported={"a00": {"status": "SKIPPED", "seconds": 1}}),
                                            "malformed result"),
        }
        for name, (mutate, fragment) in cases.items():
            with self.subTest(name):
                copy = self.copy(stopped)
                mutate(copy)
                result, output = self.drive("--resume", str(copy))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(fragment, result.stderr)
                self.assertFalse(output.exists(), "a refused resume creates no output")

    def test_a_different_head_is_refused_before_anything_starts(self):
        stopped = self.stopped_run()
        (self.repo / "scripts/extra.py").write_text("x = 1\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "another head")
        result, output = self.drive("--resume", str(stopped))
        self.assertNotEqual(result.returncode, 0)
        self.assertRegex(result.stderr, r"previous tree [0-9a-f]{12} != current [0-9a-f]{12}")
        self.assertFalse(output.exists())

    def test_a_changed_environment_input_is_refused(self):
        stopped = self.stopped_run()
        result, _ = self.drive("--resume", str(stopped),
                               env={"PBPS_TEST_DEV_IMAGE": "example/other@sha256:" + "0" * 64})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("previous inputs", result.stderr)

    def test_a_dirty_worktree_is_refused(self):
        stopped = self.stopped_run()
        (self.repo / "scripts/stray.py").write_text("x = 1\n")
        result, _ = self.drive("--resume", str(stopped))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("this run has no tree identity", result.stderr)

    def test_the_new_output_must_be_a_different_directory(self):
        stopped = self.stopped_run()
        result, _ = self.drive("--resume", str(stopped), output=stopped)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("fresh --output", result.stderr)

    def test_an_unreadable_register_ref_refuses(self):
        stopped = self.stopped_run()
        result, _ = self.drive("--resume", str(stopped), "--flakes-ref", "no-such-ref")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("git show failed", result.stderr)

    def test_a_list_that_changed_since_the_previous_run_is_refused(self):
        stopped = self.stopped_run()
        result, output = self.drive("--resume", str(stopped), a_names=A_NAMES + ["a99"])
        self.assertNotEqual(result.returncode, 0)
        logs = "".join(p.read_text() for p in output.glob("pg/*.log"))
        self.assertIn("test list changed", logs)


class Chain(Harness):
    """A resume's evidence is the whole chain behind it, not only the last link."""

    def proved(self, output):
        """Names this run's receipts prove or carry, by their own account."""
        names = set()
        for row in self.receipts(output).values():
            names |= set(row["carried"])
            if row["valid"]:
                names |= {n for n, r in row["reported"].items() if r["status"] == "ok"}
        return names

    def ran(self, output):
        return {n for row in self.receipts(output).values() for n in row["reported"]}

    def lose_a_receipts(self, output):
        """Model a run killed before the `--lib` invocation wrote any receipt."""
        lost = [p for p, row in self.receipts(output).items() if "--lib" in row["args"]]
        self.assertTrue(lost)
        for path in lost:
            path.unlink()
        (output / "summary.json").unlink(missing_ok=True)

    def test_a_resume_interrupted_before_its_receipts_still_inherits_the_first_runs_names(self):
        first = self.stopped_run()
        proven = self.proved(first)
        self.assertTrue(proven & set(A_NAMES))
        _, second = self.drive("--resume", str(first), check=0)
        self.lose_a_receipts(second)
        _, third = self.drive("--resume", str(second), check=0)
        self.assertEqual(self.ran(third) & proven, set(), "names proven by the first run are rerun")
        summary = self.summary(third)
        self.assertEqual((summary["pg"]["union"], summary["pg"]["passed"]), ("exact", len(A_NAMES) + len(B_NAMES)))
        self.assertEqual(summary["pg"]["carried"], len(self.proved(third) - self.ran(third)))
        self.assertTrue(proven <= set(n for row in self.receipts(third).values() for n in row["carried"]))
        audited, _ = PlainRun.shards_audit(self, third)
        self.assertEqual(json.loads(audited.stdout)["union"], "exact")

    def test_a_chain_of_three_interrupted_links_keeps_every_links_names(self):
        first = self.stopped_run()
        proven = self.proved(first)
        _, second = self.drive("--resume", str(first), die="b03")
        self.lose_a_receipts(second)
        _, third = self.drive("--resume", str(second), die="b04")
        self.lose_a_receipts(third)
        survivors = self.proved(third) - set(n for row in self.receipts(third).values() for n in row["carried"]
                                             if "--lib" not in row["args"])
        _, fourth = self.drive("--resume", str(third), check=0)
        self.assertEqual(self.ran(fourth) & proven, set())
        self.assertEqual(self.ran(fourth) & (self.proved(third) - set(A_NAMES)), set())
        self.assertEqual(self.summary(fourth)["pg"]["union"], "exact")
        self.assertTrue(survivors <= self.proved(fourth))
        runs = {r["run"] for row in self.receipts(fourth).values() for r in row["carried"].values()}
        self.assertIn(json.loads((first / "manifest.json").read_text())["run_id"], runs)

    def test_the_failure_history_survives_a_link_without_receipts(self):
        self.set_register([{"test": "a03", "cargo": CARGO, "issue": 1, "expires": Resume.soon(self)}])
        _, first = self.drive(fail=["a03"])
        _, second = self.drive("--resume", str(first))
        self.lose_a_receipts(second)
        _, third = self.drive("--resume", str(second), check=0)
        counts = json.loads((third / "manifest.json").read_text())["failed"]["pg"]
        self.assertEqual([c["a03"] for c in counts.values() if "a03" in c], [1])

    def snapshot_case(self, mutate, fragment):
        first = self.stopped_run()
        _, second = self.drive("--resume", str(first), check=0)
        mutate(second)
        result, output = self.drive("--resume", str(second))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(fragment, result.stderr)
        self.assertFalse(output.exists(), "a refused resume creates no output")

    def rewrite(self, directory, **changes):
        """Change resume-input.json and keep the manifest's digest of it honest."""
        path = directory / "resume-input.json"
        snapshot = json.loads(path.read_text())
        snapshot.update(changes)
        path.write_text(json.dumps(snapshot))
        manifest_path = directory / "manifest.json"
        manifest = json.loads(manifest_path.read_text())
        manifest["resumed_from"]["snapshot_sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
        manifest_path.write_text(json.dumps(manifest))

    def test_a_tampered_or_mismatched_inherited_snapshot_is_refused(self):
        def add_name(directory):
            path = directory / "resume-input.json"
            snapshot = json.loads(path.read_text())
            next(iter(snapshot["keys"]["pg"].values()))["ok"]["a99"] = {"status": "ok", "seconds": 1, "run": "x"}
            path.write_text(json.dumps(snapshot))  # the manifest's digest no longer matches

        def keys_with(directory, edit):
            snapshot = json.loads((directory / "resume-input.json").read_text())
            edit(next(iter(snapshot["keys"]["pg"].values())))
            self.rewrite(directory, keys=snapshot["keys"])

        cases = {
            "contents changed": (add_name, "does not match its digest"),
            "snapshot missing": (lambda d: (d / "resume-input.json").unlink(), "unreadable resume snapshot"),
            "snapshot truncated": (lambda d: (d / "resume-input.json").write_text('{"keys"'), "does not match its digest"),
            "no digest in the manifest": (lambda d: self.edit_manifest_link(d, snapshot_sha256=None), "no digest"),
            "malformed after a matching digest": (lambda d: self.rewrite(d, keys=[]), "malformed resume snapshot"),
            "snapshot of another run": (lambda d: self.rewrite(d, run_id="f" * 32), "another run"),
            "snapshot of another head": (lambda d: self.rewrite(d, tree="0" * 40), "another head"),
            "snapshot of other inputs": (lambda d: self.rewrite(d, inputs="1" * 64), "another head"),
            "ok name outside the list": (lambda d: keys_with(d, lambda e: e["ok"].update(
                zz={"status": "ok", "seconds": 1, "run": "x"})), "malformed resume snapshot"),
            "ok status that is not ok": (lambda d: keys_with(d, lambda e: e["ok"].update(
                {e["listed"][0]: {"status": "FAILED", "seconds": 1, "run": "x"}})), "malformed resume snapshot"),
            "list that disagrees with the receipts": (lambda d: keys_with(d, lambda e: e["listed"].append("zz")),
                                                      "disagree"),
        }
        for name, (mutate, fragment) in cases.items():
            with self.subTest(name):
                self.snapshot_case(mutate, fragment)

    def edit_manifest_link(self, directory, **changes):
        path = directory / "manifest.json"
        manifest = json.loads(path.read_text())
        manifest["resumed_from"].update(changes)
        path.write_text(json.dumps(manifest))

    def test_a_receipt_carrying_what_the_snapshot_never_proved_is_refused(self):
        first = self.stopped_run()
        _, second = self.drive("--resume", str(first), check=0)
        for path, row in self.receipts(second).items():
            if "--lib" in row["args"]:  # every shard agrees, so only the snapshot can contradict them
                row["carried"]["a98"] = {"status": "ok", "seconds": 1, "run": "x"}
                path.write_text(json.dumps(row))
                assignment = path.parent / "expected" / path.name
                expected = json.loads(assignment.read_text())
                expected["carried"] = row["carried"]
                assignment.write_text(json.dumps(expected))
        result, _ = self.drive("--resume", str(second))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("never proved", result.stderr)


class Tls(Harness):
    """A resume that carries a TLS case must still finish through the real helper."""

    TLS_NAMES = {"tls_verified", "tls_untrusted"}
    TOTAL = len(A_NAMES) + len(B_NAMES) + 4

    def setUp(self):
        (self.repo / "scripts/live-tests-pg.sh").write_text(RUNNER_TLS)
        (self.repo / "scripts/tls_case.py").write_text(TLS_CASE)
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "tls runner")

    def tearDown(self):
        (self.repo / "scripts/live-tests-pg.sh").write_text(RUNNER)
        (self.repo / "scripts/tls_case.py").unlink()
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "plain runner")
        super().tearDown()

    def stopped_after_tls(self):
        # The TLS cases run before `second`, so a death in `second` leaves them proven.
        output = self.stopped_run(die="b03")
        proven = {n for row in self.receipts(output).values() if row["valid"]
                  for n, r in row["reported"].items() if r["status"] == "ok"}
        self.assertTrue(self.TLS_NAMES <= proven, "the first run should have proven the TLS cases")
        return output

    def resumed(self):
        stopped = self.stopped_after_tls()
        _, output = self.drive("--resume", str(stopped), check=0)
        return output

    def test_a_resume_that_carried_the_tls_cases_finishes_and_audits_exactly(self):
        output = self.resumed()
        summary = self.summary(output)
        self.assertEqual((summary["pg"]["union"], summary["pg"]["passed"]), ("exact", self.TOTAL))
        carried = {n for row in self.receipts(output).values() for n in row["carried"]}
        self.assertTrue(self.TLS_NAMES <= carried)
        audited, _ = PlainRun.shards_audit(self, output)
        self.assertEqual(json.loads(audited.stdout)["union"], "exact")

    def test_automatic_continuation_discovers_later_pinned_tls_occurrences(self):
        state = self.runs / f"tls-loss{self.counter}"
        _, output = self.drive(die="a00", env={"FAKE_LOSS_STATE": str(state)}, check=0)
        summary = self.summary(output)
        self.assertEqual((summary["pg"]["passed"], summary["pg"]["union"]), (self.TOTAL, "exact"))
        self.assertFalse(any("tls" in row["args"] for row in self.receipts(output / "original").values()))
        tls_keys = {p.stem for p, row in self.receipts(output).items() if "tls" in row["args"]}
        self.assertEqual(len(tls_keys), 4)
        names = summary["run"]["automatic_rerun"]["names"]["pg"]
        self.assertEqual(set(names) & tls_keys, tls_keys)
        self.assertCountEqual([n for key in tls_keys for n in names[key]],
                              ["tls_verified", "tls_untrusted", "tls_untrusted", "tls_untrusted"])

    def test_a_run_without_resume_prints_no_attestation_and_finishes(self):
        _, output = self.drive(check=0)
        self.assertEqual(self.summary(output)["pg"]["passed"], self.TOTAL)
        self.assertNotIn(self.shards.CARRIED_LINE, "".join(p.read_text() for p in output.glob("pg/*.log")))

    def attested(self):
        """A genuine resume's receipts, the environment its shard ran in, and the proxy's lines."""
        output = self.resumed()
        directory = output / "pg/0"
        keys = {}
        for path, row in self.receipts(output).items():
            if path.parent.name == "0" and "--test" in row["args"] and "tls" in row["args"]:
                keys.setdefault(row["args"][row["args"].index("--exact") + 1], []).append(path.stem)
        manifest = json.loads((output / "manifest.json").read_text())
        env = {"PBPS_LIVE_RESUME": str(output / "resume-input.json"), "PBPS_LIVE_SHARD_DIR": str(directory),
               "PBPS_LIVE_TREE": manifest["tree"], "PBPS_LIVE_INPUTS": manifest["inputs"], "PBPS_LIVE_SUITE": "pg"}
        return directory, {n: sorted(k) for n, k in keys.items()}, env

    def transport(self):
        return load_shards(self.repo / "scripts/live-transport.py")

    def run_case(self, transport, env, output, test="tls_verified", code=0):
        """The real `run_case` against a `cargo` that only prints `output` and succeeds."""
        fake = self.runs / "fake-cargo"
        fake.mkdir(exist_ok=True)
        (fake / "cargo").write_text("#!/bin/sh\nprintf '%s' \"$ECHO_OUT\"\nexit ${ECHO_RC:-0}\n")
        (fake / "cargo").chmod(0o755)
        process_env = dict(os.environ, ECHO_OUT=output, ECHO_RC=str(code), PATH=f"{fake}{os.pathsep}{os.environ['PATH']}", **env)
        with contextlib.redirect_stdout(io.StringIO()):
            transport.run_case(["cargo", "test", "-p", "demo", "--test", "tls", "--"], test, process_env)

    def line(self, key):
        return f"shard 0/2 {key}: 0/1 tests\n{self.shards.CARRIED_LINE}{key}\n"

    def test_the_helper_accepts_only_what_the_proxy_attests_and_the_receipts_confirm(self):
        directory, keys, env = self.attested()
        verified = keys["tls_verified"][0]
        self.run_case(self.transport(), env, self.line(verified))  # a genuine attestation is accepted
        refused = {
            "silent proxy": (env, ""),
            "the shard line only": (env, f"shard 0/2 {verified}: 0/1 tests\n"),
            "attestation without a resumed run": ({k: v for k, v in env.items() if k != "PBPS_LIVE_RESUME"},
                                                  self.line(verified)),
            "key of another case": (env, self.line(keys["tls_untrusted"][0])),
            "key that names no receipt": (env, self.line("0" * 24 + "-0")),
            "key of another occurrence": (env, self.line(verified.rsplit("-", 1)[0] + "-1")),
        }
        for name, (variant, output) in refused.items():
            with self.subTest(name):
                with self.assertRaisesRegex(RuntimeError, "exactly once"):
                    self.run_case(self.transport(), variant, output)
        with self.subTest("attested but the proxy failed"):
            with self.assertRaisesRegex(RuntimeError, "exactly once"):
                self.run_case(self.transport(), env, self.line(verified), code=1)
        with self.subTest("the verifier alone, without a resume"):
            args = ["test", "-p", "demo", "--test", "tls", "--", "--ignored", "--exact", "tls_verified",
                    "--test-threads=1", "--format=pretty", "--color=never"]
            self.assertEqual(self.shards.carried_attestation(self.line(verified), args, env, 0), ["tls_verified"])
            bare = {k: v for k, v in env.items() if k != "PBPS_LIVE_RESUME"}
            self.assertIsNone(self.shards.carried_attestation(self.line(verified), args, bare, 0))

    def test_a_receipt_that_does_not_confirm_the_attestation_is_refused(self):
        directory, keys, env = self.attested()
        verified = keys["tls_verified"][0]
        path = directory / (verified + ".json")
        original = json.loads(path.read_text())
        changes = {
            "nothing carried": {"carried": {}},
            "the case ran here": {"assigned": ["tls_verified"]},
            "another command": {"args": original["args"] + ["--extra"]},
            "another head": {"tree": "0" * 40},
            "other inputs": {"inputs": "1" * 64},
            "an invalid row": {"valid": False},
        }
        for name, change in changes.items():
            with self.subTest(name):
                path.write_text(json.dumps({**original, **change}))
                with self.assertRaisesRegex(RuntimeError, "exactly once"):
                    self.run_case(self.transport(), env, self.line(verified))
        path.write_text(json.dumps(original))

    def test_each_occurrence_of_a_repeated_case_needs_its_own_attestation(self):
        directory, keys, env = self.attested()
        first, second, third = keys["tls_untrusted"]
        transport = self.transport()
        self.run_case(transport, env, self.line(first), "tls_untrusted")
        with self.assertRaisesRegex(RuntimeError, "exactly once"):
            self.run_case(transport, env, self.line(first), "tls_untrusted")  # the first one's evidence again
        transport = self.transport()
        for key in (first, second, third):
            self.run_case(transport, env, self.line(key), "tls_untrusted")


class TlsCleanup(Harness):
    """The real TLS lifecycle, with external Docker/PKI operations substituted."""

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        header, second = RUNNER.rsplit("cargo test", 1)
        (cls.repo / "scripts/live-tests-pg.sh").write_text(header + '''if [[ ${PBPS_LIVE_SHARD%%/*} == 0 ]]; then
    PBPS_LIVE_PINNED=1 python3 scripts/tls_fixture.py
fi
''' + "cargo test" + second)
        (cls.repo / "scripts/tls_fixture.py").write_text('''import importlib.util, json, os, subprocess
from pathlib import Path
from unittest.mock import patch
spec = importlib.util.spec_from_file_location("transport", Path(__file__).with_name("live-transport.py"))
transport = importlib.util.module_from_spec(spec)
spec.loader.exec_module(transport)
state = Path(os.environ["FAKE_TLS_RESOURCES"])
state.mkdir(exist_ok=True)
real_run, real_case = subprocess.run, transport.run_case

def probe(command, **kwargs):
    if command[:2] == ["docker", "exec"]:
        return subprocess.CompletedProcess(command, 0)
    return real_run(command, **kwargs)

def run(*args, **kwargs):
    if args[:2] == ("docker", "create"):
        (state / args[args.index("--name") + 1]).touch()
    if args[:2] == ("docker", "rm"):
        if os.environ.get("FAKE_TLS_REMOVE_FAIL") and not (state / "failed-once").exists():
            (state / "failed-once").touch()
            raise subprocess.CalledProcessError(1, args)
        (state / args[-1]).unlink()
    return subprocess.CompletedProcess(args, 0, json.dumps({"5432/tcp": [{"HostPort": "54321"}]}))

def case(command, name, env):
    real_case(["cargo", "test", "-p", "demo", "--test", "tls", "--"], name, env)

with patch.object(transport, "run", side_effect=run), patch.object(transport.subprocess, "run", side_effect=probe), patch.object(transport, "run_case", side_effect=case), patch("sys.argv", ["live-transport.py", "pg"]):
    transport.main()
''')
        git(cls.repo, "add", "-A")
        git(cls.repo, "commit", "-q", "-m", "real TLS lifecycle with controlled engine operations")

    def test_failed_tls_removal_blocks_automatic_and_manual_continuation_by_marker_name(self):
        resources = self.runs / "leaked-tls"
        env = {"FAKE_TLS_RESOURCES": str(resources), "FAKE_TLS_REMOVE_FAIL": "1"}
        result, output = self.drive(env=env)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        marker = output / "pg/0/tls-cleanup.pending"
        self.assertIn(str(marker), result.stdout + result.stderr)
        self.assertFalse((output / "original").exists())
        self.assertTrue((resources / marker.read_text().strip()).exists())
        logs = "".join(p.read_text() for p in output.glob("pg/*.log"))
        self.assertIn("CalledProcessError", logs)
        result, resumed = self.drive("--resume", str(output), env=env)
        self.assertEqual(result.returncode, 1)
        self.assertIn(str(marker), result.stderr)
        self.assertFalse(resumed.exists())

    def test_confirmed_tls_removal_allows_the_exact_missing_only_continuation(self):
        resources = self.runs / "cleaned-tls"
        env = {"FAKE_TLS_RESOURCES": str(resources), "FAKE_LOSS_STATE": str(self.runs / "loss")}
        _, output = self.drive(die="b03", env=env, check=0)
        summary = self.summary(output)
        self.assertIn("automatic_rerun", summary["run"])
        self.assertEqual((summary["pg"]["passed"], summary["pg"]["union"]), (22, "exact"))
        self.assertFalse(list(output.rglob("tls-cleanup.pending")))
        self.assertFalse(list(resources.iterdir()))
        # A subsequent manual resume still accepts the clean evidence chain.
        _, resumed = self.drive("--resume", str(output), env=env, check=0)
        self.assertEqual(self.summary(resumed)["pg"]["union"], "exact")


class Flakes(Harness):
    def failed_run(self, **kwargs):
        result, output = self.drive(fail=["a03"], **kwargs)
        self.assertNotEqual(result.returncode, 0)
        return output

    def test_a_failure_outside_the_register_is_never_waived(self):
        failed = self.failed_run()
        result, _ = self.drive("--resume", str(failed))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("pg: a03", result.stderr)

    def test_an_expired_entry_waives_nothing(self):
        self.set_register([{"test": "a03", "cargo": CARGO, "issue": 1, "expires": "2020-01-01"}])
        result, _ = self.drive("--resume", str(self.failed_run()))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("pg: a03", result.stderr)

    def test_an_entry_for_another_invocation_or_name_waives_nothing(self):
        for entry in ({"test": "a03", "cargo": ["test", "-p", "demo", "--test", "second", "--"]},
                      {"test": "a04", "cargo": CARGO}):
            with self.subTest(entry=entry):
                self.set_register([dict(entry, issue=1, expires=Resume.soon(self))])
                result, _ = self.drive("--resume", str(self.failed_run()))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("pg: a03", result.stderr)

    def test_the_head_cannot_waive_its_own_failure(self):
        self.set_register([{"test": "a03", "cargo": CARGO, "issue": 1, "expires": Resume.soon(self)}])
        failed = self.failed_run()
        # The entry exists on HEAD only; the register is read from the named ref.
        git(self.repo, "branch", "-f", "master-like", "HEAD~1")
        result, _ = self.drive("--resume", str(failed), "--flakes-ref", "master-like")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("pg: a03", result.stderr)

    def test_a_failure_in_a_row_that_never_finished_still_counts(self):
        stopped = self.stopped_run(die="a05")
        for path in stopped.glob("pg/*/*.json"):
            row = json.loads(path.read_text())
            if not row["valid"]:
                name = next(iter(row["reported"]))
                row["reported"][name]["status"] = "FAILED"
                path.write_text(json.dumps(row))
        result, _ = self.drive("--resume", str(stopped))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("FAILED outside", result.stderr)


class Audit(ClearOfMidnight):
    """The union audit over combined receipts, without running anything."""

    shards = load_shards(ROOT / "scripts/live-shards.py")

    def write(self, root, rows):
        for index, row in enumerate(rows):
            (root / str(index)).mkdir()
            full = {"args": CARGO + ["--ignored"], "identity": "bin", "pinned": False, "valid": True, "seconds": 1,
                    "tree": "t" * 40, "inputs": "i" * 64, "carried": {}}
            full.update(row)
            full["reported"] = {n: {"status": "ok", "seconds": 1} for n in full["assigned"]}
            full["groups"] = row["groups"]
            (root / str(index) / "call.json").write_text(json.dumps(full))

    def carried(self, *names, status="ok"):
        return {n: {"status": status, "seconds": 1, "run": "earlier"} for n in names}

    def audit(self, rows, count=2):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.write(root, rows)
            return self.shards.audit(root, count)[0]

    def test_ran_plus_carried_must_equal_the_list(self):
        listed = ["a", "b", "c", "d"]
        rows = [dict(listed=listed, groups=[["a"], ["b"]], assigned=["a"], carried=self.carried("c", "d")),
                dict(listed=listed, groups=[["a"], ["b"]], assigned=["b"], carried=self.carried("c", "d"))]
        self.assertEqual(self.audit(rows), {"passed": 4, "failed": 0, "union": "exact", "carried": 2})

    def test_a_name_missing_in_both_runs_is_refused(self):
        listed = ["a", "b", "c", "d"]
        rows = [dict(listed=listed, groups=[["a"], ["b"]], assigned=["a"], carried=self.carried("c")),
                dict(listed=listed, groups=[["a"], ["b"]], assigned=["b"], carried=self.carried("c"))]
        with self.assertRaisesRegex(ValueError, "union differs"):
            self.audit(rows)

    def test_a_carried_name_that_also_ran_is_refused(self):
        listed = ["a", "b", "c"]
        rows = [dict(listed=listed, groups=[["a", "c"], ["b"]], assigned=["a", "c"], carried=self.carried("c")),
                dict(listed=listed, groups=[["a", "c"], ["b"]], assigned=["b"], carried=self.carried("c"))]
        with self.assertRaisesRegex(ValueError, "ran again"):
            self.audit(rows)

    def test_a_carried_name_that_is_not_ok_is_refused(self):
        listed = ["a", "b"]
        rows = [dict(listed=listed, groups=[["a"], []], assigned=["a"], carried=self.carried("b", status="FAILED")),
                dict(listed=listed, groups=[["a"], []], assigned=[], carried=self.carried("b", status="FAILED"))]
        with self.assertRaisesRegex(ValueError, "not ok"):
            self.audit(rows)

    def test_shards_that_disagree_about_the_carried_names_are_refused(self):
        listed = ["a", "b", "c"]
        rows = [dict(listed=listed, groups=[["a"], ["b"]], assigned=["a"], carried=self.carried("c")),
                dict(listed=listed, groups=[["a"], ["b"]], assigned=["b"], carried={})]
        with self.assertRaisesRegex(ValueError, "disagree about the carried"):
            self.audit(rows)

    def test_an_idle_shard_is_allowed_only_for_a_resumed_run(self):
        listed = ["a", "b"]
        resumed = [dict(listed=listed, groups=[["a"], []], assigned=["a"], carried=self.carried("b")),
                   dict(listed=listed, groups=[["a"], []], assigned=[], carried=self.carried("b"))]
        self.assertEqual(self.audit(resumed)["union"], "exact")
        plain = [dict(listed=listed, groups=[["a", "b"], []], assigned=["a", "b"]),
                 dict(listed=listed, groups=[["a", "b"], []], assigned=[])]
        with self.assertRaisesRegex(ValueError, "empty for the whole suite"):
            self.audit(plain)


class Identity(ClearOfMidnight):
    shards = Audit.shards

    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="pbps-identity-")
        self.addCleanup(self.directory.cleanup)
        self.repo = Path(self.directory.name)
        (self.repo / ".gitignore").write_text("target/\n__pycache__/\n")
        (self.repo / "a.txt").write_text("a\n")
        git(self.repo, "init", "-q", "-b", "main")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "base")

    def test_a_clean_worktree_reports_its_tree_and_a_target_symlink_is_ignored(self):
        self.assertEqual(self.shards.tree_identity(self.repo), git(self.repo, "rev-parse", "HEAD^{tree}"))
        (self.repo / "target").symlink_to(self.directory.name)
        self.assertIsNotNone(self.shards.tree_identity(self.repo))

    def test_any_change_gives_no_identity(self):
        for change in (lambda: (self.repo / "a.txt").write_text("b\n"),
                       lambda: (self.repo / "new.rs").write_text("fn x() {}\n"),
                       lambda: (self.repo / "a.txt").unlink()):
            with self.subTest():
                change()
                self.assertIsNone(self.shards.tree_identity(self.repo))
                git(self.repo, "checkout", "-q", "--", ".")
                subprocess.run([*GIT, "clean", "-fdq"], cwd=self.repo, check=True)

    def test_a_directory_that_is_not_a_repository_gives_no_identity(self):
        with tempfile.TemporaryDirectory() as other:
            self.assertIsNone(self.shards.tree_identity(other))

    def digest(self, **env):
        base = {"PATH": os.environ["PATH"], "HOME": os.environ.get("HOME", "")}
        return self.shards.inputs_digest(dict(base, **env))[0]

    def test_the_inputs_digest_follows_what_changes_a_verdict(self):
        reference = self.digest()
        self.assertEqual(self.digest(), reference)
        for name in ("PBPS_TEST_DEV_IMAGE", "PBPS_TEST_PG_SCRATCH_IMAGE", "PBPS_TEST_PG_OLD_SCRATCH_IMAGE",
                     "RUSTFLAGS", "INSTA_UPDATE",
                     "CARGO_PROFILE_DEV_DEBUG", "PBPS_SOMETHING_NEW", "EVENT", "BASE_SHA",
                     "ProgramFiles", "PROGRAMFILES", "CARGO_BUILD_RUSTFLAGS", "RUSTC_WRAPPER", "NODE_OPTIONS",
                     "GIT_CONFIG_NOSYSTEM", "LC_ALL", "TZ", "TMPDIR", "TMP", "TEMP"):
            with self.subTest(name):
                self.assertNotEqual(self.digest(**{name: "x"}), reference)

    def test_expiry_day_and_python_startup_flags_change_the_digest(self):
        real_datetime = datetime.datetime
        with mock.patch.object(self.shards.datetime, "datetime", wraps=real_datetime) as clock:
            clock.now.return_value = real_datetime(2026, 11, 5, tzinfo=datetime.timezone.utc)
            before = self.digest()
            clock.now.return_value = real_datetime(2026, 11, 6, tzinfo=datetime.timezone.utc)
            self.assertNotEqual(before, self.digest())
        self.assertNotEqual(self.digest(PYTHONOPTIMIZE="1"), self.digest(PYTHONOPTIMIZE="0"))
        self.assertNotEqual(self.digest(PYTHONPATH="first"), self.digest(PYTHONPATH="second"))

    def test_search_path_is_an_input_even_when_rustc_version_matches(self):
        self.assertNotEqual(self.digest(), self.digest(PATH=os.environ["PATH"] + os.pathsep + "/nonexistent"))

    def test_the_inputs_digest_ignores_scheduling_and_fixture_identity(self):
        reference = self.digest()
        for name in ("PBPS_LIVE_PREFIX", "PBPS_LIVE_WEIGHTS", "PBPS_LIVE_SHARD", "PBPS_TEST_PG_NAME",
                     "PBPS_TEST_PG_PORT", "PBPS_TEST_MSSQL_SCRATCH_NAME", "CARGO_BUILD_JOBS", "CARGO_TARGET_DIR"):
            with self.subTest(name):
                self.assertEqual(self.digest(**{name: "x"}), reference)

    def test_an_unreadable_toolchain_is_an_error_not_an_empty_digest(self):
        with self.assertRaises((ValueError, OSError)):
            self.shards.inputs_digest({"PATH": "/nonexistent"})


if __name__ == "__main__":
    unittest.main()
