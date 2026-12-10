#!/usr/bin/env python3
"""Print a branch's changed lines as production code and tests (#2355).

AGENTS.md caps a pull request's production code and its tests separately, so
a PR that carries the negative cases and revert witnesses this repository
requires is not split for them. Counting both in one number is what the
separate caps exist to avoid, and a count by file name alone would book every
inline `#[cfg(test)]` module as production code; this script draws the line
inside the file.

Usage: python3 scripts/pr-size.py [BASE]   (default: origin/master)

Changed lines are additions plus deletions against the merge base. `docs/`
and Markdown count toward neither budget.

Test regions inside a Rust source file are top-level `#[cfg(test)]` modules
as rustfmt lays them out: the attribute and `mod name {` at column 0, closed
by a `}` at column 0. Lines inside string literals (raw ones included) and
block comments never open a region, so a test fixture that spells out a
module does not turn the code after it into tests. Attribute and comment lines
between `#[cfg(test)]` and the module belong to the region; before any other
item they stay production, as the item does.

A whole `.rs` file is tests when the compiler builds it only in tests (#3429):
every file that mounts it with `mod name;` (by Rust's module path rules or
through `#[path]`) does so under `#[cfg(test)]`, or is itself tests. A deleted
file is judged by its parents at the base, any other by its parents at the
head.
"""

import posixpath
import re
import subprocess
import sys

TEST_PATH = re.compile(
    r"(^|/)tests?/"
    r"|(^|/)tests\.rs$"
    r"|_tests?\.rs$"
    r"|(^|/)fixtures/"
    r"|(^|/)test_support"
    r"|\.golden$"
    r"|^scripts/[^/]*_test\.py$"
)
CFG_TEST = re.compile(r"#\[cfg\((all\()?test\b")
MOD_OPEN = re.compile(r"(pub(\([^)]*\))? )?mod \w+ \{$")
MOD_DECL = re.compile(r"(pub(\([^)]*\))? )?mod (\w+);$")
PATH_ATTR = re.compile(r'#\[path = "([^"]+)"\]$')


def category(path):
    """'docs', 'tests' or 'production' for a whole file, or 'rust' when the
    answer depends on the line."""
    if path.startswith("docs/") or path.endswith(".md"):
        return "docs"
    if TEST_PATH.search(path):
        return "tests"
    if path.endswith(".rs"):
        return "rust"
    return "production"


def code_starts(text):
    """For each line, whether it starts outside any string or block comment."""
    starts = []
    state = None  # None, '"', ('r', hashes) or ('/*', depth)
    i, n = 0, len(text)
    starts.append(True)
    while i < n:
        c = text[i]
        if c == "\n":
            starts.append(state is None)
            i += 1
            continue
        if state is None:
            if text.startswith("//", i):
                j = text.find("\n", i)
                i = n if j < 0 else j
                continue
            if text.startswith("/*", i):
                state, i = ("/*", 1), i + 2
                continue
            m = re.match(r"b?r(#*)\"", text[i:])
            if m and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
                state, i = ("r", len(m.group(1))), i + m.end()
                continue
            if c == "'":
                # A char literal ('"', '\'', 'x') or a lifetime ('a): skip the
                # literal so its quote cannot open a string.
                m = re.match(r"'(\\.|[^\\'\n])'", text[i:])
                i += m.end() if m else 1
                continue
            if c == '"':
                state, i = '"', i + 1
                continue
            i += 1
        elif state == '"':
            if c == "\\":
                # A line continuation still ends a line, inside the string.
                if text.startswith("\n", i + 1):
                    starts.append(False)
                i += 2
                continue
            if c == '"':
                state = None
            i += 1
        elif state[0] == "r":
            close = '"' + "#" * state[1]
            if text.startswith(close, i):
                state, i = None, i + len(close)
                continue
            i += 1
        else:
            if text.startswith("*/", i):
                depth = state[1] - 1
                state, i = (None if depth == 0 else ("/*", depth)), i + 2
                continue
            if text.startswith("/*", i):
                state, i = ("/*", state[1] + 1), i + 2
                continue
            i += 1
    return starts


def test_lines(text, starts=None):
    """The 1-based numbers of the lines inside top-level test modules, and of
    the top-level `mod name;` declarations under `#[cfg(test)]`. `starts` is
    `code_starts(text)`, when the caller has it already."""
    lines = text.split("\n")
    starts = code_starts(text) if starts is None else starts
    # `pending` holds the `#[cfg(test)]` line and the attribute and comment
    # lines after it: they join the region only once a module follows.
    inside, pending, found = False, [], set()
    for number, (line, code) in enumerate(zip(lines, starts), 1):
        if inside:
            found.add(number)
            if line == "}" and code:
                inside = False
            continue
        if not code:
            pending = []
        elif CFG_TEST.match(line):
            pending.append(number)
        elif pending and line.startswith(("#[", "//")):
            pending.append(number)
        elif pending and (MOD_OPEN.match(line) or MOD_DECL.match(line)):
            found.update(pending, [number])
            inside = bool(MOD_OPEN.match(line))
            pending = []
        else:
            pending = []
    return found


def mounts(parent, text, starts, tests):
    """Yield (path, in_tests) for each top-level `mod name;` of the file
    `parent`: the file it mounts and whether it sits under `#[cfg(test)]`.
    A file without `#[path]` yields both places the module may live.
    `starts` and `tests` are `code_starts(text)` and `test_lines(text)`."""
    here = posixpath.dirname(parent)
    stem = posixpath.basename(parent)[: -len(".rs")]
    # lib.rs, main.rs and mod.rs own their directory; foo.rs owns foo/.
    own = here if stem in ("lib", "main", "mod") else posixpath.join(here, stem)
    attr = None
    lines = text.split("\n")
    for number, (line, code) in enumerate(zip(lines, starts), 1):
        decl = MOD_DECL.match(line) if code else None
        if decl:
            name = decl.group(3)
            if attr:
                # `#[path]` outside an inline module is relative to the
                # mounting file's directory, whatever kind of file that is.
                paths = [posixpath.normpath(posixpath.join(here, attr))]
            else:
                paths = [f"{own}/{name}.rs", f"{own}/{name}/mod.rs"]
            for path in paths:
                yield path, number in tests
        path_attr = PATH_ATTR.match(line) if code else None
        if path_attr:
            attr = path_attr.group(1)
        elif not (code and line.startswith(("#[", "//"))):
            attr = None


class Tree:
    """The files of one revision, each read and parsed at most once."""

    def __init__(self, rev):
        self.rev = rev
        self.files = set(git("ls-tree", "-r", "--name-only", rev).split("\n"))
        self.parsed = {}
        self.mounted = {}
        self.verdicts = {}
        self.pathed = None

    def parse(self, path):
        """(text, code_starts, test_lines) of `path`. Scanning is the costly
        step, and a changed file is often a parent too."""
        if path not in self.parsed:
            text = git("show", f"{self.rev}:{path}")
            starts = code_starts(text)
            self.parsed[path] = (text, starts, test_lines(text, starts))
        return self.parsed[path]

    def mounts_of(self, parent):
        if parent not in self.mounted:
            self.mounted[parent] = list(mounts(parent, *self.parse(parent)))
        return self.mounted[parent]

    def path_parents(self, path):
        """The files whose `#[path]` attribute names `path`. They come from
        the attribute lines alone, so a large file with many `#[path]`
        modules is parsed only when one of them names the file judged."""
        if self.pathed is None:
            found = subprocess.run(
                ["git", "grep", "-F", "#[path = ", self.rev, "--", "*.rs"],
                capture_output=True, text=True,
            )
            if found.returncode not in (0, 1):
                raise subprocess.CalledProcessError(found.returncode, found.args)
            self.pathed = {}
            for line in found.stdout.split("\n"):
                parent, _, attr = line[len(self.rev) + 1:].partition(":")
                value = re.search(r'#\[path = "([^"]+)"\]', attr)
                if value:
                    target = posixpath.normpath(
                        posixpath.join(posixpath.dirname(parent), value.group(1))
                    )
                    self.pathed.setdefault(target, set()).add(parent)
        return self.pathed.get(path, set())


def mounted_in_tests(tree, path):
    """Whether the compiler builds the file `path` only in tests: some file
    mounts it, and every file that does mounts it under `#[cfg(test)]` or is
    itself tests. A file no one mounts (a crate root) is not."""
    if path not in tree.verdicts:
        # A module cycle cannot compile; reading one as production ends it.
        tree.verdicts[path] = False
        owner = posixpath.dirname(path)
        if posixpath.basename(path) == "mod.rs":
            owner = posixpath.dirname(owner)
        candidates = {f"{owner}.rs"} | {
            f"{owner}/{root}" for root in ("lib.rs", "main.rs", "mod.rs")
        }
        candidates = (candidates | tree.path_parents(path)) & (tree.files - {path})
        verdicts = [
            in_tests
            or category(parent) == "tests"
            or mounted_in_tests(tree, parent)
            for parent in sorted(candidates)
            for mounted, in_tests in tree.mounts_of(parent)
            if mounted == path
        ]
        tree.verdicts[path] = bool(verdicts) and all(verdicts)
    return tree.verdicts[path]


def git(*args):
    return subprocess.run(
        ["git", *args], check=True, capture_output=True, text=True
    ).stdout


def changed(base, head):
    """Yield (path, side, line number) for every changed line; side is '-'
    for a deletion (old file) and '+' for an addition (new file)."""
    diff = git("diff", "-U0", "--no-color", "--no-renames", base, head)
    path = None
    hunk = re.compile(r"@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@")
    old = new = 0
    # `---`/`+++` name the file only in the header before the first hunk: a
    # deleted SQL comment line also reads `--- ...`.
    header = False
    for line in diff.split("\n"):
        if line.startswith("diff --git "):
            path, header = None, True
        elif header and line.startswith("--- "):
            if line != "--- /dev/null":
                path = line[6:]
        elif header and line.startswith("+++ "):
            if line != "+++ /dev/null":
                path = line[6:]
        elif line.startswith("@@"):
            header = False
            m = hunk.match(line)
            old, new = int(m.group(1)), int(m.group(2))
        elif line.startswith("-") and path:
            yield path, "-", old
            old += 1
        elif line.startswith("+") and path:
            yield path, "+", new
            new += 1


def measure(base, head="HEAD"):
    base = git("merge-base", base, head).strip()
    totals = {"production": 0, "tests": 0, "docs": 0}
    trees = {rev: Tree(rev) for rev in (base, head)}
    whole, regions = {}, {}
    for path, side, number in changed(base, head):
        kind = category(path)
        if kind == "rust" and path not in whole:
            tree = trees[head] if path in trees[head].files else trees[base]
            whole[path] = mounted_in_tests(tree, path)
        if kind == "rust" and whole[path]:
            kind = "tests"
        if kind == "rust":
            key = (path, side)
            if key not in regions:
                rev = base if side == "-" else head
                regions[key] = trees[rev].parse(path)[2]
            kind = "tests" if number in regions[key] else "production"
        totals[kind] += 1
    return totals


def main():
    base = sys.argv[1] if len(sys.argv) > 1 else "origin/master"
    totals = measure(base)
    for kind in ("production", "tests", "docs"):
        print(f"{kind}: {totals[kind]}")


if __name__ == "__main__":
    main()
