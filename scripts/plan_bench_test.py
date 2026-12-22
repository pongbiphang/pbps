#!/usr/bin/env python3
"""Tests for scripts/plan-bench.py. Run: python3 scripts/plan_bench_test.py

None of them needs a built `pbps`: a stub written into a temporary directory
stands in for the binary."""

import ast
import contextlib
import importlib.util
import io
import json
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

spec = importlib.util.spec_from_file_location("plan_bench", Path(__file__).with_name("plan-bench.py"))
pb = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pb)

STUB = f"""#!{sys.executable}
import json, os, subprocess, sys
cfg = json.load(open(os.path.join(os.path.dirname(os.path.realpath(sys.argv[0])), "stub.json")))
args = sys.argv[1:]
project = args[1]
command = args[2]
log = os.path.join(os.path.dirname(project), "calls.log")
open(log, "a").write(" ".join(args[2:]) + "\\n")
if command == "init":
    if cfg.get("STUB_FAIL_INIT"):
        sys.stderr.write("init refused\\n")
        sys.exit(1)
    os.makedirs(os.path.join(project, "schema"))
elif command == "plan":
    plans = open(log).read().count("plan")
    if cfg.get("STUB_FAIL_PLAN_FROM") and plans >= int(cfg["STUB_FAIL_PLAN_FROM"]):
        sys.stderr.write("plan crashed\\n")
        sys.exit(101)
    # Like pbps, a plan writes what it assigns into the project: a new file each time.
    meta = os.path.join(project, ".pbps")
    os.makedirs(meta, exist_ok=True)
    seen = len(os.listdir(meta))
    open(os.path.join(meta, "ids-%d" % seen), "w").write("x")
    toplevel = subprocess.run(["git", "rev-parse", "--show-toplevel"], cwd=project, capture_output=True, text=True).stdout.strip()
    tracked = subprocess.run(["git", "ls-files"], cwd=project, capture_output=True, text=True).stdout.split()
    if cfg.get("STUB_SEEN"):
        open(cfg["STUB_SEEN"], "a").write("seen=%d [%s] pbps_var=%s home=%s tracked=%d\\n" % (seen, toplevel, os.environ.get("PBPS_ORDER_SHADOW"), os.environ.get("HOME"), len(tracked)))
"""


@contextlib.contextmanager
def stub(**config):
    with tempfile.TemporaryDirectory() as home:
        path = Path(home) / "pbps"
        path.write_text(STUB)
        path.chmod(path.stat().st_mode | stat.S_IXUSR)
        configure(path, **config)
        scratch = Path(home) / "scratch"
        scratch.mkdir()
        tempfile.tempdir = str(scratch)
        try:
            yield path, scratch
        finally:
            tempfile.tempdir = None


def configure(binary, **config):
    """What the stub is told: a file beside it, since the script gives it no environment."""
    file = Path(binary).with_name("stub.json")
    known = json.loads(file.read_text()) if file.exists() else {}
    file.write_text(json.dumps({**known, **config}))


# The one way this file starts a process: the script's own `run`, with an
# environment the script's own `command_env` built (a decoy or a stub is made
# in a temporary directory and never in a checkout).
def sh(args, cwd, home):
    pb.run(args, cwd, pb.command_env(home), what=" ".join(map(str, args[:4])))
    return pb.run.last_output.strip()


def decoy_git(decoy, home, *args):
    return sh(["git", "-C", str(decoy), "-c", "user.name=t", "-c", "user.email=t@t", *args], decoy, home)


def make_decoy(parent, home):
    """A repository in `parent` with one commit and one uncommitted file."""
    decoy = Path(parent) / "decoy"
    decoy.mkdir()
    decoy_git(decoy, home, "init", "-q")
    (decoy / "tracked.txt").write_text("a")
    decoy_git(decoy, home, "add", "-A")
    decoy_git(decoy, home, "commit", "-q", "-m", "decoy")
    (decoy / "loose.txt").write_text("b")
    return decoy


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

    def test_delete_rows_chains_the_tables_and_removes_one_declared_row_from_each(self):
        fixture = pb.delete_rows(3)
        self.assertEqual(sorted(fixture.changed), sorted(fixture.base))
        for i in range(3):
            name = f"main.t{i}.yml"
            self.assertIn("    1: {c0: 1}\n    2: {c0: 2}\n", fixture.base[name])
            # The row that stays references the row of its own key in the next
            # table, which stays too; the one that goes takes its reference along.
            self.assertIn("    2: {c0: 2}\n", fixture.changed[name])
            self.assertNotIn("c0: 1}", fixture.changed[name])
            # Each table references the next; the last references nothing.
            self.assertEqual(fixture.base[name].count(f"references: main.t{i + 1}(id)"), 1 if i < 2 else 0, name)
        self.assertEqual((fixture.removed, fixture.intent), ([], []))

    def test_delete_rows_names_are_not_padded_to_one_width(self):
        self.assertIn("main.t10.yml", pb.delete_rows(11).base)
        self.assertNotIn("main.t010.yml", pb.delete_rows(11).base)

    def test_the_postgresql_shapes_declare_their_dialect_and_every_object_they_create(self):
        for name, per_table in (("pg-functions", 1), ("pg-triggers", 3), ("pg-generated", 2)):
            with self.subTest(shape=name):
                fixture = pb.SHAPES[name][0](3)
                self.assertEqual(fixture.dialect, "postgres")
                self.assertEqual(fixture.base, {})
                self.assertEqual(len(fixture.changed), 3 * per_table)
        self.assertEqual(pb.tables(2).dialect, "sqlite")

    def test_pg_triggers_gives_each_table_its_own_trigger_function(self):
        changed = pb.pg_triggers(2).changed
        self.assertIn("EXECUTE FUNCTION app.trf1()", changed["app.tr1.trigger.yml"])
        self.assertNotIn("EXECUTE FUNCTION app.trf1()", changed["app.tr0.trigger.yml"])

    def test_pg_generated_columns_name_their_own_function_and_pg_functions_call_the_one_before(self):
        generated = pb.pg_generated(2).changed
        self.assertIn('expression: "app.f1()"', generated["app.t1.yml"])
        self.assertNotIn("generated", generated["app.f1.function.yml"])
        functions = pb.pg_functions(3).changed
        self.assertIn("app.f1() + 1", functions["app.f2.function.yml"])
        self.assertNotIn("app.f", functions["app.f0.function.yml"].split("AS", 1)[1])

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


POLLUTION = ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE")


def polluted(decoy):
    """The caller's environment, as someone running a test inside a git hook has it."""
    return mock.patch.dict(
        os.environ,
        {"GIT_DIR": str(decoy / ".git"), "GIT_WORK_TREE": str(decoy), "GIT_INDEX_FILE": str(decoy / ".git" / "index")},
    )


class Isolation(unittest.TestCase):
    def test_every_sample_of_a_row_starts_from_the_same_tree(self):
        with stub() as (path, scratch):
            seen = scratch / "seen.log"
            configure(path, STUB_SEEN=str(seen))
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
            configure(path, STUB_SEEN=str(seen))
            with mock.patch.object(pb, "restore", lambda pristine, project: None), \
                    mock.patch.object(pb, "status", lambda project, env: ""):
                pb.measure(path, "add-column", 2, 3)
            counts = [line.split()[0] for line in seen.read_text().splitlines()[1:]]
        self.assertEqual(counts, ["seen=1", "seen=2", "seen=3"])

    def test_a_project_that_differs_from_the_first_sample_stops_the_run(self):
        answers = iter(["", "changed"])
        with stub() as (path, _):
            with mock.patch.object(pb, "status", lambda project, env: next(answers)):
                with self.assertRaisesRegex(pb.BenchError, "differs from its first sample"):
                    pb.measure(path, "tables", 2, 2)

    def test_the_callers_git_environment_cannot_move_a_commit_to_another_checkout(self):
        with tempfile.TemporaryDirectory() as parent:
            home = Path(parent) / "home"
            home.mkdir()
            decoy = make_decoy(parent, home)
            head, status = decoy_git(decoy, home, "rev-parse", "HEAD"), decoy_git(decoy, home, "status", "--porcelain")
            with stub() as (path, scratch):
                seen = scratch / "seen.log"
                configure(path, STUB_SEEN=str(seen))
                with polluted(decoy):
                    code, _, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "2", "--runs", "1", "--keep")
                self.assertEqual(code, 0, err)
                (kept,) = [p for p in scratch.iterdir() if p.is_dir()]
                toplevel = seen.read_text().splitlines()[-1].split("[")[1].split("]")[0]
                self.assertEqual(Path(toplevel).resolve(), (kept / "proj").resolve())
                self.assertEqual(decoy_git(kept / "proj", home, "log", "--format=%s"), "baseline")
            self.assertEqual(decoy_git(decoy, home, "rev-parse", "HEAD"), head)
            self.assertEqual(decoy_git(decoy, home, "status", "--porcelain"), status)
            self.assertEqual(status, "?? loose.txt")

    def test_the_helper_that_builds_a_decoy_ignores_the_callers_git_environment(self):
        # Finding 1 of round 2: a helper on `os.environ` would init, add and
        # commit in whatever checkout the caller's GIT_DIR names.
        with tempfile.TemporaryDirectory() as parent:
            home = Path(parent) / "home"
            home.mkdir()
            (Path(parent) / "first").mkdir()
            (Path(parent) / "second").mkdir()
            second = make_decoy(Path(parent) / "second", home)
            head, status = decoy_git(second, home, "rev-parse", "HEAD"), decoy_git(second, home, "status", "--porcelain")
            with polluted(second):
                first = make_decoy(Path(parent) / "first", home)
            self.assertEqual(decoy_git(second, home, "rev-parse", "HEAD"), head)
            self.assertEqual(decoy_git(second, home, "status", "--porcelain"), status)
            self.assertEqual(decoy_git(first, home, "log", "--format=%s"), "decoy")

    def test_the_environment_is_built_from_nothing(self):
        env = pb.command_env("/h", path="/bin")
        self.assertEqual(
            env,
            {"PATH": "/bin", "HOME": "/h", "XDG_CONFIG_HOME": "/h", "GIT_CONFIG_NOSYSTEM": "1",
             "GIT_ATTR_NOSYSTEM": "1", "LC_ALL": "C"},
        )

    def test_nothing_of_the_callers_reaches_the_binary_but_path(self):
        with stub() as (path, scratch):
            seen = scratch / "seen.log"
            configure(path, STUB_SEEN=str(seen))
            with mock.patch.dict(os.environ, {"PBPS_ORDER_SHADOW": "1", "HOME": "/nonexistent/caller"}):
                pb.measure(path, "tables", 2, 1)
            line = seen.read_text().splitlines()[-1]
        self.assertIn("pbps_var=None", line)
        self.assertNotIn("/nonexistent/caller", line)
        self.assertRegex(line, r"home=\S*/home tracked=")

    def test_a_global_ignore_file_of_the_user_does_not_change_what_is_committed(self):
        for pattern in ("*.yml", "*"):
            with self.subTest(ignore=pattern), tempfile.TemporaryDirectory() as user:
                (Path(user) / "git").mkdir()
                (Path(user) / "git" / "ignore").write_text(pattern + "\n")
                with stub() as (path, scratch):
                    seen = scratch / "seen.log"
                    configure(path, STUB_SEEN=str(seen))
                    with mock.patch.dict(os.environ, {"HOME": user, "XDG_CONFIG_HOME": user}):
                        code, _, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "3", "--runs", "1")
                    self.assertEqual(code, 0, err)
                    # three declarations, the project file the real CLI would write is not
                    # part of the stub: what the stub's own plan wrote is committed too.
                    self.assertEqual(int(seen.read_text().splitlines()[-1].split("tracked=")[1]), 4)

    def test_an_ignore_rule_that_isolation_misses_is_caught_by_the_baseline_check(self):
        real = pb.command_env
        with tempfile.TemporaryDirectory() as user:
            (Path(user) / "git").mkdir()
            (Path(user) / "git" / "ignore").write_text("*.yml\n")

            def leaky(home, path=None):
                return {**real(home, path), "HOME": user, "XDG_CONFIG_HOME": user}

            with stub() as (path, _), mock.patch.object(pb, "command_env", leaky):
                code, out, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "3", "--runs", "1")
        self.assertEqual((code, out), (1, ""))
        self.assertIn("does not hold 3 of the project's files", err)
        self.assertIn("schema/main.t0.yml", err)

    def test_a_conversion_git_applies_is_refused_by_content_though_every_path_is_there(self):
        real = pb.command_env
        with tempfile.TemporaryDirectory() as user:
            attributes = Path(user) / "attributes"
            attributes.write_text("*.yml filter=shout\n")

            def leaky(home, path=None):
                # What a system-wide attributes file and a configured filter would do.
                return {
                    **real(home, path),
                    "GIT_CONFIG_COUNT": "2",
                    "GIT_CONFIG_KEY_0": "core.attributesFile",
                    "GIT_CONFIG_VALUE_0": str(attributes),
                    "GIT_CONFIG_KEY_1": "filter.shout.clean",
                    "GIT_CONFIG_VALUE_1": "tr a-z A-Z",
                }

            with stub() as (path, _), mock.patch.object(pb, "command_env", leaky):
                code, out, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "3", "--runs", "1")
        self.assertEqual((code, out), (1, ""))
        self.assertIn("stores differently from their bytes", err)
        self.assertIn("3 of the project's files", err)
        self.assertIn("schema/main.t0.yml", err)

    def test_a_clean_run_passes_the_baseline_check_for_every_shape(self):
        with stub() as (path, _):
            for shape in pb.SHAPES:
                with self.subTest(shape=shape):
                    code, _, err = run_main("--pbps", str(path), "--shapes", shape, "--sizes", "3", "--runs", "1")
                    self.assertEqual(code, 0, err)

    def test_the_blob_id_is_the_one_git_gives_and_a_symlink_is_its_target(self):
        self.assertEqual(pb.blob_id(b""), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391")
        self.assertEqual(pb.blob_id(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a")
        with tempfile.TemporaryDirectory() as home:
            (Path(home) / "a").write_bytes(b"hello\n")
            os.symlink("a", Path(home) / "link")
            self.assertEqual(pb.blobs_of(Path(home)), {"a": pb.blob_id(b"hello\n"), "link": pb.blob_id(b"a")})

    def test_an_object_format_other_than_sha1_is_refused(self):
        real = pb.run

        def sha256(args, cwd, env, **kw):
            wall = real(args, cwd, env, **kw)
            sha256.last_output = "sha256\n" if "--show-object-format" in args else real.last_output
            return wall

        with stub() as (path, _), mock.patch.object(pb, "run", sha256):
            with self.assertRaisesRegex(pb.BenchError, "not sha1"):
                pb.measure(path, "tables", 2, 1)

    def test_a_directory_that_cannot_be_listed_stops_the_run_and_is_named(self):
        real = os.scandir

        def scandir(path="."):
            if Path(path).name == "schema":
                raise PermissionError(13, "Permission denied", str(path))
            return real(path)

        with tempfile.TemporaryDirectory() as home:
            (Path(home) / "schema").mkdir()
            (Path(home) / "schema" / "a.yml").write_text("x")
            with mock.patch("os.scandir", scandir):
                with self.assertRaisesRegex(pb.BenchError, "cannot list .*schema: Permission denied"):
                    pb.blobs_of(Path(home))

    def test_a_file_that_cannot_be_read_is_a_bench_error_naming_it(self):
        with tempfile.TemporaryDirectory() as home:
            (Path(home) / "a.yml").write_text("x")
            with mock.patch.object(Path, "read_bytes", side_effect=PermissionError(13, "Permission denied")):
                with self.assertRaisesRegex(pb.BenchError, "cannot read .*a.yml: Permission denied"):
                    pb.blobs_of(Path(home))

    def test_head_holding_a_file_the_walk_did_not_see_is_refused(self):
        # The pre-fix walk: a directory silently dropped.
        real = pb.blobs_of

        def losing(project):
            return {path: blob for path, blob in real(project).items() if not path.startswith("schema/")}

        with stub() as (path, _), mock.patch.object(pb, "blobs_of", losing):
            code, out, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "3", "--runs", "1")
        self.assertEqual((code, out), (1, ""))
        self.assertRegex(err, "holds 3 files the walk of the project did not see: schema/main.t0.yml")

    def test_a_restore_that_loses_a_file_stops_the_run(self):
        def partial(pristine, project):
            pb.shutil.rmtree(project)
            pb.shutil.copytree(pristine, project, symlinks=True)
            (Path(project) / "schema" / "main.t0.yml").unlink()

        with stub() as (path, _), mock.patch.object(pb, "restore", partial):
            with self.assertRaisesRegex(pb.BenchError, "differs from its first sample"):
                pb.measure(path, "tables", 2, 1)

    def test_a_leftover_temporary_directory_is_reported(self):
        real = pb.shutil.rmtree

        def stuck(target, *args, **kw):
            if Path(target).name.startswith("plan-bench-"):
                raise PermissionError(13, "Permission denied")
            return real(target, *args, **kw)

        with stub() as (path, scratch), mock.patch.object(pb.shutil, "rmtree", stuck):
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                pb.measure(path, "tables", 2, 1)
        self.assertIn("warning: could not remove", err.getvalue())

    def test_a_temporary_directory_inside_the_repository_is_refused(self):
        with stub() as (path, _):
            tempfile.tempdir = str(pb.REPOSITORY)
            try:
                code, _, err = run_main("--pbps", str(path), "--shapes", "tables", "--sizes", "2")
            finally:
                tempfile.tempdir = None
        self.assertEqual(code, 2)
        self.assertIn("inside the repository", err)


# Calls that start a process, by the function that makes them. Anything else
# would run with an environment nobody scrubbed.
PROCESS_CALLS = {
    ("subprocess", None), ("os", "system"), ("os", "popen"), ("os", "execv"), ("os", "execvp"),
    ("os", "spawnv"), ("os", "spawnvp"), (None, "Popen"), (None, "check_output"), (None, "check_call"),
}


def process_calls(source):
    """The functions of `source` that start a process, with the line of each call."""
    tree = ast.parse(source)
    found = []

    def visit(node, function):
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            function = node.name
        if isinstance(node, ast.Call):
            target = node.func
            if isinstance(target, ast.Attribute) and isinstance(target.value, ast.Name):
                if (target.value.id, None) in PROCESS_CALLS or (target.value.id, target.attr) in PROCESS_CALLS:
                    found.append((function, node.lineno))
            elif isinstance(target, ast.Name) and (None, target.id) in PROCESS_CALLS:
                found.append((function, node.lineno))
        for child in ast.iter_child_nodes(node):
            visit(child, function)

    visit(tree, None)
    return found


class OneWayToStartAProcess(unittest.TestCase):
    def test_the_script_starts_a_process_only_in_run_and_this_file_in_none(self):
        script = Path(pb.__file__) if getattr(pb, "__file__", None) else Path(__file__).with_name("plan-bench.py")
        self.assertEqual({name for name, _ in process_calls(script.read_text())}, {"run"})
        self.assertEqual(process_calls(Path(__file__).read_text()), [])

    def test_a_second_call_is_found(self):
        extra = "import subprocess, os\ndef run():\n    subprocess.run(['x'])\ndef other():\n    subprocess.run(['y'])\n    os.system('z')\n"
        self.assertEqual([name for name, _ in process_calls(extra)], ["run", "other", "other"])
        self.assertEqual(process_calls("def f():\n    return 'subprocess.run(x)'\n"), [])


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
