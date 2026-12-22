#!/usr/bin/env python3
"""The checks a `git push` runs, started by .githooks/pre-push (DEC-3622.2).

They are the steps of CI's `lint` job, read from .github/workflows/ci.yml so that
the two cannot come apart, and one check CI makes only after compiling every test:
an `#[ignore]` test with no entry in scripts/ignored-test-owners.json. Which
steps run follows the changed paths, by the classes of local_gate_scope.py:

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
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import time

import local_gate_scope

WORKFLOW = ".github/workflows/ci.yml"
OWNERS = "scripts/ignored-test-owners.json"
WORKERS = 4
# Git exports GIT_DIR and others to a hook. A check that builds a repository of
# its own would then write into this one.
ENV = {name: value for name, value in os.environ.items() if not name.startswith("GIT_")}

IGNORE = re.compile(r"\s*#\[(?:cfg_attr\(.*\b)?ignore\b")
FUNCTION = re.compile(r"\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+(\w+)")
# The one macro many live tests come from: a table of `name => body` lines.
TABLE = re.compile(r"(\s*)on_both_servers!\s*\{\s*$")
TABLE_ROW = re.compile(r"    (\w+)\s*=>")


class Refused(Exception):
    pass


def git(root, *args):
    return subprocess.run(["git", *args], cwd=root, env=ENV, check=True, capture_output=True,
                          text=True, encoding="utf-8").stdout


def lint_steps(workflow):
    """The commands of the `lint` job. A step this cannot read is an error, not a gap."""
    job = re.search(r"^  lint:\n((?:    .*\n|\s*\n|  #.*\n)*)", workflow, re.M)
    steps = re.findall(r"^      - run: ([^|>\s].*)$", job[1], re.M) if job else []
    if (not steps or len(steps) != len(re.findall(r"^\s+(?:- )?run:", job[1], re.M))
            or re.search(r"^\s+(?:- )?(?:env|if|shell|working-directory|defaults|continue-on-error):", job[1], re.M)):
        raise Refused(f"cannot read every step of the lint job in {WORKFLOW}")
    return [strict(shlex.split(step)) for step in steps]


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


def ignored_tests(source):
    names, waiting, table = set(), False, None
    for line in source.splitlines():
        # A table is read at its own depth: a `match` arm inside a body is deeper.
        opened = TABLE.match(line)
        if opened:
            table = opened[1]
        elif table is not None and line.startswith(table + "}"):
            table = None
        row = TABLE_ROW.match(line, len(table)) if table is not None and line.startswith(table) else None
        if row:
            names.add(row[1])
        waiting = waiting or bool(IGNORE.match(line))
        function = waiting and FUNCTION.match(line)
        if function:
            names.add(function[1])
            waiting = False
    return names


def registered(text):
    """Every part of every case name in the registry: a case is found by its function or its macro row."""
    return {part for group in json.loads(text)["groups"] for case in group["cases"] for part in case.split("::")}


def unregistered(root, base, paths):
    """Ignored tests of the changed files that no registry entry names, as (path, name).

    By name only, without compiling: the inventory check stays the authority, and
    finds what this does not, such as a test another macro makes. A file that held
    such a test at the base is left out, since `master` is green: the Windows build
    does not compile it, so it needs no entry (DEC-3622.2). The base is read with
    its own registry, or a branch that lost entries would excuse itself."""
    old = set(git(root, "ls-tree", "-r", "-z", "--name-only", base).split("\0"))
    known = registered((root / OWNERS).read_text(encoding="utf-8"))
    known_before = registered(git(root, "show", f"{base}:{OWNERS}")) if OWNERS in old else set()
    found = []
    for path in paths:
        if not path.endswith(".rs") or not (root / path).is_file():
            continue
        before = ignored_tests(git(root, "show", f"{base}:{path}")) if path in old else set()
        if before <= known_before:
            missing = ignored_tests((root / path).read_text(encoding="utf-8")) - known
            found += [(path, name) for name in sorted(missing)]
    return found


def uncommitted(root):
    """Paths whose content here is not the commit's, untracked ones too: a build can read one from any
    directory (`include_str!`), and the commit would pass here and fail in CI."""
    lines = git(root, "status", "--porcelain", "-z", "--no-renames", "--untracked-files=all").split("\0")
    return [line[3:] for line in lines if line]


def run(root, steps):
    """Run the steps, the cargo ones one after another; return the ones that failed."""
    def one(step):
        start = time.monotonic()
        done = subprocess.run(step, cwd=root, env=ENV, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        name = shlex.join(step)
        print(f"  {'FAILED' if done.returncode else 'ok':6} {time.monotonic() - start:5.0f}s  {name}",
              file=sys.stderr, flush=True)
        return (name, done.stdout.decode("utf-8", "replace")) if done.returncode else None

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
    dirty = uncommitted(root)
    if dirty:
        raise Refused("the checks read the working tree, and it differs from the commit:\n  " + "\n  ".join(dirty))
    problems = []
    steps = lint_steps((root / WORKFLOW).read_text(encoding="utf-8"))
    try:
        base = git(root, "merge-base", "origin/master", head).strip()
    except subprocess.CalledProcessError:
        print("pre-push: no merge base with origin/master, so every check runs", file=sys.stderr)
        paths = None
    else:
        paths = [path for path in git(root, "diff", "--name-only", "-z", "--no-renames", base, head).split("\0") if path]
        missing = unregistered(root, base, paths)
        if missing:
            # Reported beside the steps, not before them: the way past it is `--no-verify`,
            # and whoever takes it must have seen the rest pass.
            problems.append(f"ignored tests with no entry in {OWNERS}:\n"
                            + "".join(f"  {path}: {name}\n" for path, name in missing)
                            + "Add an exact entry (docs/TEST-EXECUTION.md). If the Windows build does not compile the\n"
                            "test, `python3 scripts/ignored_test_inventory.py` passes without one. Then, with nothing\n"
                            "else refused, push with --no-verify.")
    selected = select(steps, paths)
    print(f"pre-push: {len(selected)} of the {len(steps)} steps of CI's lint job", file=sys.stderr, flush=True)
    problems += [f"{name}\n{output[-4000:]}" for name, output in run(root, selected)]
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
