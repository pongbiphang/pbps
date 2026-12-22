#!/usr/bin/env python3
"""The checks a `git push` runs, started by .githooks/pre-push (DEC-3622.2).

They are the steps of CI's `lint` job, read from .github/workflows/ci.yml so that
the two cannot come apart. Which steps run follows the changed paths, by the classes
of local_gate_scope.py:

  - documentation only: the decision checks;
  - workflows and scripts no live run reads: every step but the cargo ones;
  - anything else, or a base that cannot be read: every step.

The checks read the working tree, so a push is refused while the tree differs
from the commit. A pushed commit that is not checked out here is not checked, and
the output says so. CI stays the authority; this only finds sooner what it would
refuse. A push to `master` is refused outright.

Standard library and Git only.
"""

from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import time

import check_gate_needs
import local_gate_scope

WORKFLOW = ".github/workflows/ci.yml"
WORKERS = 4
# Git exports GIT_DIR and others to a hook. A check that builds a repository of
# its own would then write into this one.
ENV = {name: value for name, value in os.environ.items() if not name.startswith("GIT_")}
# Nor may such a repository take the user's settings: `commit.gpgSign` fails its
# commits. Cargo keeps them, since it reads its proxy from there.
STEP_ENV = dict(ENV, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")

JOB_KEY = re.compile(r"    (?:name|needs|runs-on|timeout-minutes|steps):")
RUN = re.compile(r"      - run: ([\w./ -]+)")
SETUP = re.compile(r"      - uses: (?:actions/(?:checkout|setup-python|setup-node)|dtolnay/rust-toolchain|Swatinem/rust-cache)@")


class Refused(Exception):
    pass


def git(root, *args):
    return subprocess.run(["git", *args], cwd=root, env=ENV, check=True, capture_output=True,
                          text=True, encoding="utf-8").stdout


def lint_steps(workflow):
    """The commands of the `lint` job, every line of which must have a form known here.

    What this skipped would be a check that did not run and did not say so: a shell
    operator, a step's own `env:` or `if:`, an action that is itself a check."""
    steps, setup = [], False
    try:
        lines = check_gate_needs.jobs(workflow)["lint"]
    except (KeyError, ValueError) as error:
        raise Refused(f"cannot read the lint job in {WORKFLOW}: {error}") from error
    for line in lines:
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        command = RUN.fullmatch(line)
        if command:
            steps.append(strict(command[1].split()))
            setup = False
        elif SETUP.match(line):
            setup = True
        elif not (JOB_KEY.match(line) or (setup and line.startswith("        "))):
            raise Refused(f"cannot read this line of the lint job in {WORKFLOW}: {line.strip()}")
    if not steps:
        raise Refused(f"the lint job in {WORKFLOW} runs nothing")
    return steps


def strict(step):
    """CI refuses a warning through RUSTFLAGS. Set here, that would rebuild every dependency
    each time a push and an ordinary build take turns, so clippy is told instead."""
    return [*step, "--", "-D", "warnings"] if step[:2] == ["cargo", "clippy"] else step


def select(steps, paths):
    """The steps the changed paths need; `paths` is None when they are unknown."""
    classes = [local_gate_scope.classify(path) for path in paths] if paths is not None else [(False, "")]
    if not all(free for free, _ in classes):
        return steps
    if all(label == "documentation" for _, label in classes):
        return [step for step in steps if "decisions" in step[-1]]
    return [step for step in steps if step[0] != "cargo"]


def differences(root, head):
    """How the tree here is not the commit `head`: at most one message.

    Untracked files count: a build can read one from any directory (`include_str!`),
    and the commit would pass here and fail in CI."""
    if git(root, "rev-parse", "HEAD").strip() != head:
        return ["another commit was checked out while the checks ran"]
    lines = git(root, "status", "--porcelain", "-z", "--no-renames", "--untracked-files=all").split("\0")
    paths = [line[3:] for line in lines if line]
    return ["the checks read the working tree, and it differs from the commit:\n  " + "\n  ".join(paths)] if paths else []


def run(root, steps):
    """Run the steps, the cargo ones one after another; return the ones that failed."""
    def one(step):
        start = time.monotonic()
        name = shlex.join(step)
        try:
            done = subprocess.run(step, cwd=root, env=ENV if step[0] == "cargo" else STEP_ENV,
                                  stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            failed, output = done.returncode != 0, done.stdout.decode("utf-8", "replace")
        except OSError as error:
            failed, output = True, f"cannot start: {error}"
        print(f"  {'FAILED' if failed else 'ok':6} {time.monotonic() - start:5.0f}s  {name}", file=sys.stderr, flush=True)
        return (name, output) if failed else None

    cargo = [step for step in steps if step[0] == "cargo"]
    with ThreadPoolExecutor(WORKERS) as pool:
        lane = pool.submit(lambda: [one(step) for step in cargo])
        others = list(pool.map(one, [step for step in steps if step[0] != "cargo"]))
        return [failure for failure in others + lane.result() if failure]


def check(root, pushed):
    """Raise Refused, or return after every selected check passed."""
    if any(ref == "refs/heads/master" for _, _, ref, _ in pushed):
        raise Refused("nothing is pushed to master; open a pull request")
    commits = {sha for _, sha, ref, _ in pushed if ref.startswith("refs/heads/") and set(sha) != {"0"}}
    head = git(root, "rev-parse", "HEAD").strip()
    for sha in sorted(commits - {head}):
        print(f"pre-push: {sha[:9]} is not checked out here, so it is not checked", file=sys.stderr)
    if head not in commits:
        return
    problems = differences(root, head)
    if problems:
        raise Refused(problems[0])
    steps = lint_steps((root / WORKFLOW).read_text(encoding="utf-8"))
    try:
        base = git(root, "merge-base", "origin/master", head).strip()
    except subprocess.CalledProcessError:
        print("pre-push: no merge base with origin/master, so every check runs", file=sys.stderr)
        paths = None
    else:
        paths = [path for path in git(root, "diff", "--name-only", "-z", "--no-renames", base, head).split("\0") if path]
    selected = select(steps, paths)
    print(f"pre-push: {len(selected)} of the {len(steps)} steps of CI's lint job", file=sys.stderr, flush=True)
    problems += [f"{name}\n{output[-4000:]}" for name, output in run(root, selected)]
    # Again, because a check can write: clippy brings a stale Cargo.lock up to date.
    problems += differences(root, head)
    if problems:
        raise Refused("\n".join(problems))


def main():
    try:
        check(Path.cwd(), [line.split() for line in sys.stdin if line.strip()])
    except Refused as refusal:
        print(f"pre-push: refused: {refusal}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
