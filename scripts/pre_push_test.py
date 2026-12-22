#!/usr/bin/env python3
"""Tests for scripts/pre_push.py. Run: python3 scripts/pre_push_test.py"""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import local_gate_scope
import pre_push

ROOT = Path(__file__).resolve().parents[1]
ENV = dict(pre_push.ENV, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t",
           GIT_COMMITTER_EMAIL="t@t", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
           XDG_CONFIG_HOME=os.devnull)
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
print("from git:", sorted(name for name in os.environ if name.startswith("GIT_")), os.environ["XDG_CONFIG_HOME"])
open("../ran", "a").write({!r})
sys.exit({})
"""


class Steps(unittest.TestCase):
    real = (ROOT / pre_push.WORKFLOW).read_text(encoding="utf-8")

    def test_the_real_lint_job_is_read_whole(self):
        steps = pre_push.lint_steps(self.real)
        for step in (["python3", "scripts/check-decisions.py"], ["python3", "scripts/pre_push_test.py"],
                     ["python3", "scripts/check_ignored_test_owners.py"], ["cargo", "fmt", "--all", "--check"]):
            self.assertIn(step, steps)
        self.assertNotIn(["cargo", "test", "--workspace", "--all-targets"], steps, "a step of another job")

    def test_a_warning_fails_clippy_as_it_does_in_ci(self):
        # What CI sets for every job. A new line here is one the hook has to answer for.
        environment = self.real.split("\nenv:\n")[1].split("\n\n")[0]
        self.assertEqual(environment, "  CARGO_TERM_COLOR: always\n  RUSTFLAGS: -D warnings")
        self.assertNotIn("\ndefaults:", self.real)
        self.assertEqual([step[2:] for step in pre_push.lint_steps(self.real) if step[:2] == ["cargo", "clippy"]],
                         [["--workspace", "--all-targets", "--", "-D", "warnings"]])

    def test_a_job_that_cannot_be_read_whole_is_refused(self):
        last = "      - run: python3 scripts/other.py\n"
        changed = [WORKFLOW.replace(last, last + line + "\n") for line in (
            "      - name: two\n        run: |\n          true", "        env:\n          A: b", "        if: false",
            "    env:\n      A: b", "      - uses: ./.github/actions/check", "      - run: true && false",
            "      - run: A=b true", "      - run: true | false", "      - run: true $HOME", "      - run: true 'a b'",
            "# a comment\n      - run: true > out")]
        self.assertNotIn(WORKFLOW, changed)
        nothing = WORKFLOW.replace("      - run: python3 scripts/check-decisions.py\n" + last, "")
        for workflow in ("", "jobs:\n", WORKFLOW.replace("  lint:", "  check:"), nothing, *changed):
            with self.subTest(workflow=workflow), self.assertRaises(pre_push.Refused):
                pre_push.lint_steps(workflow)

    def test_a_comment_does_not_end_the_job(self):
        last = "      - run: python3 scripts/other.py\n"
        steps = pre_push.lint_steps(WORKFLOW.replace(last, "# at the margin\n  # deeper\n\n" + last))
        self.assertEqual(steps, pre_push.lint_steps(WORKFLOW))
        self.assertEqual(len(steps), 2)

    def test_the_changed_paths_choose_the_steps(self):
        steps = pre_push.lint_steps(self.real)
        decisions = [["python3", "scripts/check_decisions_test.py"], ["python3", "scripts/check-decisions.py"]]

        def select(*paths):
            verdict, _, classes = local_gate_scope.decide(paths)
            return pre_push.select(steps, {"verdict": verdict, "classes": classes})
        self.assertEqual(select("docs/SPEC.md", "AGENTS.md"), decisions)
        python = select("docs/SPEC.md", "scripts/pr-size.py")
        self.assertEqual(python, [step for step in steps if step[0] != "cargo"])
        self.assertLess(len(decisions), len(python))
        for paths in (["docs/SPEC.md", "crates/a/src/lib.rs"], ["docs/measurements/a.json"], ["unknown"], []):
            with self.subTest(paths=paths):
                self.assertEqual(select(*paths), steps)


class Push(unittest.TestCase):
    """The hook as Git runs it: a repository with a bare remote."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.top = Path(directory.name)
        self.repo = self.top / "repo"
        self.git("init", "-q", "--bare", "-b", "master", "remote", cwd=self.top)
        self.git("init", "-q", "-b", "master", "repo", cwd=self.top)
        for name in (".githooks/pre-push", "scripts/pre_push.py", "scripts/local_gate_scope.py",
                     "scripts/check_gate_needs.py"):
            (self.repo / name).parent.mkdir(exist_ok=True)
            shutil.copy(ROOT / name, self.repo / name)
        self.write(pre_push.WORKFLOW, WORKFLOW)
        shutil.copy(ROOT / ".gitignore", self.repo / ".gitignore")
        self.write("docs/a.md", "a\n")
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

    def test_a_step_that_cannot_start_is_refused(self):
        self.write(pre_push.WORKFLOW, WORKFLOW.replace("python3 scripts/other.py", "scripts/missing.sh"))
        self.commit()
        accepted, output, _ = self.push()
        self.assertFalse(accepted)
        self.assertIn("scripts/missing.sh\ncannot start", output)

    def test_the_environment_git_gives_a_hook_does_not_reach_a_step(self):
        # In a linked worktree Git exports GIT_DIR: a step that makes its own
        # repository would write into this one.
        self.git("worktree", "add", "-q", "-b", "linked", "../linked")
        self.repo = self.top / "linked"
        self.step("other", 1)
        self.commit()
        accepted, output, _ = self.push("linked")
        self.assertFalse(accepted)
        self.assertIn("from git: ['GIT_CONFIG_COUNT', 'GIT_CONFIG_GLOBAL', 'GIT_CONFIG_KEY_0', 'GIT_CONFIG_NOSYSTEM', "
                      f"'GIT_CONFIG_VALUE_0'] {os.devnull}", output, "and none of the user's")

    def test_a_step_can_read_a_checkout_that_another_user_owns(self):
        # Git itself got this far because the user's settings trust the checkout.
        self.write("scripts/other.py", "import os, subprocess\nsubprocess.run(['git', 'ls-files'], check=True, "
                                       "env=dict(os.environ, GIT_TEST_ASSUME_DIFFERENT_OWNER='1'))\n")
        self.commit()
        accepted, output, _ = self.push()
        self.assertTrue(accepted, output)

    def test_the_hook_reads_the_checkout_with_the_settings_of_the_push(self):
        # `safe.directory` for one command arrives the same way, and is harder to try.
        (self.top / "ignore").write_text("local.txt\n", encoding="utf-8")
        self.write("local.txt", "")
        self.assertFalse(self.push()[0])
        done = self.git("-c", f"core.excludesFile={self.top / 'ignore'}", "push", "origin", "topic", check=False)
        self.assertEqual(done.returncode, 0, done.stderr)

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
        (self.repo / "target").symlink_to(self.top)
        self.assertTrue(self.push()[0], "an ignored one, and the link to a build disk")

    def test_a_tree_a_step_changed_is_refused(self):
        self.write("scripts/other.py", "open('docs/a.md', 'a').write('more')\n")
        self.commit()
        accepted, output, _ = self.push()
        self.assertFalse(accepted)
        self.assertIn("differs from the commit:\n  docs/a.md", output)

    def test_a_commit_made_meanwhile_is_refused(self):
        self.write("scripts/other.py", "import subprocess\nsubprocess.run(['git', '-c', 'user.name=t', '-c', "
                                       "'user.email=t@t', 'commit', '-q', '--allow-empty', '-m', 'c'], check=True)\n")
        self.commit()
        accepted, output, _ = self.push()
        self.assertFalse(accepted)
        self.assertIn("another commit was checked out", output)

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

    def test_a_change_its_paths_do_not_describe_runs_every_step(self):
        def unreadable_base():
            self.write("docs/c.md", "c\n")
            self.git("update-ref", "-d", "refs/remotes/origin/master")

        def symlink():
            (self.repo / "docs/a.md").unlink()
            (self.repo / "docs/a.md").symlink_to("b.md")

        for change in (lambda: None, symlink, unreadable_base):
            with self.subTest(change=change):
                change()
                self.git("add", "-A")
                self.git("commit", "-q", "--allow-empty", "-m", "c")
                accepted, output, ran = self.push()
                self.assertTrue(accepted, output)
                self.assertEqual(ran, ["check-decisions", "other"])

    def test_a_submodule_that_moved_is_a_tree_that_is_not_the_commit(self):
        inner = self.repo / "docs/inner"
        self.git("init", "-q", "docs/inner")
        self.git("commit", "-q", "--allow-empty", "-m", "c", cwd=inner)
        self.write(".gitmodules", '[submodule "docs/inner"]\n\tpath = docs/inner\n\turl = ../x\n\tignore = all\n')
        self.git("add", "-f", "docs/inner")
        self.commit()
        self.assertTrue(self.push()[0])
        self.git("commit", "-q", "--allow-empty", "-m", "c", cwd=inner)
        self.write("docs/a.md", "b\n")
        self.git("commit", "-q", "-m", "c", "docs/a.md")
        accepted, output, _ = self.push()
        self.assertFalse(accepted)
        self.assertIn("docs/inner", output)


if __name__ == "__main__":
    unittest.main()
