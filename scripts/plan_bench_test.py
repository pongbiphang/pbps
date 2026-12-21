#!/usr/bin/env python3
"""Tests for scripts/plan-bench.py. Run: python3 scripts/plan_bench_test.py

None of them needs a built `pbps`: a stub written into a temporary directory
stands in for the binary."""

import contextlib
import importlib.util
import io
import json
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

spec = importlib.util.spec_from_file_location("plan_bench", Path(__file__).with_name("plan-bench.py"))
pb = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pb)

STUB = f"""#!{sys.executable}
import os, subprocess, sys
args = sys.argv[1:]
project = args[1]
command = args[2]
log = os.path.join(os.path.dirname(project), "calls.log")
open(log, "a").write(" ".join(args[2:]) + "\\n")
if command == "init":
    if os.environ.get("STUB_FAIL_INIT"):
        sys.stderr.write("init refused\\n")
        sys.exit(1)
    os.makedirs(os.path.join(project, "schema"))
elif command == "plan":
    plans = open(log).read().count("plan")
    if os.environ.get("STUB_FAIL_PLAN_FROM") and plans >= int(os.environ["STUB_FAIL_PLAN_FROM"]):
        sys.stderr.write("plan crashed\\n")
        sys.exit(101)
    # Like pbps, a plan writes what it assigns into the project: a new file each time.
    meta = os.path.join(project, ".pbps")
    os.makedirs(meta, exist_ok=True)
    seen = len(os.listdir(meta))
    open(os.path.join(meta, "ids-%d" % seen), "w").write("x")
    toplevel = subprocess.run(["git", "rev-parse", "--show-toplevel"], cwd=project, capture_output=True, text=True).stdout.strip()
    if os.environ.get("STUB_SEEN"):
        open(os.environ["STUB_SEEN"], "a").write("seen=%d [%s] pbps_var=%s\\n" % (seen, toplevel, os.environ.get("PBPS_ORDER_SHADOW")))
"""


@contextlib.contextmanager
def stub(**env):
    with tempfile.TemporaryDirectory() as home:
        path = Path(home) / "pbps"
        path.write_text(STUB)
        path.chmod(path.stat().st_mode | stat.S_IXUSR)
        scratch = Path(home) / "scratch"
        scratch.mkdir()
        saved = {key: os.environ.get(key) for key in env}
        os.environ.update(env)
        tempfile.tempdir = str(scratch)
        try:
            yield path, scratch
        finally:
            tempfile.tempdir = None
            for key, value in saved.items():
                if value is None:
                    os.environ.pop(key, None)
                else:
                    os.environ[key] = value


@contextlib.contextmanager
def stub_seen(path):
    with mock.patch.dict(os.environ, {"STUB_SEEN": str(path)}):
        yield


def run_main(*argv):
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        try:
            code = pb.main(list(argv))
        except SystemExit as exit:
            code = exit.code
    return code, out.getvalue(), err.getvalue()


TABLE_T0 = pb.table_text("t0")
COLUMNS = "".join(f"  c{j}: {{type: integer}}\n" for j in range(10))


class Fixtures(unittest.TestCase):
    def test_a_table_is_eleven_columns_and_a_key(self):
        self.assertEqual(
            pb.table_text("t0"),
            "table: main.t0\ncolumns:\n  id: {type: integer, nullable: false}\n"
            + COLUMNS
            + "primary_key: [id]\n",
        )
        self.assertEqual(pb.table_text("t0", "  x: {type: integer}\n").count("\n  "), 12)

    def test_views_are_independent_and_chain_views_select_the_one_before(self):
        independent = pb.views(2)
        self.assertEqual(sorted(independent.base), ["main.t.yml", "main.v0.view.yml", "main.v1.view.yml"])
        self.assertEqual(
            independent.base["main.v1.view.yml"],
            "view: main.v1\ndefinition: |-\n  SELECT c1 FROM main.t\n",
        )
        chained = pb.chain(2)
        self.assertEqual(chained.base["main.v0.view.yml"], "view: main.v0\ndefinition: |-\n  SELECT c0 FROM main.t\n")
        self.assertEqual(chained.base["main.v1.view.yml"], "view: main.v1\ndefinition: |-\n  SELECT c0 FROM main.v0\n")
        for fixture in (independent, chained):
            self.assertEqual((fixture.changed, fixture.removed, fixture.intent), ({}, [], []))

    def test_tables_change_nothing(self):
        fixture = pb.tables(2)
        self.assertEqual(fixture.base, {"main.t0.yml": pb.table_text("t0"), "main.t1.yml": pb.table_text("t1")})
        self.assertEqual((fixture.changed, fixture.removed, fixture.intent), ({}, [], []))

    def test_add_column_adds_one_column_to_each_table_and_keeps_the_baseline(self):
        fixture = pb.add_column(2)
        self.assertEqual(fixture.base, pb.tables(2).base)
        self.assertEqual(sorted(fixture.changed), sorted(fixture.base))
        for name, text in fixture.changed.items():
            self.assertEqual(text.count("  x: {type: integer}\n"), 1, name)
            self.assertNotIn("  x:", fixture.base[name])

    def test_create_tables_starts_empty(self):
        fixture = pb.create_tables(2)
        self.assertEqual(fixture.base, {})
        self.assertEqual(fixture.changed, pb.tables(2).base)

    def test_drop_tables_removes_every_file_and_records_the_intent_of_each(self):
        fixture = pb.drop_tables(2)
        self.assertEqual(fixture.removed, ["main.t0.yml", "main.t1.yml"])
        self.assertEqual(
            fixture.intent,
            ["intent", "--drop-table", "main.t0", "benchmark", "--drop-table", "main.t1", "benchmark"],
        )

    def test_every_shape_has_a_generator_and_three_increasing_default_sizes(self):
        for name, (generator, sizes) in pb.SHAPES.items():
            with self.subTest(shape=name):
                self.assertEqual(len(sizes), 3)
                self.assertEqual(list(sizes), sorted(set(sizes)))
                self.assertIsInstance(generator(3), pb.Fixture)


class Growth(unittest.TestCase):
    def test_linear_and_quadratic_growth_read_one_and_two(self):
        self.assertAlmostEqual(pb.exponent(1000, 1.0, 3000, 3.0), 1.0)
        self.assertAlmostEqual(pb.exponent(1000, 1.0, 3000, 9.0), 2.0)
        self.assertAlmostEqual(pb.exponent(100, 4.0, 400, 4.0), 0.0)

    def test_the_exponent_is_undefined_where_a_size_or_a_time_is_zero_or_repeated(self):
        for case in ((1000, 1.0, 1000, 2.0), (1000, 0.0, 3000, 1.0), (0, 1.0, 3000, 1.0), (1000, 1.0, 3000, 0.0)):
            with self.subTest(case=case):
                self.assertIsNone(pb.exponent(*case))

    def test_each_size_is_read_against_the_one_before_and_the_first_has_none(self):
        found = pb.exponents([1000, 2000, 4000], [1.0, 2.0, 8.0])
        self.assertIsNone(found[0])
        self.assertAlmostEqual(found[1], 1.0)
        self.assertAlmostEqual(found[2], 2.0)
        self.assertEqual(pb.exponents([5], [1.0]), [None])

    def test_the_table_prints_one_row_per_size_and_a_blank_for_no_exponent(self):
        rows = [
            {"shape": "views", "n": 1000, "walls": [1.0, 1.2], "median": 1.1, "exponent": None},
            {"shape": "views", "n": 3000, "walls": [3.3], "median": 3.3, "exponent": 1.0},
        ]
        lines = pb.table(rows).splitlines()
        self.assertEqual(len(lines), 3)
        self.assertTrue(lines[1].rstrip().endswith("1.10"))
        self.assertTrue(lines[2].rstrip().endswith("3.30      1.00"))


class Arguments(unittest.TestCase):
    def test_pbps_is_required(self):
        code, _, err = run_main()
        self.assertEqual(code, 2)
        self.assertIn("--pbps", err)

    def test_an_unknown_shape_is_refused_and_the_known_ones_named(self):
        with stub() as (path, _):
            code, _, err = run_main("--pbps", str(path), "--shapes", "views,spiral")
        self.assertEqual(code, 2)
        self.assertIn("unknown shape spiral", err)
        self.assertIn("create-tables", err)

    def test_sizes_must_be_whole_positive_numbers(self):
        with stub() as (path, _):
            for bad in ("a,b", "0", "1000,-5", ""):
                with self.subTest(sizes=bad):
                    code, _, _ = run_main("--pbps", str(path), "--sizes", bad)
                    self.assertEqual(code, 2)

    def test_runs_must_be_at_least_one(self):
        with stub() as (path, _):
            code, _, err = run_main("--pbps", str(path), "--runs", "0")
        self.assertEqual(code, 2)
        self.assertIn("--runs", err)

    def test_a_missing_or_non_executable_binary_is_refused_before_anything_is_made(self):
        with tempfile.TemporaryDirectory() as home:
            plain = Path(home) / "pbps"
            plain.write_text("not a program")
            for target in (Path(home) / "absent", plain, Path(home)):
                with self.subTest(target=target.name):
                    code, _, err = run_main("--pbps", str(target))
                    self.assertEqual(code, 2)
                    self.assertIn("not an executable file", err)


def git_in(path, *args, env=None):
    done = subprocess.run(
        ["git", "-C", str(path), "-c", "user.name=t", "-c", "user.email=t@t", *args],
        capture_output=True, text=True, env=env,
    )
    assert done.returncode == 0, done.stderr
    return done.stdout.strip()


class Isolation(unittest.TestCase):
    def test_every_sample_of_a_row_starts_from_the_same_tree(self):
        with stub() as (path, scratch):
            seen = scratch / "seen.log"
            with stub_seen(seen):
                walls = pb.measure(path, "add-column", 2, 4)
            self.assertEqual(len(walls), 4)
            lines = seen.read_text().splitlines()
        # The identifying plan before the commit wrote ids-0, which is committed:
        # every timed plan finds exactly that, and writes the next.
        self.assertEqual(len(lines), 5)
        self.assertEqual({line.split()[0] for line in lines[1:]}, {"seen=1"})

    def test_without_the_restore_the_samples_would_differ(self):
        with stub() as (path, scratch):
            seen = scratch / "seen.log"
            with stub_seen(seen), mock.patch.object(pb, "restore", lambda pristine, project: None), \
                    mock.patch.object(pb, "status", lambda project: ""):
                pb.measure(path, "add-column", 2, 3)
            counts = [line.split()[0] for line in seen.read_text().splitlines()[1:]]
        self.assertEqual(counts, ["seen=1", "seen=2", "seen=3"])

    def test_a_project_that_differs_from_the_first_sample_stops_the_run(self):
        real = pb.status
        answers = iter(["", "changed"])
        with stub() as (path, _):
            with mock.patch.object(pb, "status", lambda project: next(answers)):
                with self.assertRaisesRegex(pb.BenchError, "differs from its first sample"):
                    pb.measure(path, "tables", 2, 2)
        self.assertIs(pb.status, real)

    def test_the_callers_git_environment_cannot_move_a_commit_to_another_checkout(self):
        with tempfile.TemporaryDirectory() as home:
            decoy = Path(home) / "decoy"
            decoy.mkdir()
            git_in(decoy, "init", "-q")
            (decoy / "tracked.txt").write_text("a")
            git_in(decoy, "add", "-A")
            git_in(decoy, "commit", "-q", "-m", "decoy")
            (decoy / "loose.txt").write_text("b")
            head = git_in(decoy, "rev-parse", "HEAD")
            status = git_in(decoy, "status", "--porcelain")
            with stub() as (path, scratch):
                seen = scratch / "seen.log"
                with stub_seen(seen), mock.patch.dict(
                    os.environ,
                    {"GIT_DIR": str(decoy / ".git"), "GIT_WORK_TREE": str(decoy), "GIT_INDEX_FILE": str(decoy / ".git" / "index")},
                ):
                    code, _, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "2", "--runs", "1", "--keep")
                self.assertEqual(code, 0, err)
                (kept,) = [p for p in scratch.iterdir() if p.is_dir()]
                toplevel = seen.read_text().splitlines()[-1].split("[")[1].split("]")[0]
                self.assertEqual(Path(toplevel).resolve(), (kept / "proj").resolve())
                self.assertEqual(git_in(kept / "proj", "log", "--format=%s"), "baseline")
            self.assertEqual(git_in(decoy, "rev-parse", "HEAD"), head)
            self.assertEqual(git_in(decoy, "status", "--porcelain"), status)
            self.assertEqual(status, "?? loose.txt")

    def test_the_environment_drops_git_locators_and_pbps_variables_and_pins_the_rest(self):
        env = pb.command_env(
            {"PATH": "/bin", "HOME": "/home/x", "GIT_DIR": "/d", "GIT_WORK_TREE": "/w", "GIT_NAMESPACE": "n",
             "GIT_CEILING_DIRECTORIES": "/c", "GIT_COMMON_DIR": "/g", "PBPS_ORDER_SHADOW": "1", "PBPS_X": "y",
             "LC_ALL": "de_DE.UTF-8"}
        )
        self.assertEqual(sorted(k for k in env if k.startswith(("GIT_", "PBPS_"))), ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_NOSYSTEM"])
        self.assertEqual((env["PATH"], env["HOME"], env["LC_ALL"]), ("/bin", "/home/x", "C"))
        self.assertEqual(env["GIT_CONFIG_GLOBAL"], os.devnull)

    def test_pbps_variables_do_not_reach_the_binary(self):
        with stub() as (path, scratch):
            seen = scratch / "seen.log"
            with stub_seen(seen), mock.patch.dict(os.environ, {"PBPS_ORDER_SHADOW": "1"}):
                pb.measure(path, "tables", 2, 1)
            self.assertIn("pbps_var=None", seen.read_text())

    def test_every_command_is_started_by_run(self):
        source = Path(pb.__file__).read_text() if hasattr(pb, "__file__") else Path(__file__).with_name("plan-bench.py").read_text()
        self.assertEqual(source.count("subprocess.run("), 2, "run() and the one that lists git's variables")

    def test_a_temporary_directory_inside_the_repository_is_refused(self):
        with stub() as (path, _):
            tempfile.tempdir = str(pb.REPOSITORY)
            try:
                code, _, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "2")
            finally:
                tempfile.tempdir = None
        self.assertEqual(code, 2)
        self.assertIn("inside the repository", err)


class Runs(unittest.TestCase):
    def test_a_run_prints_json_with_every_wall_and_removes_its_projects(self):
        with stub() as (path, scratch):
            code, out, _ = run_main(
                "--pbps", str(path), "--shapes", "views,drop-tables", "--sizes", "2,4", "--runs", "2", "--json"
            )
            self.assertEqual(list(scratch.iterdir()), [])
        self.assertEqual(code, 0)
        report = json.loads(out)
        self.assertEqual(report["runs"], 2)
        self.assertEqual([(r["shape"], r["n"]) for r in report["results"]],
                         [("views", 2), ("views", 4), ("drop-tables", 2), ("drop-tables", 4)])
        for row in report["results"]:
            self.assertEqual(len(row["walls"]), 2)
        self.assertIsNone(report["results"][0]["exponent"])
        self.assertIsNone(report["results"][2]["exponent"])

    def test_the_table_is_the_default_output(self):
        with stub() as (path, _):
            code, out, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "2", "--runs", "1")
        self.assertEqual(code, 0)
        self.assertEqual(out.splitlines()[0].split(), ["shape", "N", "walls", "(s)", "median", "exponent"])
        self.assertIn("tables 2:", err)

    def test_the_project_is_planned_after_its_identities_and_the_drops_are_recorded_first(self):
        with stub() as (path, scratch):
            with contextlib.redirect_stderr(io.StringIO()):
                pb.measure(path, "drop-tables", 2, 1, keep=True)
            (kept,) = scratch.iterdir()
            calls = (kept / "calls.log").read_text().splitlines()
            files = sorted(p.name for p in (kept / "proj" / "schema").iterdir())
        self.assertEqual(files, [])
        self.assertEqual(calls[0].split()[0], "init")
        self.assertEqual(calls[1], "plan")
        self.assertEqual(calls[2].split()[:3], ["intent", "--drop-table", "main.t0"])
        self.assertEqual(calls[3], "plan")

    def test_keep_leaves_the_project_and_says_where(self):
        with stub() as (path, scratch):
            code, _, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "2", "--runs", "1", "--keep")
            kept = list(scratch.iterdir())
        self.assertEqual(code, 0)
        self.assertEqual(len(kept), 1)
        self.assertIn(f"kept {kept[0]}", err)

    def test_a_timed_plan_that_fails_stops_the_run_with_its_stderr_and_a_failing_exit(self):
        with stub(STUB_FAIL_PLAN_FROM="2") as (path, scratch):
            code, out, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "2,4", "--runs", "2")
            self.assertEqual(list(scratch.iterdir()), [])
        self.assertEqual(code, 1)
        self.assertEqual(out, "")
        self.assertIn("exited 101", err)
        self.assertIn("plan crashed", err)

    def test_a_failing_init_stops_the_run_too(self):
        with stub(STUB_FAIL_INIT="1") as (path, _):
            code, out, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "2", "--runs", "1")
        self.assertEqual((code, out), (1, ""))
        self.assertIn("init refused", err)


if __name__ == "__main__":
    unittest.main()
