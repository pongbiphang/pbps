#!/usr/bin/env python3
"""Run the repository live runners in isolated shards and audit their receipts."""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import datetime
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import re
import shutil
import signal
from statistics import median
import subprocess
import sys
import tempfile
from threading import Event, Lock, Thread
import time
import uuid


ROOT = Path(__file__).resolve().parents[1]
SCRIPT = Path(__file__).resolve()
# Callers also load this driver by file path from a temporary entry point.
# Resolve its sibling explicitly instead of relying on the caller's sys.path.
_rerun_spec = importlib.util.spec_from_file_location("pbps_gate_rerun", SCRIPT.with_name("gate_rerun.py"))
RERUN = importlib.util.module_from_spec(_rerun_spec)
_rerun_spec.loader.exec_module(RERUN)
RUNNERS = {"mssql": "live-tests.sh", "pg": "live-tests-pg.sh"}
MSSQL_SET_GIB = 9
MSSQL_WITHOUT_EXPRESS_GIB = 4
PG_SHARD_GIB = 1
MEMORY_SAMPLE_SECONDS = 15
# Allow thirty seconds for helper finally blocks to remove Docker containers
# and volumes, while bounding interruption if a helper cannot finish cleanup.
RUNNER_STOP_GRACE_SECONDS = 30
EPHEMERAL_RANGE = Path("/proc/sys/net/ipv4/ip_local_port_range")
EXPRESS_INVENTORY = {
    ("test", "-p", "pbps-mssql", "--test", "live", "--"): {
        "binding619::a_global_temporary_table_marks_one_instance_to_every_login_on_it",
        "scratch2236::an_express_supplied_reference_predicts_a_fresh_database_exactly",
        "scratch2236::an_express_database_closed_before_its_read_still_reads_as_open",
        "resolver_tests::editions611::a_real_express_target_is_an_edition_limitation_and_its_server_collation_a_mismatch",
    },
    ("test", "-p", "pbps-cli", "--test", "flow", "--"): {
        "connected_plan_json_reports_unsupported_online_edition_as_a_finding",
    },
}
EXPRESS_TESTS = set().union(*EXPRESS_INVENTORY.values())
MANIFEST = "manifest.json"
SNAPSHOT = "resume-input.json"
# The proxy prints this, then a key, for a call whose every test was carried by a resume.
CARRIED_LINE = "pbps-live-carried "
REGISTER = "scripts/known-flakes.json"
# A registered flake that fails a third time on one head is not flaky (DEC-2553.1).
MAX_FLAKE_FAILURES = 2
# Default-include: any variable with these spellings may change a verdict.
INPUT_PREFIXES = ("PBPS_", "INSTA_", "CARGO_", "RUST", "PYTHON", "NODE_", "GIT_CONFIG_", "LC_")
SCHEDULING_VARIABLES = {"CARGO_BUILD_JOBS", "CARGO_TARGET_DIR"}
# Python checks read CI expiry scope and the LocalDB install root. Windows
# uppercases environment keys, so compare their normalized spelling below.
INPUT_NAMES = {"EVENT", "BASE_SHA", "PROGRAMFILES", "PATH", "HOME", "LANG", "LANGUAGE", "TZ",
               "TMPDIR", "TMP", "TEMP"}
FIXTURES = {
    "mssql": [("PBPS_TEST_MSSQL_NAME", "PBPS_TEST_PORT", "mssql", 26330),
              ("PBPS_TEST_MSSQL_EXPRESS_NAME", "PBPS_TEST_EXPRESS_PORT", "mssql-express", 26331),
              ("PBPS_TEST_MSSQL_SCRATCH_NAME", "PBPS_TEST_MSSQL_SCRATCH_PORT", "mssql-scratch", 26332)],
    "pg": [("PBPS_TEST_PG_NAME", "PBPS_TEST_PG_PORT", "pg", 27320),
           ("PBPS_TEST_PG_OLD_NAME", "PBPS_TEST_PG_OLD_PORT", "pg16", 27321),
           ("PBPS_TEST_PG_SCRATCH_NAME", "PBPS_TEST_PG_SCRATCH_PORT", "pg-scratch", 27322)],
}
# Fixture identity is chosen per shard, so it cannot change what a test proves.
FIXTURE_VARIABLES = {v for fixtures in FIXTURES.values() for name, port, _, _ in fixtures
                     for v in (name, port)}
# What `proof --fixtures` starts for its one test (DEC-3105.1): the suite whose
# containers it owns, the kinds among them it starts, and the shard its runner
# sets up as. Only shard zero starts Express, so `mssql` stands for another one.
# None sources the resolver script alone, as CI's resolver job does.
PROOF_FIXTURES = {
    "pg": ("pg", ("pg", "pg16", "pg-scratch"), "0/1"),
    "mssql": ("mssql", ("mssql", "mssql-scratch"), "1/2"),
    "mssql-express": ("mssql", ("mssql", "mssql-express", "mssql-scratch"), "0/1"),
    "resolver-mssql": ("mssql", ("mssql", "mssql-scratch"), None),
}
# A runner given this first argument runs the rest of its arguments instead of its suite.
PROOF_COMMAND = "--proof-command"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def selector(value):
    require(re.fullmatch(r"[0-9]+/[1-9][0-9]*", value), "shard must be zero-based i/N")
    index, count = map(int, value.split("/"))
    require(index < count, "shard index must be less than its count")
    return index, count


def fixture_env(suite, index, source, kinds=None):
    """Assign names and ports to the suite's fixtures, or to `kinds` of them only."""
    env = dict(source)
    prefix = env.get("PBPS_LIVE_PREFIX") or "pbps-live"
    low, high = ephemeral_ports()
    fixtures = [f for f in FIXTURES[suite] if kinds is None or f[2] in kinds]
    for name, port, kind, default in fixtures:
        base = env.get(name)
        env[name] = f"{base}-s{index}" if base else f"{prefix}s{index}-{kind}"
        if name == "PBPS_TEST_MSSQL_SCRATCH_NAME" and not base:
            env[name] = env["PBPS_TEST_MSSQL_NAME"] + "-scratch"
        require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", env[name]), "invalid fixture name")
        env[port] = str(int(env.get(port) or default) + 10 * index)
        require(0 < int(env[port]) < 65536, "fixture port outside 1..65535")
        require(not low <= int(env[port]) <= high,
                f"fixture {env[name]}: {port}={env[port]} overlaps host ephemeral range {low}..{high}")
    require(len({env[n] for n, _, _, _ in fixtures}) == len(fixtures), "fixture names collide")
    require(len({env[p] for _, p, _, _ in fixtures}) == len(fixtures), "fixture ports collide")
    return env


def ephemeral_ports():
    try:
        text = EPHEMERAL_RANGE.read_text()
    except OSError as error:
        raise ValueError(f"cannot read host ephemeral port range {EPHEMERAL_RANGE}: {error}") from error
    require(re.fullmatch(r"\s*[0-9]+\s+[0-9]+\s*", text), "unreadable host ephemeral port range")
    low, high = map(int, text.split())
    require(0 < low <= high < 65536, "invalid host ephemeral port range")
    return low, high


def container_names():
    result = subprocess.run(["docker", "ps", "-a", "--format", "{{.Names}}"],
                            text=True, capture_output=True)
    require(result.returncode == 0, f"cannot list fixture containers: {result.stderr.strip()}")
    names = result.stdout.splitlines()
    require(all(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", name) for name in names),
            "unreadable fixture container names")
    return set(names)


class FixtureRun:
    """Own only a fresh assignment, and stop its writers before removing it."""

    def __init__(self, names):
        self.names = set(names)
        self.processes = []
        self.lock = Lock()
        self.draining = Lock()
        self.stopped = False
        self.handlers = {}

    def __enter__(self):
        # Reusing a container would make an assignment insufficient proof of
        # ownership. Canonical runners may reuse; the whole-run driver may not.
        existing = self.names.intersection(container_names()) if self.names else set()
        require(not existing, "fixture containers already exist: " + ", ".join(sorted(existing)))
        for sig in (signal.SIGINT, signal.SIGTERM):
            self.handlers[sig] = signal.signal(sig, self.interrupt)
        return self

    def start(self, command, **kwargs):
        """Start a process group this run owns: stop() ends it before any removal."""
        with self.lock:
            require(not self.stopped, "fixture run interrupted")
            process = subprocess.Popen(command, start_new_session=True, **kwargs)
            self.processes.append(process)
        return process

    def run(self, command, **kwargs):
        process = self.start(command, **kwargs)
        self.settle(process)
        return process.wait()

    def settle(self, process):
        """Drain a started group before its leader is reaped."""
        try:
            # Leave the leader waitable until draining starts: its PID still
            # anchors ownership of the group even when only descendants run.
            try:
                os.waitid(os.P_PID, process.pid, os.WEXITED | os.WNOWAIT)
            except ChildProcessError:
                pass  # stop() already drained and reaped this owned group.
        finally:
            self.drain([process])

    def stop(self):
        with self.lock:
            self.stopped = True
            processes = list(self.processes)
        self.drain(processes)

    def drain(self, processes):
        # Workers and signal cleanup can observe the same exited leader. Only
        # one drainer may signal it; retirement requires confirmed group exit.
        with self.draining:
            with self.lock:
                processes = [p for p in processes if p in self.processes]
            self.drain_groups(processes)
            with self.lock:
                for process in processes:
                    self.processes.remove(process)

    def drain_groups(self, processes):
        if not processes:
            return
        deadline = time.monotonic() + RUNNER_STOP_GRACE_SECONDS
        for process in processes:
            try:
                os.killpg(process.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
        for process in processes:
            try:
                process.wait(timeout=max(0, deadline - time.monotonic()))
            except subprocess.TimeoutExpired:
                pass
        # A runner can exit before its TLS helper finishes removing its own
        # container. Keep the whole group alive for cleanup (DEC-2366.1).
        groups = [process.pid for process in processes]
        groups = self.wait_groups(groups, deadline)
        for pid in groups:
            try:
                os.killpg(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        killed_deadline = time.monotonic() + RUNNER_STOP_GRACE_SECONDS
        for process in processes:
            if process.pid in groups:
                try:
                    process.wait(timeout=max(0, killed_deadline - time.monotonic()))
                except subprocess.TimeoutExpired:
                    pass
        remaining = self.wait_groups(groups, killed_deadline)
        require(not remaining, "owned runner process groups did not exit: "
                + ", ".join(map(str, remaining)))

    @staticmethod
    def wait_groups(groups, deadline):
        while groups:
            remaining = []
            for pid in groups:
                try:
                    os.killpg(pid, 0)
                    remaining.append(pid)
                except ProcessLookupError:
                    pass
            groups = remaining
            delay = deadline - time.monotonic()
            if not groups or delay <= 0:
                break
            time.sleep(min(0.05, delay))
        return groups

    def interrupt(self, sig, frame):
        for handled in self.handlers:
            signal.signal(handled, signal.SIG_IGN)
        self.stop()
        raise InterruptedError(f"fixture run interrupted by {signal.Signals(sig).name}")

    def __exit__(self, *exception):
        # A repeated terminal signal must not interrupt removal halfway through.
        for sig in self.handlers:
            signal.signal(sig, signal.SIG_IGN)
        try:
            self.stop()
            remaining = self.names.intersection(container_names()) if self.names else set()
            errors = []
            for name in sorted(remaining):
                try:
                    result = subprocess.run(["docker", "rm", "-f", "-v", name],
                                            text=True, capture_output=True)
                    if result.returncode:
                        errors.append(f"{name}: {result.stderr.strip()}")
                except OSError as error:
                    errors.append(f"{name}: {error}")
            require(not errors, "fixture cleanup failed: " + "; ".join(errors))
        finally:
            for sig, handler in self.handlers.items():
                signal.signal(sig, handler)


def partition(names, count, identity, weights, pinned=False, *, round_robin=False):
    require(len(set(names)) == len(names), "duplicate name in --list output")
    groups = [[] for _ in range(count)]
    if round_robin:
        for index, name in enumerate(sorted(names)):
            groups[index % count].append(name)
    elif pinned:
        groups[0] = list(names)
    elif weights is not None:
        loads = [0.0] * count
        fallback = median(weights.values()) if weights else 1.0
        groups[0] = sorted(name for name in names if name in EXPRESS_TESTS)
        loads[0] = sum(weights.get(identity + ":" + name, fallback) for name in groups[0])
        remaining = [name for name in names if name not in EXPRESS_TESTS]
        for name in sorted(remaining, key=lambda n: (-weights.get(identity + ":" + n, fallback), n)):
            index = min(range(count), key=lambda i: (loads[i], i))
            groups[index].append(name)
            loads[index] += weights.get(identity + ":" + name, fallback)
    else:
        for name in names:
            digest = hashlib.sha256((identity + ":" + name).encode()).digest()
            index = 0 if name in EXPRESS_TESTS else int.from_bytes(digest, "big") % count
            groups[index].append(name)
    verify_union(names, groups)
    return [sorted(group) for group in groups]


def verify_express(groups):
    require(not EXPRESS_TESTS.intersection(name for group in groups[1:] for name in group),
            "Express-needing test assigned outside shard zero")


def preflight_express(count, weights, env):
    # These are fixture inventories, not an alternative runner command list.
    # Resolve exact names before any runner provisions a database container.
    real = shutil.which("cargo", path=env.get("PATH"))
    require(real is not None, "cargo is not installed")
    for cargo, expected in EXPRESS_INVENTORY.items():
        result = subprocess.run([real, *cargo, "--ignored", "--list", "--format=pretty", "--color=never"],
                                env=env, cwd=ROOT, text=True, stdout=subprocess.PIPE)
        require(result.returncode == 0, "Express fixture inventory failed")
        names = listed_tests(result.stdout)
        require(expected.issubset(names), "Express fixture inventory lacks a classified exact name")
        identity = hashlib.sha256(json.dumps(list(cargo)).encode()).hexdigest()[:24]
        verify_express(partition(names, count, identity, weights))
    return sorted(EXPRESS_TESTS)


def verify_union(names, groups):
    require(Counter(name for group in groups for name in group) == Counter(names),
            "shard union differs from --list (missing, extra or duplicate tests)")


def read_weights(path):
    if not path:
        return None
    file = Path(path)
    if not file.exists():
        require(not file.is_symlink(), "weights path is an unreadable dangling symlink")
        return None
    weights = json.loads(file.read_text())
    require(isinstance(weights, dict), "weights must be a JSON object")
    require(all(isinstance(k, str) and type(v) in (float, int) and math.isfinite(v) and v > 0
                for k, v in weights.items()), "weights must contain positive finite seconds")
    return weights


def libtest_args(args):
    require(args[:1] == ["test"] and "--" in args, "sharding requires cargo test with --")
    split = args.index("--")
    cargo, flags, listing = args[:split + 1], [], []
    tail = iter(args[split + 1:])
    for arg in tail:
        if arg in ("--skip", "--test-threads", "--format", "--color"):
            value = next(tail, None)
            require(value is not None, f"missing value for {arg}")
            if arg == "--skip":
                flags.extend([arg, value])
                listing.extend([arg, value])
        elif arg.startswith("--skip=") or arg in ("--ignored", "--include-ignored"):
            flags.append(arg)
            listing.append(arg)
        elif arg == "--exact" or arg.startswith(("--test-threads=", "--format=", "--color=")):
            if arg == "--exact":
                listing.append(arg)
        else:
            # Positive filters are used by enumeration, then replaced by the
            # assigned exact names. Keeping them would OR extra tests back in.
            require(not arg.startswith("-"), f"unsupported shard-mode libtest option: {arg}")
            listing.append(arg)
    return cargo, flags, listing


def listed_tests(output):
    names = re.findall(r"^(.+): test$", output, re.MULTILINE)
    summaries = re.findall(r"^([0-9]+) tests?, ([0-9]+) benchmarks?$", output, re.MULTILINE)
    require(len(summaries) == 1 and int(summaries[0][0]) == len(names)
            and int(summaries[0][1]) == 0, "unreadable or incomplete libtest --list output")
    require(len(set(names)) == len(names), "duplicate test in --list")
    return names


def git_output(root, *args):
    result = subprocess.run(["git", *args], cwd=root, text=True, capture_output=True)
    require(result.returncode == 0, f"git {args[0]} failed: {result.stderr.strip()}")
    return result.stdout


def tree_identity(root):
    """HEAD's tree id when the worktree is exactly that tree, else None (DEC-2553.1).

    An untracked file counts as a change: Cargo discovers `tests/*.rs` by name.
    `target` is excluded because gate worktrees symlink it to the build disk and
    `.gitignore` names it as a directory, so the link itself reads as untracked.
    """
    try:
        head = git_output(root, "rev-parse", "--verify", "HEAD^{tree}").strip()
        dirty = git_output(root, "status", "--porcelain", "--untracked-files=all",
                           "--", ".", ":(exclude)target")
    except (ValueError, OSError):
        return None
    return head if re.fullmatch(r"[0-9a-f]{40,64}", head) and not dirty else None


def inputs_digest(env):
    """Digest of what a verdict depends on and the head tree cannot prove.

    The tree proves every tracked file, including the lockfile, the runners and
    the image digests pinned in them. The toolchain that built the tests and the
    environment the runners and tests read are outside it.
    """
    def tool(command):
        result = subprocess.run(command, env=env, cwd=ROOT, text=True, capture_output=True)
        require(result.returncode == 0, f"{command[0]} failed: {result.stderr.strip()}")
        return result.stdout
    names = sorted(name for name in env
                   if name.upper() not in FIXTURE_VARIABLES | SCHEDULING_VARIABLES
                   and not name.upper().startswith("PBPS_LIVE_")
                   and (name.upper() in INPUT_NAMES or name.upper().startswith(INPUT_PREFIXES)))
    # Startup flags can disable Python assertions without changing sys.version.
    # Expiry depends on the UTC day even when EVENT and BASE_SHA stay unchanged.
    # rustc's commit and host identify the toolchain; cargo ships with it.
    body = {"version": 1, "rustc": tool(["rustc", "-vV"]), "python": sys.version, "python_executable": sys.executable,
            "python_flags": list(sys.flags), "expiry_day": datetime.datetime.now(datetime.timezone.utc).date().isoformat(),
            "env": {name: env[name] for name in names}}
    return hashlib.sha256(json.dumps(body, sort_keys=True).encode()).hexdigest(), names


def write_atomic(path, text):
    # A killed writer must not leave a truncated receipt that a resume would refuse.
    temporary = path.with_name(path.name + ".tmp")
    temporary.write_text(text)
    os.replace(temporary, path)


def read_json(path, what):
    try:
        return json.loads(path.read_text(), object_pairs_hook=RERUN.unique_object)
    except (OSError, ValueError) as error:
        raise ValueError(f"unreadable {what} {path}: {error}") from error


def check_row(row, path):
    names = lambda value: isinstance(value, list) and all(isinstance(n, str) for n in value)
    require(isinstance(row, dict) and all(
        key in row for key in ("args", "listed", "assigned", "reported", "valid", "tree", "inputs", "carried")),
        f"receipt {path} lacks the head identity or a field")
    require(names(row["args"]) and names(row["listed"]) and names(row["assigned"])
            and isinstance(row["valid"], bool) and isinstance(row["reported"], dict)
            and isinstance(row["carried"], dict), f"malformed receipt {path}")
    require(all(isinstance(r, dict) and r.get("status") in ("ok", "FAILED") for r in row["reported"].values())
            and all(isinstance(r, dict) and r.get("status") == "ok" for r in row["carried"].values()),
            f"malformed result in receipt {path}")


def shard_rows(directory):
    """Receipts plus durable pre-execution obligations (DEC-2584.1)."""
    rows = {p.stem: read_json(p, "receipt") for p in directory.glob("*.json")}
    for path in (directory / "expected").glob("*.json"):
        expected = read_json(path, "invocation assignment")
        fields = {"args", "identity", "listed", "groups", "assigned", "pinned", "tree", "inputs", "carried"}
        require(isinstance(expected, dict) and set(expected) == fields,
                f"malformed invocation assignment {path}")
        pending = dict(expected, reported={}, seconds=0.0, valid=False, interrupted=True)
        check_row(pending, path)
        row = rows.get(path.stem)
        if row is not None:
            check_row(row, path.parent.parent / path.name)
            require(row["tree"] == expected["tree"] and row["inputs"] == expected["inputs"],
                    f"receipt {path.stem} was written for another head or inputs")
        require(row is None or all(row.get(k) == v for k, v in expected.items()),
                f"receipt disagrees with invocation assignment {path}")
        if row is None:
            rows[path.stem] = dict(pending, pending=True)
    return rows


def load_inherited(previous, manifest, tree, inputs, suites):
    """The evidence a resumed run was itself given, so a chain keeps every link.

    The previous run's receipts only cover what it ran; what it inherited sits
    in its `resume-input.json`. The manifest holds that file's digest, so a
    snapshot edited afterwards is refused, and the snapshot repeats the head
    and inputs it was validated against, so every link answers to the same ones.
    """
    link = manifest.get("resumed_from")
    if link is None:
        return {}
    require(isinstance(link, dict) and isinstance(link.get("run_id"), str)
            and isinstance(link.get("snapshot_sha256"), str),
            "the previous run's manifest has no digest of its resume snapshot")
    path = previous / SNAPSHOT
    try:
        raw = path.read_bytes()
    except OSError as error:
        raise ValueError(f"unreadable resume snapshot {path}: {error}") from error
    require(hashlib.sha256(raw).hexdigest() == link["snapshot_sha256"],
            f"resume snapshot {path} does not match its digest")
    snapshot = read_json(path, "resume snapshot")
    require(isinstance(snapshot, dict) and isinstance(snapshot.get("keys"), dict)
            and set(snapshot["keys"]) <= set(suites), "malformed resume snapshot")
    require(snapshot.get("run_id") == link["run_id"], "resume snapshot belongs to another run")
    require(snapshot.get("tree") == tree and snapshot.get("inputs") == inputs,
            "resume snapshot was written for another head or inputs")
    for entries in snapshot["keys"].values():
        require(isinstance(entries, dict), "malformed resume snapshot")
        for entry in entries.values():
            ok = isinstance(entry, dict) and isinstance(entry.get("ok"), dict) and isinstance(entry.get("listed"), list)
            require(ok and all(isinstance(n, str) for n in entry["listed"]) and set(entry["ok"]) <= set(entry["listed"])
                    and all(isinstance(r, dict) and r.get("status") == "ok" for r in entry["ok"].values()),
                    "malformed resume snapshot")
    return snapshot["keys"]


def receipt_selector(args):
    return tuple(args) if args[:1] in (["python"], ["cargo-check"]) else tuple(libtest_args(args)[0])


def load_resume(previous, tree, inputs, suites, flakes, unregistered=None):
    """Read what a previous run on this head proved; refuse anything else (DEC-2553.1).

    A missing receipt only means a name is not proven yet. A receipt that is
    unreadable, malformed, from another head or inputs, or that disagrees with
    its siblings refuses the whole resume. `flakes` maps (cargo, name) to its
    register entry. Returns (proven, failures, waived): proven names per suite
    and invocation key, FAILED totals per head, and the register entries used.
    """
    unregistered = unregistered or {}
    used, new_targeted = set(), []
    previous = Path(previous)
    manifest = read_json(previous / MANIFEST, "manifest")
    require(isinstance(manifest, dict) and manifest.get("version") == 1
            and isinstance(manifest.get("run_id"), str), "unsupported previous manifest")
    for name, value in (("tree", tree), ("inputs", inputs)):
        require(isinstance(manifest.get(name), str) and manifest[name],
                f"the previous run has no {name} identity (dirty or unreadable)")
        require(value is not None, f"this run has no {name} identity (dirty or unreadable)")
        require(manifest[name] == value, f"previous {name} {manifest[name][:12]} != current {value[:12]}"
                + (f" (environment: {', '.join(manifest.get('inputs_env', []))})" if name == "inputs" else ""))
    require(sorted(manifest.get("suites", [])) == sorted(suites),
            f"the previous run covered {manifest.get('suites')}, not {suites}")
    history = manifest.get("failed", {})
    require(isinstance(history, dict), "malformed failure history")
    inherited = load_inherited(previous, manifest, tree, inputs, suites)
    targeted = manifest.get("targeted", [])
    require(isinstance(targeted, list) and all(isinstance(e, dict) and isinstance(e.get("cargo"), list)
            and isinstance(e.get("test"), str) and e.get("suite") in suites
            and isinstance(e.get("invocation"), str) for e in targeted), "malformed targeted rerun history")
    attempted = {(tuple(e["cargo"]), e["test"]) for e in targeted}
    proven, failures, waived, refused = {}, {}, [], []
    for suite in suites:
        directory = previous / suite
        require(directory.is_dir(), f"the previous output has no {suite} receipts")
        for shard in sorted(directory.iterdir()):
            if shard.is_dir():
                pending = shard / "tls-cleanup.pending"
                try:
                    pending.lstat()
                except FileNotFoundError:
                    continue
                raise ValueError(f"unconfirmed TLS fixture removal: {pending}")
        rows = {}
        for shard in sorted(directory.iterdir()):
            if not shard.is_dir():
                continue
            for key, row in shard_rows(shard).items():
                check_row(row, shard / key)
                require(row["tree"] == tree and row["inputs"] == inputs,
                        f"receipt {shard / key} was written for another head or inputs")
                rows.setdefault(key, []).append(row)
        before = inherited.get(suite, {})
        for key, group in rows.items():
            first = group[0]
            require(all(row["args"] == first["args"] and sorted(row["listed"]) == sorted(first["listed"])
                        and row["carried"] == first["carried"] for row in group),
                    f"receipts of invocation {key} disagree")
            base = before.get(key)
            require(base is None or base["listed"] == sorted(first["listed"]),
                    f"receipts of invocation {key} disagree with the inherited list")
            # What the run carried is exactly what its snapshot proved, so the
            # receipts already hold the inherited names.
            require(first["carried"] == (base["ok"] if base else {}),
                    f"receipts of invocation {key} carry what the inherited snapshot never proved")
            ok = dict(first["carried"])
            counts = dict(history.get(suite, {}).get(key, {}))
            cargo = receipt_selector(first["args"])
            failed = set()
            for row in group:
                for name, result in row["reported"].items():
                    if result["status"] == "FAILED":
                        failed.add(name)
                        counts[name] = counts.get(name, 0) + 1
                        flake = flakes.get((cargo, name))
                        selected = (cargo, name)
                        if selected in attempted:
                            refused.append(f"{suite}: targeted rerun failed: {name}")
                        elif flake is None and selected in unregistered and counts[name] == 1:
                            used.add(selected)
                            new_targeted.append(dict(unregistered[selected], suite=suite, invocation=key))
                        elif flake is None or counts[name] > MAX_FLAKE_FAILURES:
                            refused.append(f"{suite}: {name}")
                        else:
                            # The selected output can predate a targeted attempt
                            # in another resume chain or worktree (DEC-2651.1).
                            require(not RERUN.claimed(ROOT, tree, cargo, name),
                                    f"targeted rerun already attempted on this head: {name}; "
                                    "fix it and run a new full gate")
                            waived.append(flake)
                    elif row["valid"]:
                        ok[name] = {"status": "ok", "seconds": result["seconds"], "run": manifest["run_id"]}
            for name in failed:
                ok.pop(name, None)
            proven.setdefault(suite, {})[key] = {"listed": sorted(first["listed"]), "ok": ok}
            failures.setdefault(suite, {})[key] = {n: c for n, c in counts.items() if c}
        # An invocation this run never reached keeps what the chain proved and failed.
        for key, entry in before.items():
            proven.setdefault(suite, {}).setdefault(key, {"listed": entry["listed"], "ok": dict(entry["ok"])})
        for key, counts in history.get(suite, {}).items():
            failures.setdefault(suite, {}).setdefault(key, counts)
    require(not refused, "FAILED outside the unexpired known-flake register, or failed more than "
            f"{MAX_FLAKE_FAILURES} times on this head: " + ", ".join(sorted(set(refused))))
    require(used == set(unregistered), "rerun evidence must name exactly the unregistered FAILED checks")
    for entry in targeted:
        name = entry["test"]
        proven_entry = proven.get(entry["suite"], {}).get(entry["invocation"], {})
        # Do not turn an interrupted targeted attempt into a second retry.
        # A carried proof remains sufficient on a later, unrelated resume.
        require(name in proven_entry.get("ok", {}),
                f"targeted rerun has no passing receipt: {name}; fix it and run a new full gate")
    manifest = dict(manifest, targeted=[*targeted, *new_targeted])
    return proven, failures, waived, manifest


def run_tests(command, assigned, *, on_failure=None, env=None, start=subprocess.Popen, settle=None):
    reported, summaries, duplicates, headers = {}, [], [], []
    active = False
    started = last = time.monotonic()
    # The commutation harness writes directly to stderr during passing tests.
    # Merging it here splits libtest's partial "test name ... " stdout line.
    with start(command, stdout=subprocess.PIPE, stderr=None, env=env,
               text=True, bufsize=1) as process:
        for line in process.stdout:
            header = re.fullmatch(r"running ([0-9]+) tests?\n?", line)
            if header:
                headers.append(int(header[1]))
                active = True
            if line.strip() == "failures:" or line.startswith("test result:"):
                active = False
            match = re.fullmatch(r"test (.+) \.\.\. (ok|FAILED)\n?", line)
            if match and active:
                name, status = match.groups()
                if name in reported:
                    duplicates.append(name)
                now = time.monotonic()
                reported[name] = {"status": status, "seconds": max(now - last, 0.000001)}
                last = now
                if status == "FAILED" and on_failure is not None:
                    on_failure(reported)
            if line.startswith("test result:"):
                summaries.append(line.strip())
            # Observed failures must reach the existing receipt protocol before
            # the line is forwarded: the proxy can die before its final receipt.
            print(line, end="", flush=True)
        # An owned group is drained while its leader still holds the group id;
        # reaping first would let a later signal reach a reused one.
        if settle is not None:
            settle(process)
        code = process.wait()
    passed = sum(r["status"] == "ok" for r in reported.values())
    failed = len(reported) - passed
    valid = (headers == [len(assigned)] and not duplicates and set(reported) == set(assigned)
        and len(summaries) == 1 and re.fullmatch(
        rf"test result: {'FAILED' if failed else 'ok'}\. {passed} passed; {failed} failed; "
        r"0 ignored; 0 measured; [0-9]+ filtered out; finished in .+", summaries[0])
        and (code == 0) == (failed == 0))
    # A clean prefix ending without libtest's summary is a lost invocation,
    # not proof that its printed ok names passed (DEC-2584.1).
    interrupted = (headers == [len(assigned)] and not duplicates and not summaries
                   and bool(assigned) and set(reported) <= set(assigned) and code != 0)
    return reported, code, time.monotonic() - started, bool(valid), interrupted


def ci_shard(value, args, *, expected_tests=None, output=None, allow_empty=False):
    """Use CI's existing services; this path never owns fixture containers."""
    index, count = selector(value)
    require(not allow_empty or output is not None, "empty CI shares require audited receipts")
    cargo, flags, listing = libtest_args(args)
    require("--ignored" in listing and "--include-ignored" not in listing,
            "CI shards require --ignored tests")
    real = shutil.which("cargo")
    require(real is not None, "cargo is not installed")
    enumeration = subprocess.run([real, *cargo, *listing, "--list", "--format=pretty", "--color=never"],
                                 text=True, stdout=subprocess.PIPE)
    require(enumeration.returncode == 0, "cargo --list failed")
    names = listed_tests(enumeration.stdout)
    require(names, "CI --ignored --list contains zero tests")
    if expected_tests is not None:
        require(len(names) == expected_tests,
                f"expected {expected_tests} tests, listed {len(names)}")
    groups = partition(names, count, "", None, round_robin=True)
    assigned = groups[index]
    print(f"ci shard {index}/{count}: {len(assigned)}/{len(names)} tests", flush=True)
    require(assigned or allow_empty, "CI shard has no assigned tests")
    reported, code, seconds, valid, interrupted = {}, 0, 0.0, True, False
    if assigned:
        reported, code, seconds, valid, interrupted = run_tests(
            [real, *cargo, *flags, "--exact", "--test-threads=1", "--format=pretty",
             "--color=never", *assigned], assigned)
    if output is not None:
        root = Path(output) / str(index)
        root.mkdir(parents=True, exist_ok=True)
        key = hashlib.sha256(json.dumps(args).encode()).hexdigest()[:24]
        path = root / (key + ".json")
        require(not path.exists(), "CI invocation already has a receipt")
        receipt = {"args": args, "identity": key, "listed": names, "groups": groups,
                   "assigned": assigned, "reported": reported, "pinned": False,
                   "seconds": seconds, "valid": valid}
        path.write_text(json.dumps(receipt, indent=2) + "\n")
    require(valid, "assigned tests or their libtest summary were not reported exactly once")
    return code


def stop_interrupted_cargo(code):
    # Listing and execution must both stop the runner, rather than become an
    # ordinary status 1 in the proxy's validation-error handler.
    if code < 0 or code >= 128:
        raise SystemExit(128 - code if code < 0 else code)


def cargo_proxy(args):
    env = os.environ
    index, count = selector(env["PBPS_LIVE_SHARD"])
    root = Path(env["PBPS_LIVE_SHARD_DIR"])
    real = env["PBPS_LIVE_REAL_CARGO"]
    cargo, flags, listing = libtest_args(args)
    identity = hashlib.sha256(json.dumps(cargo).encode()).hexdigest()[:24]
    invocation = invocation_id(args)
    # TLS repeats one exact command with three different trust inputs. Preserve
    # each occurrence as its own obligation instead of overwriting its receipt.
    occurrence = len(set(p.stem for directory in (root, root / "expected")
                         for p in directory.glob(invocation + "-*.json")))
    key = f"{invocation}-{occurrence}"
    enumeration = subprocess.run([real, *cargo, *listing, "--list", "--format=pretty", "--color=never"],
                                 text=True, stdout=subprocess.PIPE)
    stop_interrupted_cargo(enumeration.returncode)
    require(enumeration.returncode == 0, "cargo --list failed")
    names = listed_tests(enumeration.stdout)
    pinned = env.get("PBPS_LIVE_PINNED") == "1"
    carried, remaining = resumed(env, key, names), names
    if carried:
        remaining = [name for name in names if name not in carried]
    groups = partition(remaining, count, identity, read_weights(env.get("PBPS_LIVE_WEIGHTS")), pinned)
    verify_express(groups)
    assigned = groups[index]
    # Publish the obligation before a test (or its proxy) can be killed. A
    # missing final receipt must remain visible even on a single-shard run.
    tree = tree_identity(ROOT)
    expected = {"args": args, "identity": identity, "listed": names, "groups": groups,
                "assigned": assigned, "pinned": pinned,
                "tree": tree if tree == env.get("PBPS_LIVE_TREE") else None,
                "inputs": env.get("PBPS_LIVE_INPUTS"), "carried": carried}
    directory = root / "expected"
    directory.mkdir(exist_ok=True)
    write_atomic(directory / (key + ".json"), json.dumps(expected, indent=2) + "\n")
    print(f"shard {index}/{count} {key}: {len(assigned)}/{len(names)} tests", flush=True)
    if carried and not assigned:
        # A caller that checks per-test output sees nothing for a name proven
        # earlier; this line is its cue to ask `carried_attestation`.
        print(CARRIED_LINE + key, flush=True)
    def save_receipt(reported, seconds, valid, interrupted):
        # A provisional FAILED receipt is invalid proof of ok-ness, but resume
        # already treats its FAILED result as authoritative failure evidence.
        tree = tree_identity(ROOT)
        receipt = {"args": args, "identity": identity, "listed": names, "groups": groups,
                   "assigned": assigned, "reported": reported, "pinned": pinned, "seconds": seconds,
                   "valid": valid, "tree": tree if tree == env.get("PBPS_LIVE_TREE") else None,
                   "inputs": env.get("PBPS_LIVE_INPUTS"), "carried": carried, "interrupted": interrupted}
        write_atomic(root / (key + ".json"), json.dumps(receipt, indent=2) + "\n")

    reported, code, seconds, valid, interrupted = {}, 0, 0.0, True, False
    if assigned:
        reported, code, seconds, valid, interrupted = run_tests(
            [real, *cargo, *flags, "--exact", "--test-threads=1", "--format=pretty",
             "--color=never", *assigned], assigned,
            on_failure=lambda results: save_receipt(results, 0.0, False, False))
    save_receipt(reported, seconds, valid, interrupted)
    # Preserve loss evidence before an interruption stops the shell runner.
    stop_interrupted_cargo(code)
    require(valid, "assigned tests or their libtest summary were not reported exactly once")
    return code


def invocation_id(args):
    return hashlib.sha256(json.dumps(args).encode()).hexdigest()[:24]


def carried_attestation(output, args, env, occurrence):
    """The names a validated resume carried for exactly this proxied cargo call.

    A runner that checks the proxy's per-test output after the call cannot see
    a name that was proven earlier, because nothing ran. It may accept the call
    only here: the proxy printed `CARRIED_LINE` for the key this call must have
    (its arguments and occurrence), and that key's receipt confirms, against the
    run's own resume snapshot, head and inputs, that the whole list was carried
    and nothing ran. Anything else, including a run without `--resume`, is None.
    """
    key = f"{invocation_id(args)}-{occurrence}"
    if CARRIED_LINE + key not in output.splitlines():
        return None
    try:
        row = read_json(Path(env["PBPS_LIVE_SHARD_DIR"]) / (key + ".json"), "receipt")
        check_row(row, key)
        proof = read_json(Path(env["PBPS_LIVE_RESUME"]), "resume snapshot")["keys"][env["PBPS_LIVE_SUITE"]][key]
    except (KeyError, TypeError, ValueError):
        return None
    identity = row["tree"] is not None and (row["tree"], row["inputs"]) == (
        env.get("PBPS_LIVE_TREE"), env.get("PBPS_LIVE_INPUTS"))
    same = row["args"] == args and sorted(row["listed"]) == proof.get("listed")
    carried = row["carried"] and row["carried"] == {n: proof["ok"][n] for n in row["listed"] if n in proof["ok"]}
    nothing_ran = row["valid"] and not row["assigned"] and not row["reported"]
    return sorted(row["carried"]) if identity and same and carried and nothing_ran else None


def resumed(env, key, names):
    """The names an earlier run of this head already proved for this invocation."""
    path = env.get("PBPS_LIVE_RESUME")
    if not path:
        return {}
    snapshot = read_json(Path(path), "resume snapshot")
    require(isinstance(snapshot, dict) and isinstance(snapshot.get("keys"), dict),
            "unreadable resume snapshot")
    entry = snapshot["keys"].get(env["PBPS_LIVE_SUITE"], {}).get(key)
    if entry is None:
        return {}
    require(sorted(names) == entry["listed"], "the test list changed since the previous run")
    return {name: entry["ok"][name] for name in names if name in entry["ok"]}


def shard(suite, extra):
    index, count = selector(os.environ["PBPS_LIVE_SHARD"])
    env = fixture_env(suite, index, os.environ)
    # Shell guards for obligations pinned to shard zero need the same index
    # spelling as the integer used by the partition, including accepted zeros.
    env["PBPS_LIVE_SHARD"] = f"{index}/{count}"
    root = Path(env.get("PBPS_LIVE_SHARD_DIR") or tempfile.mkdtemp(prefix="pbps-live-shard-"))
    root.mkdir(parents=True, exist_ok=True)
    require(not list(root.glob("*.json")), "shard output directory already has receipts")
    real = shutil.which("cargo")
    require(real, "cargo is not available")
    proxy = root / "bin" / "cargo"
    proxy.parent.mkdir()
    proxy.write_text(f"#!{sys.executable}\nimport os, sys\nos.execv({sys.executable!r}, "
                     f"[{sys.executable!r}, {str(SCRIPT)!r}, 'cargo', *sys.argv[1:]])\n")
    proxy.chmod(0o755)
    env.update(PBPS_LIVE_ACTIVE="1", PBPS_LIVE_REAL_CARGO=real, PBPS_LIVE_SUITE=suite,
               PBPS_LIVE_SHARD_DIR=str(root), PATH=str(proxy.parent) + os.pathsep + env["PATH"])
    result = subprocess.run(["bash", str(ROOT / "scripts" / RUNNERS[suite]), *extra], cwd=ROOT, env=env)
    receipts = [json.loads(p.read_text()) for p in root.glob("*.json")]
    # A resumed shard may have nothing left; it must still have run every invocation.
    require(receipts if env.get("PBPS_LIVE_RESUME") else any(r["assigned"] for r in receipts),
            "shard is empty for the whole suite")
    return result.returncode


def audit(suite_root, count, *, expected_invocations=None, missing=None):
    receipts = [shard_rows(suite_root / str(i)) for i in range(count)]
    if expected_invocations is not None:
        require(all(len(shard) == expected_invocations for shard in receipts),
                "unexpected invocation receipt count")
    # A resumed run may leave a shard nothing to run; it must still have receipts.
    resumed = any(row.get("carried") for shard in receipts for row in shard.values())
    require(missing is not None and any(receipts) or
            all(shard if resumed else any(r["assigned"] for r in shard.values()) for shard in receipts),
            "a shard is empty for the whole suite")
    passed = failed = carried_total = 0
    measured = {}
    for key in sorted(set().union(*(set(shard) for shard in receipts))):
        rows = [shard.get(key) for shard in receipts]
        reference = next(row for row in rows if row is not None)
        require(missing is not None or all(row is not None for row in rows) or
                reference["pinned"] and rows[0] is not None
                and all(row is None for row in rows[1:]), "missing invocation receipt")
        carried = reference.get("carried", {})
        require(isinstance(carried, dict) and all(isinstance(r, dict) and r.get("status") == "ok"
                                                    for r in carried.values()),
                "a carried name is not ok")
        groups = []
        require(len(reference["groups"]) == count, "partition has the wrong shard count")
        absent = []
        for index, row in enumerate(rows):
            if row is None:
                assigned = reference["groups"][index]
                require(not reference["pinned"] or index == 0 or not assigned,
                        "pinned invocation assigned outside shard zero")
                groups.append(assigned)
                absent.extend(assigned)
                continue
            require(all(row[k] == reference[k] for k in ("args", "identity", "listed", "groups", "pinned")),
                    "shards disagree about the invocation or partition")
            require(row.get("carried", {}) == carried, "shards disagree about the carried names")
            require(row["assigned"] == row["groups"][index], "assignment differs from partition")
            lost = (not row["valid"] and row.get("interrupted") is True
                    and bool(row["assigned"]) and set(row["reported"]) <= set(row["assigned"]))
            require(missing is not None or not row.get("pending"),
                    f"missing invocation receipt {key}: " + ", ".join(row["assigned"]))
            require(row["valid"] or missing is not None and lost,
                    "libtest reports or summary are incomplete")
            require(set(row["reported"]) <= set(row["assigned"]), "unassigned test reported a result")
            require(missing is not None and lost or set(row["assigned"]) == set(row["reported"]),
                    "assigned test has no result")
            require(all(r["status"] in ("ok", "FAILED") for r in row["reported"].values()),
                    "test did not report ok/FAILED")
            groups.append(row["assigned"])
            if missing is not None and lost:
                # Match load_resume: an invalid receipt proves none of its names.
                absent.extend(row["assigned"])
            for name, result in row["reported"].items():
                passed += result["status"] == "ok"
                failed += result["status"] == "FAILED"
                measured[row["identity"] + ":" + name] = result["seconds"]
        require(not set(carried).intersection(name for group in groups for name in group),
                "a carried name ran again")
        verify_union(reference["listed"], [*groups, sorted(carried)])
        verify_express(groups)
        if absent:
            missing[key] = sorted(absent)
        passed += len(carried)
        carried_total += len(carried)
    result = {"passed": passed, "failed": failed, "union": "exact"}
    if carried_total:
        result["carried"] = carried_total
    return result, measured


def register_flakes(ref):
    """The unexpired register entries of `ref`, keyed by (cargo prefix, test name)."""
    import known_flakes
    entries = known_flakes.load(git_output(ROOT, "show", f"{ref}:{REGISTER}"))
    return known_flakes.active(entries, datetime.datetime.now(datetime.timezone.utc).date())


def available_gb():
    # Linux's MemAvailable includes reclaimable cache; MemFree does not.
    output = subprocess.check_output(["free", "-m"], text=True)
    rows = [line.split() for line in output.splitlines() if line.startswith("Mem:")]
    require(len(rows) == 1 and len(rows[0]) == 7, "unreadable memory availability")
    return int(rows[0][-1]) / 1024


def shard_counts(suites, memory, mssql=None, pg=None):
    require(math.isfinite(memory) and memory > 0, "available memory must be positive and finite")
    counts = {}
    for suite, requested in (("mssql", mssql), ("pg", pg)):
        if suite in suites and requested is not None:
            require(requested > 0, "shard count must be positive")
            require(suite != "mssql" or requested <= 4, "at most four SQL Server shards are supported")
            counts[suite] = requested
    if "pg" in suites and "pg" not in counts:
        reserve = mssql_memory(counts.get("mssql", 1)) if "mssql" in suites else 0
        counts["pg"] = max(1, min(4, int((memory - reserve) // PG_SHARD_GIB)))
    if "mssql" in suites and "mssql" not in counts:
        remaining = memory - PG_SHARD_GIB * counts.get("pg", 0)
        counts["mssql"] = max(1, min(4, 1 + int((remaining - MSSQL_SET_GIB) // MSSQL_WITHOUT_EXPRESS_GIB)))
    required = mssql_memory(counts.get("mssql", 0)) + PG_SHARD_GIB * counts.get("pg", 0)
    require(required <= memory,
            f"shards need about {required} GiB; only {memory:.2f} GiB is available")
    return counts


def mssql_memory(count):
    return MSSQL_SET_GIB + (count - 1) * MSSQL_WITHOUT_EXPRESS_GIB if count else 0


def sample_memory(stop, samples, errors):
    while not stop.wait(MEMORY_SAMPLE_SECONDS):
        try:
            samples.append(available_gb())
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            errors.append(str(error))
            return


def drive(args, *, automatic=True):
    selected = args.suite if isinstance(args.suite, list) else [args.suite]
    suites = [suite for item in selected for suite in (RUNNERS if item == "all" else [item])]
    require(len(suites) == len(set(suites)), "duplicate suite selection")
    memory = available_gb()
    counts = shard_counts(suites, memory, args.mssql_shards, args.pg_shards)
    counts.update({suite: 1 for suite in suites if suite in ("python", "cargo")})
    print(f"available memory: {memory:.2f} GiB; shards: "
          + ", ".join(f"{suite}={counts[suite]}" for suite in suites), flush=True)
    env = dict(os.environ, PBPS_LIVE_PREFIX=args.prefix)
    if "cargo" in suites:
        # Match quick's snapshot policy for both execution and its input digest.
        env.update(INSTA_UPDATE="no", INSTA_FORCE_PASS="0")
        RERUN.cargo_check(ROOT)
    # Identity and resume evidence are settled before anything is created, so a
    # refused resume leaves no output directory behind (DEC-2553.1).
    tree = tree_identity(ROOT)
    try:
        inputs, inputs_env = inputs_digest(env)
    except (ValueError, OSError):
        inputs, inputs_env = None, []
    run_id = uuid.uuid4().hex
    previous = getattr(args, "resume", None)
    evidence_path = getattr(args, "rerun_unregistered", None)
    require(not evidence_path or previous, "--rerun-unregistered requires --resume")
    unregistered = RERUN.load(evidence_path, ROOT, tree, inputs)
    proven, failures, waived, origin = {}, {}, [], None
    if previous:
        require(args.output and Path(previous).resolve() != Path(args.output).resolve(),
                "--resume needs a fresh --output of its own")
        proven, failures, waived, origin = load_resume(
            previous, tree, inputs, suites, register_flakes(getattr(args, "flakes_ref", "origin/master")),
            unregistered)
    output = Path(args.output or tempfile.mkdtemp(prefix="pbps-live-shards-"))
    continuation = (not automatic and previous
                    and Path(previous).resolve() == (output / "original").resolve())
    require(not output.exists() or not any(output.iterdir()) or continuation
            and {p.name for p in output.iterdir()} == {"original"},
            "driver output directory is not fresh")
    if unregistered:
        RERUN.claim(ROOT, tree, unregistered)
    output.mkdir(parents=True, exist_ok=True)
    weights = read_weights(args.weights)
    # One immutable snapshot for the whole run prevents different shards from
    # repartitioning as measurements are published by another run.
    snapshot = output / "weights-input.json"
    require(not snapshot.exists(), "driver output directory is not fresh")
    snapshot.write_text(json.dumps(weights))
    if weights is None:
        env.pop("PBPS_LIVE_WEIGHTS", None)
    else:
        env["PBPS_LIVE_WEIGHTS"] = str(snapshot.resolve())
    env["PBPS_LIVE_RUN"] = run_id
    for name, value in (("PBPS_LIVE_TREE", tree), ("PBPS_LIVE_INPUTS", inputs)):
        if value is not None:
            env[name] = value
    resumed_from = None
    if previous:
        snapshot_path = output / SNAPSHOT
        text = json.dumps({"run_id": origin["run_id"], "tree": tree, "inputs": inputs, "keys": proven})
        write_atomic(snapshot_path, text)
        env["PBPS_LIVE_RESUME"] = str(snapshot_path.resolve())
        summary_path = Path(previous) / "summary.json"
        resumed_from = {"run_id": origin["run_id"], "output": str(Path(previous).resolve()),
                        "manifest_sha256": hashlib.sha256((Path(previous) / MANIFEST).read_bytes()).hexdigest(),
                        "snapshot_sha256": hashlib.sha256(text.encode()).hexdigest(),
                        "summary_sha256": (hashlib.sha256(summary_path.read_bytes()).hexdigest()
                                           if summary_path.exists() else None),
                        "flakes": [{k: f[k] for k in ("test", "cargo", "issue")} for f in waived]}
    write_atomic(output / MANIFEST, json.dumps(
        {"version": 1, "run_id": run_id, "started": datetime.datetime.now(datetime.timezone.utc).isoformat(),
         "suites": suites, "shards": counts, "tree": tree, "inputs": inputs, "inputs_env": inputs_env,
         "failed": failures, "resumed_from": resumed_from,
         "targeted": origin.get("targeted", []) if origin else []}, indent=2) + "\n")
    summary, measured = {}, {}
    used_names, used_ports = set(), set()
    tasks = []
    for suite in suites:
        count = counts[suite]
        suite_root = output / suite
        suite_root.mkdir()
        if suite in ("python", "cargo"):
            tasks.append((suite, 0))
            continue
        identities = [fixture_env(suite, i, env) for i in range(count)]
        for slot in (0, 1):
            selected = [settings[fixture[slot]] for settings in identities for fixture in FIXTURES[suite]]
            used = used_names if slot == 0 else used_ports
            require(len(selected) == len(set(selected)) and not used.intersection(selected),
                    "fixture identities overlap across shards or suites")
            used.update(selected)
        tasks.extend((suite, index) for index in range(count))

    express = preflight_express(counts["mssql"], weights, env) if "mssql" in suites else []

    def launch(task):
        suite, index = task
        started = time.monotonic()
        suite_root = output / suite
        shard_dir = (suite_root / str(index)).resolve()
        shard_env = dict(env, PBPS_LIVE_SHARD=f"{index}/{counts[suite]}",
                         PBPS_LIVE_SHARD_DIR=str(shard_dir), PBPS_LIVE_SUITE=suite)
        try:
            with (suite_root / f"{index}.log").open("w") as log:
                command = ([sys.executable, str(SCRIPT), "check-shard", suite] if suite in ("python", "cargo") else
                           ["bash", str(ROOT / "scripts" / RUNNERS[suite])])
                code = fixtures.run(command, cwd=ROOT,
                                    env=shard_env, stdout=log, stderr=subprocess.STDOUT)
        except OSError as error:
            print(f"{suite}/{index}: {error}", file=sys.stderr, flush=True)
            code = 1
        return suite, index, code, started, time.monotonic()

    started = time.monotonic()
    # Submit every shard before waiting: a slow SQL Server must not delay PG,
    # and one failed suite must not prevent the other's results being audited.
    memory_samples, memory_errors = [memory], []
    stop = Event()
    sampler = Thread(target=sample_memory, args=(stop, memory_samples, memory_errors))
    with FixtureRun(used_names) as fixtures:
        try:
            sampler.start()
            # Keep the ordinary Cargo step ahead of live load, as the local gate
            # did before receipts. A failed check still leaves live obligations.
            finished = [launch(task) for task in tasks if task[0] == "cargo"]
            remaining = [task for task in tasks if task[0] != "cargo"]
            if remaining:
                with ThreadPoolExecutor(max_workers=len(remaining) if automatic else 1) as pool:
                    finished.extend(pool.map(launch, remaining))
        finally:
            stop.set()
            if sampler.ident is not None:
                sampler.join()
    failed = bool(memory_errors)
    for suite in suites:
        count = counts[suite]
        suite_root = output / suite
        runs = [run for run in finished if run[0] == suite]
        codes = [run[2] for run in runs]
        try:
            result, timings = audit(suite_root, count)
        except (ValueError, OSError, LookupError, TypeError, AttributeError) as error:
            statuses = []
            for path in suite_root.glob("*/*.json"):
                try:
                    row = json.loads(path.read_text())
                    statuses.extend(r["status"] for r in row["reported"].values())
                except (ValueError, OSError, LookupError, TypeError, AttributeError):
                    pass
            result = {"passed": statuses.count("ok"), "failed": statuses.count("FAILED"),
                      "union": "failed", "error": str(error)}
            timings = {}
        first = min(run[3] for run in runs)
        last = max(run[4] for run in runs)
        result.update(seconds=last - first, shards=count, exits=codes,
                      shard_seconds={str(run[1]): run[4] - run[3] for run in runs},
                      start_seconds=first - started, end_seconds=last - started)
        summary[suite] = result
        measured.update(timings)
        print(f"{suite}: {result['passed']} passed; {result['failed']} failed; union {result['union']}; "
              f"{result['seconds']:.2f}s; logs {suite_root}", flush=True)
        failed |= bool(any(codes) or result["failed"] or result["union"] != "exact")
    elapsed = time.monotonic() - started
    summary["run"] = {"seconds": elapsed, "available_gib": memory, "shards": counts,
                      "minimum_available_gib": min(memory_samples), "memory_samples": len(memory_samples),
                      "memory_sample_seconds": MEMORY_SAMPLE_SECONDS, "memory_errors": memory_errors}
    summary["run"].update(run_id=run_id, tree=tree, inputs=inputs, resumed_from=resumed_from)
    if origin and origin.get("targeted"):
        summary["run"]["targeted"] = origin["targeted"]
    summary["run"]["express_tests_on_shard_zero"] = express
    (output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(f"total: {elapsed:.2f}s; minimum available memory: {min(memory_samples):.2f} GiB; "
          f"summary {output / 'summary.json'}", flush=True)
    if args.measure and not failed:
        weights = weights or {}
        weights.update(measured)
        Path(args.measure).write_text(json.dumps(weights, indent=2, sort_keys=True) + "\n")
    if failed and automatic and not set(suites).intersection(("python", "cargo")) and not unregistered:
        try:
            missing = lost_tests(output, summary, tree, inputs)
        except (ValueError, OSError, LookupError, TypeError, AttributeError) as error:
            print(f"no automatic rerun: {error}", flush=True)
        else:
            return rerun_missing(args, output, summary, missing, started)
    return int(failed)


def lost_tests(output, summary, tree, inputs):
    """Diagnose loss with the audit, then apply the ordinary resume proof checks."""
    require(not summary["run"]["memory_errors"], "memory sampling failed")
    missing = {}
    for suite, count in summary["run"]["shards"].items():
        gaps = {}
        checked, _ = audit(output / suite, count, missing=gaps)
        require(not checked["failed"], "FAILED in the first pass forbids automatic rerun")
        require(gaps or not any(summary[suite]["exits"]), "runner failed without lost results")
        missing[suite] = gaps
    require(any(missing.values()), "no lost names to rerun")
    # An empty waiver map deliberately rejects even registered flakes.
    # This also checks every receipt's identity and inherited evidence.
    load_resume(output, tree, inputs, list(missing), {})
    return missing


def rerun_missing(args, output, original_summary, missing, started):
    """One serial use of --resume, with both immutable evidence sets (DEC-2584.1)."""
    original = output / "original"
    require(not original.exists(), "original evidence directory already exists")
    original.mkdir()
    for name in (MANIFEST, SNAPSHOT, "weights-input.json", "summary.json", *missing):
        path = output / name
        if path.exists():
            path.rename(original / name)
    options = argparse.Namespace(**vars(args))
    options.resume = str(original)
    options.output = str(output)
    options.mssql_shards = options.pg_shards = 1
    # Freeze the same weights; they select neighbours, not proof identity.
    frozen_weights = read_json(original / "weights-input.json", "weights snapshot")
    options.weights = str(original / "weights-input.json") if frozen_weights is not None else None
    print("rerunning lost names once, serially; missed means no valid receipt; "
          f"original summary {original / 'summary.json'}", flush=True)
    code = drive(options, automatic=False)
    final = read_json(output / "summary.json", "rerun summary")
    before, after = original_summary["run"], final["run"]
    # A killed shard may never have reached a later pinned invocation. Its
    # authoritative --list appears for the first time during the continuation.
    for suite, gaps in missing.items():
        for path in (output / suite).glob("*/*.json"):
            row = read_json(path, "rerun receipt")
            if row["assigned"]:
                gaps[path.stem] = sorted(set(gaps.get(path.stem, [])) | set(row["assigned"]))
    after["automatic_rerun"] = {
        "original_run_id": before["run_id"], "rerun_run_id": after["run_id"],
        "original_summary": str((original / "summary.json").resolve()),
        "missed_definition": "no valid receipt", "names": missing}
    after["seconds"] = time.monotonic() - started
    after["minimum_available_gib"] = min(before["minimum_available_gib"], after["minimum_available_gib"])
    after["memory_samples"] += before["memory_samples"]
    write_atomic(output / "summary.json", json.dumps(final, indent=2) + "\n")
    print(f"combined gate: {after['seconds']:.2f}s; minimum available memory: "
          f"{after['minimum_available_gib']:.2f} GiB; summary {output / 'summary.json'}", flush=True)
    return code


def python_checks():
    """Whole Python steps of the CI lint/quick jobs, in execution order."""
    return RERUN.python_checks(ROOT)


def check_shard(suite="python"):
    env = os.environ
    root = Path(env["PBPS_LIVE_SHARD_DIR"])
    root.mkdir(parents=True)
    (root / "expected").mkdir()
    failed = False
    checks = [(["python", name], name) for name in python_checks()] if suite == "python" else [
        (RERUN.cargo_check(ROOT), RERUN.CARGO_CHECK)]
    for args, name in checks:
        key = invocation_id(args) + "-0"
        carried = resumed(env, key, [name])
        assigned = [] if carried else [name]
        row = {"args": args, "identity": invocation_id(args), "listed": [name],
               "groups": [assigned], "assigned": assigned, "pinned": False, "carried": carried,
               "tree": tree_identity(ROOT), "inputs": env["PBPS_LIVE_INPUTS"]}
        write_atomic(root / "expected" / (key + ".json"), json.dumps(row))
        reported, code, seconds = {}, 0, 0.0
        if assigned:
            started = time.monotonic()
            with (root / (key + ".log")).open("w") as log:
                command = [sys.executable, name] if suite == "python" else ["cargo", *args[1:]]
                result = subprocess.run(command, cwd=ROOT, env=env,
                                        stdout=log, stderr=subprocess.STDOUT)
            code, seconds = result.returncode, time.monotonic() - started
            reported[name] = {"status": "FAILED" if code else "ok", "seconds": seconds}
        row.update(reported=reported, seconds=seconds, valid=True, tree=tree_identity(ROOT))
        write_atomic(root / (key + ".json"), json.dumps(row))
        print(f"{name}: {'carried' if carried else code}", flush=True)
        stop_interrupted_cargo(code)
        failed |= bool(code)
    return int(failed)


def proof_environment(source):
    """Supply runner image defaults only to the isolated child (DEC-2749.1)."""
    env = dict(source)
    for script, defaults in (
        ("live-tests-pg.sh", (("PBPS_TEST_PG_SCRATCH_IMAGE", "IMAGE"),
                              ("PBPS_TEST_PG_OLD_SCRATCH_IMAGE", "OLD_IMAGE"))),
        ("live-tests.sh", (("PBPS_TEST_DEV_IMAGE", "IMAGE"),)),
    ):
        path = ROOT / "scripts" / script
        try:
            text = git_output(ROOT, "show", f"HEAD:scripts/{script}")
        except (OSError, ValueError) as error:
            names = ", ".join(name for name, _ in defaults)
            raise ValueError(f"cannot read runner defaults {names} from {path}: {error}") from error
        for name, pin in defaults:
            problem = f"cannot derive runner default {name} from {path}: expected one pinned {pin} and default export"
            images = re.findall(rf"^{pin}=(.*)$", text, re.MULTILINE)
            exports = re.findall(rf"^export {name}=(.*)$", text, re.MULTILINE)
            default = f"${{{name}:-${pin}}}"
            # Read only the literal pin and known export form, never execute a
            # runner: sourcing it would start fixtures and run unrelated tests.
            require(len(images) == 1 and re.fullmatch(
                r"[A-Za-z0-9][A-Za-z0-9._:/-]*@sha256:[0-9a-f]{64}", images[0]), problem)
            require(len(exports) == 1 and exports[0] in (default, f'"{default}"'), problem)
            env[name] = env.get(name) or images[0]
    return env


def run_with_fixtures(selected, command, assigned, source):
    """Run an isolated check on the fixtures a shard gives it, on containers this
    proof creates and removes (DEC-3088.1, DEC-3105.1).

    The runner, or the resolver script, from the proved worktree starts them and
    then execs the check. The connection variables and images exist only in that
    child; the proof's inputs digest stays the caller's environment, as the
    gate's does.
    """
    suite, kinds, shard = PROOF_FIXTURES[selected]
    names = [name for name, _, kind, _ in FIXTURES[suite] if kind in kinds]
    # Every name carries this process's id, the caller's prefix or names
    # included: a runner reuses a container of its names, so two proofs on one
    # name could share and remove each other's servers. A second proof on the
    # same ports then fails to start and removes only its own.
    pid = os.getpid()
    env = dict(source, PBPS_LIVE_PREFIX=f"{source.get('PBPS_LIVE_PREFIX') or 'pbps-proof'}{pid}-")
    for name in names:
        if env.get(name):
            env[name] = f"{env[name]}-{pid}"
    # A runner sets NAME to its own primary before sourcing the resolver script;
    # an inherited one would start, or reuse, a container outside the owned names.
    env.pop("NAME", None)
    # Only the servers this set starts: a port the proof never uses must not
    # refuse a caller's ports.
    env = fixture_env(suite, 0, env, kinds=kinds)
    if shard is None:
        # `set -e` first: a script that cannot be sourced must not reach the test.
        shell = ["bash", "-c", 'set -e; source scripts/resolver-mssql-fixtures.sh; exec "$@"', "resolver-proof"]
    else:
        runner = f"scripts/{RUNNERS[suite]}"
        # A runner without the entry would take the check for extra libtest
        # arguments and go on through its suite instead.
        require(f"if [[ ${{1:-}} == {PROOF_COMMAND} ]]; then"
                in git_output(ROOT, "show", f"HEAD:{runner}").splitlines(),
                f"--fixtures {selected}: {runner} of the proved tree has no {PROOF_COMMAND} entry")
        env.update(PBPS_LIVE_ACTIVE="1", PBPS_LIVE_SHARD=shard)
        shell = ["bash", runner, PROOF_COMMAND]
    with FixtureRun(env[name] for name in names) as fixtures:
        return run_tests([*shell, *command], assigned, env=env, start=fixtures.start,
                         settle=fixtures.settle)


def cargo_spelled(env):
    """The absolute target directory Cargo reports for ROOT, and its build directory, as spelled.

    A symlink is kept as Cargo reports it (Cargo 1.100), so the spelling can be
    handed back to Cargo, which a resolved path cannot: the build directory is a
    template, and a brace in the link's destination reads as a variable. The build
    directory is None for a Cargo before 1.91, which has none (#3106). Ask Cargo
    rather than the environment, which covers an unset variable, a `target`
    symlink and `.cargo/config` alike.
    """
    result = subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps"],
                            cwd=ROOT, env=env, text=True, capture_output=True)
    require(result.returncode == 0, f"cargo metadata failed: {result.stderr.strip()}")
    problem = "cargo metadata reports no usable Cargo directories"
    try:
        data = json.loads(result.stdout)
        # `build.build-dir` can move the test executables out of the target
        # directory. Cargo before 1.91 has no such directory and reports none.
        reported = [data["target_directory"]]
        if "build_directory" in data:
            reported.append(data["build_directory"])
    except (ValueError, KeyError, TypeError) as error:
        raise ValueError(f"{problem}: {error!r}") from error
    require(all(isinstance(path, str) and os.path.isabs(path) for path in reported), f"{problem}: {reported}")
    return reported[0], (reported[1] if len(reported) > 1 else None)


def resolve_pair(spelled):
    """The resolved form of `cargo_spelled`'s pair: what isolation is judged on and recorded."""
    return tuple(None if path is None else str(Path(path).resolve()) for path in spelled)


def cargo_reported(env):
    return resolve_pair(cargo_spelled(env))


def cargo_directories(env):
    """The canonical directories Cargo says it builds ROOT's executables into (#3106).

    Two proofs that share one can run each other's binaries: Cargo names an
    artifact by the workspace-relative package and trusts file times, so a tree
    checked out before the other tree's build reads as already built.
    """
    return sorted({path for path in cargo_reported(env) if path is not None})


def per_tree_cargo_environment(env, tree):
    """`env` with Cargo's directories moved into one named after the proved tree (#3164).

    #3106 compared the two proofs of a pair, which misses a directory a third run
    built another tree into: a formerly shared one kept by one proof while the
    other is recorded again elsewhere. A directory derived from the tree cannot
    have been built into by another tree, so no pair has to be compared. What the
    caller's environment and configuration say becomes the base, not the directory.
    `CARGO_BUILD_BUILD_DIR` is what Cargo reads for `build.build-dir`; it
    overrides a configured value, a template included, so it is set only for a
    build directory that does not follow the target, and only from that build
    directory's own spelling. The inputs digest is taken
    from the caller's environment before this, so a gate's digest still matches.
    """
    # The child is told the spelling Cargo reported and only the check below uses
    # the resolved paths: a build directory reached through a brace-free link to a
    # braced destination is valid, and its resolved form is not (#3510).
    spelled_target, spelled_build = spelled = cargo_spelled(env)
    target, build = resolve_pair(spelled)
    child = dict(env, CARGO_TARGET_DIR=str(Path(spelled_target) / RERUN.PROOF_DIRECTORY / tree))
    # Cargo reads `CARGO_TARGET_DIR` as a literal path but `CARGO_BUILD_BUILD_DIR`
    # as a template, so exporting a target path with braces as the build directory
    # fails. A build directory that follows the target follows the new one without
    # it; an inherited value would keep it at the old directory (Cargo 1.100).
    child.pop("CARGO_BUILD_BUILD_DIR", None)
    # The one rule for this variable: it is only ever the build directory's own
    # spelling plus the tree's suffix. A target's spelling or a resolved path may
    # hold a brace the template parse rejects, and neither is what Cargo reported.
    own_build = None if spelled_build is None else str(Path(spelled_build) / RERUN.PROOF_DIRECTORY / tree)
    if build is not None and build != target:
        child["CARGO_BUILD_BUILD_DIR"] = own_build
    # Before any child runs: the evidence check after the build cannot undo a
    # build that went into another tree's directory through a symlink. Ask Cargo
    # under the child's environment, so what it will use is what is checked.
    reported = cargo_reported(child)
    if build is not None and build == target and reported[1] != reported[0]:
        # Configured to the same path as the target, it does not follow the new
        # one (Cargo 1.100), so it is set, from its own spelling and not the target's:
        # the two are one directory, not one text, and only its own is a valid template.
        child["CARGO_BUILD_BUILD_DIR"] = own_build
        reported = cargo_reported(child)
    for name, canonical in zip(("CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"), reported):
        if canonical is not None:
            require(Path(canonical).parts[-2:] == (RERUN.PROOF_DIRECTORY, tree),
                    f"{name} {child.get(name, 'unset')} resolves to {canonical}, which is not "
                    f"{RERUN.PROOF_DIRECTORY}/{tree}, this tree's own directory; "
                    "remove the redirecting link and prove again")
    return child


def record_proof(argv):
    global ROOT
    parser = argparse.ArgumentParser(description="Record one isolated pass for rerun independence evidence")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--worktree", type=Path, help="clean tree to prove, including an origin/master worktree")
    parser.add_argument("--python", help="whole Python check path, instead of a cargo test")
    parser.add_argument("--cargo-check", action="store_true", help="the whole canonical non-live Cargo step")
    parser.add_argument("--name", help="exact Rust test name")
    parser.add_argument("--fixtures", choices=sorted(PROOF_FIXTURES),
                        help="start these live fixtures for this one test, then remove them")
    parser.add_argument("cargo", nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)
    require(not args.fixtures or not (args.python or args.cargo_check),
            "--fixtures serves one exact Rust test, not a whole Python or Cargo check")
    # The driver's one inventory of what a test needs. Any other test panics
    # without its fixtures, so a wrong or missing set records FAILED.
    require(args.name not in EXPRESS_TESTS or args.fixtures == "mssql-express",
            f"{args.name} needs the Express server; prove it with --fixtures mssql-express")
    args.output = args.output.resolve()
    if args.worktree is not None:
        ROOT = args.worktree.resolve(strict=True)
    os.chdir(ROOT)
    tree = tree_identity(ROOT)
    require(tree is not None, "an isolated pass proof requires a clean worktree")
    env = dict(os.environ)
    if args.cargo_check:
        env.update(INSTA_UPDATE="no", INSTA_FORCE_PASS="0")
    inputs, _ = inputs_digest(env)
    require(not args.output.exists(), "pass proof output already exists")
    if args.cargo_check:
        require(not args.python and not args.cargo and not args.name,
                "a Cargo check proof must run the whole CI quick check")
        cargo, name = RERUN.cargo_check(ROOT), RERUN.CARGO_CHECK
        env = per_tree_cargo_environment(env, tree)
        code = subprocess.run(["cargo", *cargo[1:]], cwd=ROOT, env=env).returncode
        valid = True
    elif args.python:
        require(not args.cargo and not args.name and args.python in python_checks(),
                "proof must run one whole CI Python check")
        cargo, name = ["python", args.python], args.python
        # The check may build the workspace (`ignored_test_inventory.py` does).
        env = per_tree_cargo_environment(env, tree)
        code = subprocess.run([sys.executable, name], cwd=ROOT, env=env).returncode
        valid = True
    else:
        require(args.name and args.cargo, "proof needs a cargo invocation and exact --name")
        cargo, flags, _ = libtest_args(args.cargo)
        # The recorded directories come from `cargo metadata` under the per-tree
        # environment. These options would build elsewhere, or in another
        # workspace, unrecorded (#3106).
        moved = [a for a in cargo if a.split("=", 1)[0] in ("--target-dir", "--config", "--manifest-path")]
        require(not moved, f"a pass proof records where Cargo builds; set it in the environment, not with {moved}")
        name = args.name
        env = per_tree_cargo_environment(env, tree)
        command = ["cargo", *cargo, *flags, "--exact", "--test-threads=1", "--format=pretty",
                   "--color=never", args.name]
        child = proof_environment(env)
        if args.fixtures:
            ran = run_with_fixtures(args.fixtures, command, [name], child)
        else:
            ran = run_tests(command, [name], env=child)
        results, code, _, valid, _ = ran
    # Every kind records them, whole Python checks too: one of CI's builds the
    # workspace's test binaries and runs them (`ignored_test_inventory.py`).
    # `env` is the child's, so these are the per-tree directories it built into.
    directories = cargo_directories(env)
    require(tree_identity(ROOT) == tree, "worktree changed during the isolated check")
    proof = {"version": RERUN.PROOF_VERSION, "commit": git_output(ROOT, "rev-parse", "HEAD").strip(),
             "tree": tree, "inputs": inputs, "cargo": cargo, "test": name, "cargo_directories": directories,
             "returncode": code, "valid": valid, "status": "ok" if valid and code == 0 else "FAILED"}
    write_atomic(args.output, json.dumps(proof, indent=2) + "\n")
    return int(not valid or code != 0)


def main():
    if sys.argv[1:2] == ["proof"]:
        return record_proof(sys.argv[2:])
    if sys.argv[1:2] == ["python-shard"]:
        return check_shard()
    if sys.argv[1:2] == ["check-shard"]:
        require(sys.argv[2:] in (["python"], ["cargo"]), "unknown whole-check suite")
        return check_shard(sys.argv[2])
    if sys.argv[1:2] == ["ci"]:
        parser = argparse.ArgumentParser(description="Shard one ignored cargo test selection")
        parser.add_argument("--expected-tests", type=int)
        parser.add_argument("--allow-empty", action="store_true",
                            help="allow empty invocation shares only with audited output receipts")
        parser.add_argument("--output", help="write enumerated and executed test receipts")
        parser.add_argument("selector")
        parser.add_argument("cargo", nargs=argparse.REMAINDER)
        args = parser.parse_args(sys.argv[2:])
        return ci_shard(args.selector, args.cargo, expected_tests=args.expected_tests,
                        output=args.output, allow_empty=args.allow_empty)
    if sys.argv[1:2] == ["audit"]:
        parser = argparse.ArgumentParser(description="Audit receipts from every shard")
        parser.add_argument("output", type=Path)
        parser.add_argument("count", type=int)
        parser.add_argument("--expected-invocations", type=int)
        args = parser.parse_args(sys.argv[2:])
        require(args.count > 0, "shard count must be positive")
        result, _ = audit(args.output, args.count, expected_invocations=args.expected_invocations)
        print(json.dumps(result, sort_keys=True))
        return int(bool(result["failed"]))
    # Internal entries let the shell runners retain their authoritative command
    # sequence. Unset shard mode never enters this driver or its cargo proxy.
    if sys.argv[1:2] == ["cargo"]:
        return cargo_proxy(sys.argv[2:])
    if sys.argv[1:2] == ["shard"]:
        return shard(sys.argv[2], sys.argv[3:])
    if sys.argv[1:2] == ["attest"]:
        # A runner's check of the proxy's output: `attest <occurrence> <args json>`, output on stdin.
        names = carried_attestation(sys.stdin.read(), json.loads(sys.argv[3]), os.environ, int(sys.argv[2]))
        return 0 if names else 1
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", choices=["all", "python", "cargo", *RUNNERS], action="append",
                        help="repeat to combine suites; default all means the two live engines")
    parser.add_argument("--mssql-shards", type=int)
    parser.add_argument("--pg-shards", type=int)
    parser.add_argument("--prefix", default="pbps-live")
    parser.add_argument("--weights")
    parser.add_argument("--measure", help="write observed per-test seconds as a weights JSON file")
    parser.add_argument("--output", help="fresh directory for receipts, per-shard logs and summary")
    parser.add_argument("--resume", metavar="PREVIOUS_OUTPUT",
                        help="finish a stopped run of this same head: rerun only the names it did not prove")
    parser.add_argument("--rerun-unregistered", metavar="NAMES_FILE",
                        help="one targeted retry with recorded independence evidence (DEC-2651.1)")
    parser.add_argument("--flakes-ref", default="origin/master",
                        help="git ref whose scripts/known-flakes.json may waive FAILED names on --resume")
    options = parser.parse_args()
    options.suite = options.suite or ["all"]
    return drive(options)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        print(f"live shards: {error}", file=sys.stderr)
        sys.exit(1)
