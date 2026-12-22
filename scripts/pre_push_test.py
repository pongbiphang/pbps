#!/usr/bin/env python3
"""Tests for scripts/pre_push.py. Run: python3 scripts/pre_push_test.py"""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import pre_push

ROOT = Path(__file__).resolve().parents[1]
ENV = dict(pre_push.ENV, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t",
           GIT_COMMITTER_EMAIL="t@t", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
WORKFLOW = """\
jobs:
  lint:
    steps:
      - uses: actions/checkout@v7
      - run: python3 scripts/check-decisions.py
      - run: python3 scripts/other.py
  quick:
    steps:
      - run: python3 scripts/slow.py
"""
STEP = """\
import os, sys
print("from git:", [name for name in os.environ if name.startswith("GIT_")])
open("../ran", "a").write({!r})
sys.exit({})
"""


class Steps(unittest.TestCase):
    real = (ROOT / pre_push.WORKFLOW).read_text(encoding="utf-8")

    def test_the_real_lint_job_is_read_whole(self):
        steps = pre_push.lint_steps(self.real)
        for step in (["python3", "scripts/check-decisions.py"], ["python3", "scripts/pre_push_test.py"],
                     ["cargo", "fmt", "--all", "--check"]):
            self.assertIn(step, steps)
        self.assertNotIn(["cargo", "test", "--workspace", "--all-targets"], steps, "a step of another job")

    def test_a_warning_fails_clippy_as_it_does_in_ci(self):
        self.assertRegex(self.real, r"(?m)^  RUSTFLAGS: -D warnings$", "CI's own policy, which this stands for")
        self.assertEqual([step[2:] for step in pre_push.lint_steps(self.real) if step[:2] == ["cargo", "clippy"]],
                         [["--workspace", "--all-targets", "--", "-D", "warnings"]])

    def test_a_job_that_cannot_be_read_whole_is_refused(self):
        block = WORKFLOW.replace("  quick:", "      - name: two\n        run: |\n          true\n  quick:")
        changed = [WORKFLOW.replace("other.py\n", f"other.py\n        {key}\n")
                   for key in ("env:\n          A: b", "if: false", "working-directory: x")]
        for workflow in ("", "jobs:\n", WORKFLOW.replace("  lint:", "  check:"), block, *changed):
            with self.subTest(workflow=workflow), self.assertRaises(pre_push.Refused):
                pre_push.lint_steps(workflow)

    def test_the_changed_paths_choose_the_steps(self):
        steps = pre_push.lint_steps(self.real)
        decisions = [["python3", "scripts/check_decisions_test.py"], ["python3", "scripts/check-decisions.py"]]
        self.assertEqual(pre_push.select(steps, ["docs/SPEC.md", "AGENTS.md"]), decisions)
        python = pre_push.select(steps, ["docs/SPEC.md", "scripts/pr-size.py"])
        self.assertEqual(python, [step for step in steps if step[0] != "cargo"])
        self.assertLess(len(decisions), len(python))
        for paths in (["docs/SPEC.md", "crates/a/src/lib.rs"], ["docs/measurements/a.json"], ["unknown"], None):
            with self.subTest(paths=paths):
                self.assertEqual(pre_push.select(steps, paths), steps)


class IgnoredTests(unittest.TestCase):
    def test_ignored_functions_and_table_rows_are_named_and_others_are_not(self):
        source = """
#[test]
#[ignore = "live"]
fn plain() {}
    #[tokio::test]
    #[cfg_attr(windows, ignore)]
    #[allow(dead_code)]
    pub(crate) async fn attributed() {}
#[test]
fn ordinary() {}
// #[ignore] in a comment
fn commented() {}
on_both_servers! {
    row => |pg| support::row(pg),
    long => |pg| match pg {
        arm => 1,
    },
}
mod nested {
    on_both_servers! {
        inner => |pg| support::inner(pg),
    }
    fn after() {
        match x {
        other => 1,
        }
    }
}
"""
        self.assertEqual(pre_push.ignored_tests(source), {"plain", "attributed", "row", "long", "inner"})


class Push(unittest.TestCase):
    """The hook as Git runs it: a repository with a bare remote."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.top = Path(directory.name)
        self.repo = self.top / "repo"
        self.git("init", "-q", "--bare", "-b", "master", "remote", cwd=self.top)
        self.git("init", "-q", "-b", "master", "repo", cwd=self.top)
        for name in (".githooks/pre-push", "scripts/pre_push.py", "scripts/local_gate_scope.py"):
            (self.repo / name).parent.mkdir(exist_ok=True)
            shutil.copy(ROOT / name, self.repo / name)
        self.write(pre_push.WORKFLOW, WORKFLOW)
        self.write(".gitignore", "__pycache__/\n")
        self.write("docs/a.md", "a\n")
        self.write("crates/old.rs", "#[ignore]\nfn known() {}\n")
        self.write("crates/unix.rs", "#[ignore]\nfn not_on_windows() {}\n")
        self.write(pre_push.OWNERS, json.dumps({"groups": [{"cases": ["m::known", "m::added"]}]}))
        self.step("check-decisions")
        self.step("other")
        self.commit()
        self.git("remote", "add", "origin", "../remote")
        self.git("push", "-q", "origin", "master")
        self.git("config", "core.hooksPath", ".githooks")
        self.git("checkout", "-q", "-b", "topic")

    def git(self, *args, cwd=None, check=True):
        return subprocess.run(["git", *args], cwd=cwd or self.repo, env=ENV, check=check, capture_output=True, text=True)

    def write(self, name, text):
        path = self.repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def step(self, name, status=0):
        self.write(f"scripts/{name}.py", STEP.format(name + " ", status))

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "c")

    def push(self, *args):
        """(was it accepted, what it printed, the steps that ran)"""
        ran = self.top / "ran"
        ran.unlink(missing_ok=True)
        done = self.git("push", "origin", *(args or ("topic",)), check=False)
        return done.returncode == 0, done.stderr, sorted(ran.read_text().split()) if ran.exists() else []

    def remote_has(self, branch):
        return bool(self.git("ls-remote", "origin", f"refs/heads/{branch}").stdout)

    def test_a_docs_push_runs_the_decision_check_alone(self):
        self.write("docs/a.md", "b\n")
        self.commit()
        accepted, output, ran = self.push()
        self.assertTrue(accepted, output)
        self.assertEqual(ran, ["check-decisions"])

    def test_a_failing_step_stops_the_push_and_the_rest_still_report(self):
        self.step("check-decisions", 1)
        self.commit()
        accepted, output, ran = self.push()
        self.assertFalse(accepted)
        self.assertFalse(self.remote_has("topic"))
        self.assertEqual(ran, ["check-decisions", "other"])
        self.assertIn("refused: python3 scripts/check-decisions.py", output)

    def test_the_environment_git_gives_a_hook_does_not_reach_a_step(self):
        # In a linked worktree Git exports GIT_DIR: a step that makes its own
        # repository would write into this one.
        self.git("worktree", "add", "-q", "-b", "linked", "../linked")
        self.repo = self.top / "linked"
        self.step("other", 1)
        self.commit()
        accepted, output, _ = self.push("linked")
        self.assertFalse(accepted)
        self.assertIn("from git: []", output)

    def test_master_is_refused_whatever_is_pushed_to_it(self):
        self.write("docs/a.md", "b\n")
        self.commit()
        for args in (("topic:master",), ("topic", "topic:master")):
            with self.subTest(args=args):
                accepted, output, ran = self.push(*args)
                self.assertFalse(accepted)
                self.assertIn("nothing is pushed to master", output)
                self.assertEqual(ran, [])

    def test_a_tree_that_is_not_the_commit_is_refused(self):
        self.write("docs/a.md", "b\n")
        self.commit()
        self.write("docs/a.md", "c\n")
        self.assertFalse(self.push()[0], "a tracked change")
        self.write("docs/a.md", "b\n")
        self.write("docs/measurements/forgotten.json", "")
        accepted, output, _ = self.push()
        self.assertFalse(accepted, "an untracked file a build can read")
        self.assertIn("docs/measurements/forgotten.json", output)
        self.write(".git/info/exclude", "docs/measurements/\n")
        self.assertTrue(self.push()[0], "an ignored one")

    def test_a_deletion_and_a_commit_not_checked_out_run_nothing(self):
        self.write("docs/a.md", "b\n")
        self.commit()
        self.assertTrue(self.push()[0])
        accepted, output, ran = self.push("topic~1:refs/heads/older")
        self.assertTrue(accepted, output)
        self.assertIn("is not checked out here", output)
        self.assertEqual(ran, [])
        accepted, output, ran = self.push("--delete", "topic")
        self.assertTrue(accepted, output)
        self.assertEqual(ran, [])

    def test_an_unreadable_base_runs_every_step(self):
        self.write("docs/a.md", "b\n")
        self.commit()
        self.git("update-ref", "-d", "refs/remotes/origin/master")
        accepted, output, ran = self.push()
        self.assertTrue(accepted, output)
        self.assertEqual(ran, ["check-decisions", "other"])

    def test_a_new_ignored_test_needs_an_entry(self):
        self.write("crates/new.rs", "#[ignore]\nfn added() {}\n#[ignore]\nfn left_out() {}\n")
        self.commit()
        accepted, output, ran = self.push()
        self.assertFalse(accepted)
        self.assertEqual(ran, ["check-decisions", "other"], "the way past it is taken knowing the rest")
        self.assertIn("crates/new.rs: left_out", output)
        self.assertNotIn("added", output)

    def test_an_entry_the_branch_lost_does_not_excuse_its_test(self):
        self.write(pre_push.OWNERS, json.dumps({"groups": [{"cases": ["m::added"]}]}))
        self.write("crates/old.rs", "#[ignore]\nfn known() {}\n// touched\n")
        self.commit()
        accepted, output, _ = self.push()
        self.assertFalse(accepted)
        self.assertIn("crates/old.rs: known", output)

    def test_a_file_that_already_holds_an_unregistered_test_is_left_to_ci(self):
        self.write("crates/unix.rs", "#[ignore]\nfn not_on_windows() {}\n#[ignore]\nfn another() {}\n")
        self.commit()
        accepted, output, _ = self.push()
        self.assertTrue(accepted, output)


if __name__ == "__main__":
    unittest.main()
