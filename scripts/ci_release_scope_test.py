#!/usr/bin/env python3
"""Tests for scripts/ci_release_scope.py. Run: python3 scripts/ci_release_scope_test.py"""

import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).with_name("ci_release_scope.py")
spec = importlib.util.spec_from_file_location("ci_release_scope", SCRIPT)
rs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rs)

BASE = "a" * 40
HEAD = "b" * 40


def changes(*paths):
    return lambda base, head: list(paths)


class Decide(unittest.TestCase):
    def test_each_trigger_path_runs_the_full_qualification(self):
        for path in ("Cargo.toml", "Cargo.lock", "crates/pbps-cli/Cargo.toml", "rust-toolchain.toml",
                     ".cargo/config.toml", "crates/pbps-db/src/transport.rs", "scripts/qualify-release.py",
                     "scripts/release_qualification_test.py", "scripts/release-consumer-windows.Dockerfile",
                     "scripts/release-windows-fixture.ps1", "scripts/ci_release_scope.py",
                     ".github/workflows/ci.yml"):
            with self.subTest(path=path):
                run, reason = rs.decide("merge_group", BASE, HEAD, changes("docs/SPEC.md", path))
                self.assertTrue(run)
                self.assertIn(path, reason)

    def test_a_change_outside_the_trigger_set_skips(self):
        for paths in (("crates/pbps-core/src/lib.rs",), ("docs/SPEC.md", "AGENTS.md"),
                      ("crates/pbps-cli/src/main.rs", "crates/pbps-db-extra/x.rs"), ()):
            with self.subTest(paths=paths):
                run, _ = rs.decide("merge_group", BASE, HEAD, changes(*paths))
                self.assertFalse(run)

    def test_lookalike_paths_are_not_triggers(self):
        for path in ("docs/Cargo.toml.md", "crates/pbps-dbx/src/lib.rs", "scripts/qualify-release.py.bak",
                     "crates/pbps-cli/src/Cargo.toml", "x/.github/workflows/ci.yml"):
            with self.subTest(path=path):
                self.assertEqual(rs.triggered([path]), [])

    def test_schedule_and_dispatch_always_run_without_a_diff(self):
        def unreachable(base, head):
            raise AssertionError("no diff is read for an always-run event")
        for event in ("schedule", "workflow_dispatch"):
            with self.subTest(event=event):
                self.assertTrue(rs.decide(event, "", "", unreachable)[0])

    def test_any_other_event_runs_in_full(self):
        for event in ("pull_request", "push", "", "release"):
            with self.subTest(event=event):
                self.assertTrue(rs.decide(event, BASE, HEAD, changes())[0])

    def test_a_missing_or_malformed_base_or_head_runs_in_full(self):
        for base, head in (("", HEAD), (BASE, ""), ("abc", HEAD), (BASE, "B" * 40)):
            with self.subTest(base=base, head=head):
                self.assertTrue(rs.decide("merge_group", base, head, changes())[0])

    def test_an_unreadable_diff_runs_in_full(self):
        for error in (subprocess.CalledProcessError(128, ["git"]), OSError("git missing")):
            def failing(base, head, error=error):
                raise error
            with self.subTest(error=type(error).__name__):
                run, reason = rs.decide("merge_group", BASE, HEAD, failing)
                self.assertTrue(run)
                self.assertIn("could not be read", reason)


class Rename(unittest.TestCase):
    def git(self, *args):
        return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid",
                               "-c", "commit.gpgsign=false", *args], cwd=self.root, check=True,
                              capture_output=True, text=True).stdout.strip()

    def test_a_rename_lists_both_names(self):
        with tempfile.TemporaryDirectory() as directory:
            self.root = directory
            self.git("init", "--quiet")
            (Path(directory) / "crates/pbps-db/src").mkdir(parents=True)
            (Path(directory) / "crates/pbps-db/src/tls.rs").write_text("fn f() {}\n" * 20)
            self.git("add", ".")
            self.git("commit", "--quiet", "-m", "base")
            base = self.git("rev-parse", "HEAD")
            (Path(directory) / "crates/pbps-core/src").mkdir(parents=True)
            self.git("mv", "crates/pbps-db/src/tls.rs", "crates/pbps-core/src/tls.rs")
            self.git("commit", "--quiet", "-m", "move out")
            head = self.git("rev-parse", "HEAD")
            paths = rs.diff_paths(base, head, cwd=directory)
            self.assertIn("crates/pbps-core/src/tls.rs", paths)
            self.assertEqual(rs.triggered(paths), ["crates/pbps-db/src/tls.rs"])
            self.assertTrue(rs.decide("merge_group", base, head,
                                      lambda b, h: rs.diff_paths(b, h, cwd=directory))[0])


    def test_a_non_ascii_or_quoted_name_is_read_as_its_path(self):
        with tempfile.TemporaryDirectory() as directory:
            self.root = directory
            self.git("init", "--quiet")
            self.git("commit", "--quiet", "--allow-empty", "-m", "base")
            base = self.git("rev-parse", "HEAD")
            fixtures = Path(directory) / "crates/pbps-db/tests/fixtures"
            fixtures.mkdir(parents=True)
            for name in ("caf\u00e9.pem", 'quote"d.pem', "tab\tname.pem"):
                (fixtures / name).write_text("x\n")
            self.git("add", ".")
            self.git("commit", "--quiet", "-m", "names Git would quote")
            head = self.git("rev-parse", "HEAD")
            paths = rs.diff_paths(base, head, cwd=directory)
            self.assertEqual(sorted(paths), sorted(f"crates/pbps-db/tests/fixtures/{n}"
                                                   for n in ("caf\u00e9.pem", 'quote"d.pem', "tab\tname.pem")))
            self.assertEqual(len(rs.triggered(paths)), 3)


def git(cwd, *args):
    # Repository-local identity and no signing: the global config is never read
    # for these or written.
    return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid",
                           "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", *args],
                          cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


class GitChanged(unittest.TestCase):
    """`git_changed` on temporary clones only: it must never make a full clone
    shallow (#3455), and must still fetch a base the runner's depth-1 checkout
    lacks."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.top = Path(directory.name)
        self.origin = self.top / "origin"
        git(self.top, "init", "--quiet", str(self.origin))
        # Fetch by commit id is what the runner does; allow it on every Git.
        git(self.origin, "config", "uploadpack.allowAnySHA1InWant", "true")
        # A plain path ignores `--depth`; a file:// URL honours it.
        self.url = self.origin.as_uri()

    def commit(self, path, text):
        file = self.origin / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text)
        git(self.origin, "add", ".")
        git(self.origin, "commit", "--quiet", "-m", path)
        return git(self.origin, "rev-parse", "HEAD")

    def base_and_head(self):
        base = self.commit("docs/SPEC.md", "base\n")
        head = self.commit("crates/pbps-db/src/tls.rs", "fn f() {}\n")
        return base, head

    def clone(self, *options):
        clone = self.top / "clone"
        git(self.top, "clone", "--quiet", *options, self.url, str(clone))
        return clone

    def changed(self, base, head, clone):
        """Run `git_changed` and record every git command it runs."""
        calls, real = [], subprocess.run

        def spy(args, *rest, **options):
            calls.append(list(args))
            return real(args, *rest, **options)

        with mock.patch.object(rs.subprocess, "run", spy):
            paths = rs.git_changed(base, head, cwd=clone)
        return paths, [call for call in calls if call[1] == "fetch"]

    def shallow(self, clone):
        return git(clone, "rev-parse", "--is-shallow-repository") == "true"

    def test_a_full_clone_holding_the_base_fetches_nothing_and_stays_full(self):
        base, head = self.base_and_head()
        clone = self.clone()
        paths, fetches = self.changed(base, head, clone)
        self.assertFalse((clone / ".git/shallow").exists(), "the full clone was made shallow")
        self.assertFalse(self.shallow(clone))
        self.assertEqual(fetches, [])
        self.assertEqual(paths, rs.diff_paths(base, head, cwd=self.origin))
        self.assertEqual(rs.triggered(paths), ["crates/pbps-db/src/tls.rs"])

    def test_a_shallow_clone_without_the_base_fetches_it_at_depth_one(self):
        base, head = self.base_and_head()
        clone = self.clone("--depth=1")
        self.assertTrue(self.shallow(clone))
        paths, fetches = self.changed(base, head, clone)
        self.assertEqual(len(fetches), 1)
        self.assertIn("--depth=1", fetches[0])
        self.assertEqual(fetches[0][-1], base)
        self.assertEqual(paths, rs.diff_paths(base, head, cwd=self.origin))
        self.assertTrue(self.shallow(clone))

    def test_a_full_clone_missing_the_base_fetches_it_without_depth(self):
        # A full clone cannot hold a commit without its parents, so the missing
        # base is a newer commit: the origin's branch moves on after the clone,
        # as `origin/master` does before a local fetch. The clone holds head.
        self.commit("docs/SPEC.md", "root\n")
        head = self.commit("crates/pbps-db/src/tls.rs", "fn f() {}\n")
        clone = self.clone()
        base = self.commit("Cargo.lock", "# newer base\n")
        paths, fetches = self.changed(base, head, clone)
        self.assertEqual(len(fetches), 1)
        self.assertFalse(any(arg.startswith("--depth") for arg in fetches[0]))
        self.assertEqual(paths, rs.diff_paths(base, head, cwd=self.origin))
        self.assertEqual(rs.triggered(paths), ["Cargo.lock"])
        self.assertFalse(self.shallow(clone))
        self.assertFalse((clone / ".git/shallow").exists())

    def test_a_base_the_origin_lacks_raises_and_runs_in_full(self):
        _, head = self.base_and_head()
        clone = self.clone()
        missing = "1" * 40
        with self.assertRaises(subprocess.CalledProcessError):
            self.changed(missing, head, clone)
        run, reason = rs.decide("merge_group", missing, head,
                                lambda b, h: rs.git_changed(b, h, cwd=clone))
        self.assertTrue(run)
        self.assertIn("could not be read", reason)
        self.assertFalse(self.shallow(clone))


class Main(unittest.TestCase):
    def test_outputs_and_summary_are_written(self):
        with tempfile.TemporaryDirectory() as directory:
            output, summary = Path(directory, "out"), Path(directory, "summary")
            env = dict(os.environ, EVENT="schedule", BASE_SHA="", HEAD_SHA="",
                       GITHUB_OUTPUT=str(output), GITHUB_STEP_SUMMARY=str(summary))
            result = subprocess.run([sys.executable, str(SCRIPT)], env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0)
            self.assertEqual(output.read_bytes(), b"run=true\n")
            self.assertIn("full qualification", summary.read_text())


if __name__ == "__main__":
    unittest.main()
