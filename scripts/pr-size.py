#!/usr/bin/env python3
"""Print a branch's changed lines as production code and tests (#2355).

docs/workflow/issues.md caps a pull request's production code and its tests
separately, so a PR that carries the negative cases and revert witnesses this repository
requires is not split for them. Counting both in one number is what the
separate caps exist to avoid, and a count by file name alone would book every
inline `#[cfg(test)]` module as production code; this script draws the line
inside the file.

Usage: python3 scripts/pr-size.py [BASE]   (default: origin/master)

Changed lines are additions plus deletions against the merge base. `docs/`
and Markdown count toward neither budget.

Test regions inside a Rust source file are its `#[cfg(test)]` modules, from
their first attribute to their closing `}` or `;`. Module declarations are
read from code tokens: text in string literals and comments never declares a
module, and comments or line breaks between the tokens change nothing.
`#[cfg(test)]` on any other item leaves it production.

A whole `.rs` file is tests when the compiler builds it only in tests (#3429):
some module declaration loads it, every one does so under `#[cfg(test)]` or
from a file that is itself tests, and it is no Cargo target root. Mounts are
resolved by Rust's module path rules, `#[path]` and inline modules included.
When unsure, the script answers production: that error leaves a test file
in the production budget, where the other would hide production code from
it. A deleted file is judged at the base, any other at the head.
"""

import posixpath
import re
import subprocess
import sys
import tomllib

TEST_PATH = re.compile(
    r"(^|/)tests?/"
    r"|(^|/)tests\.rs$"
    r"|_tests?\.rs$"
    r"|(^|/)fixtures/"
    r"|(^|/)test_support"
    r"|\.golden$"
    r"|^scripts/[^/]*_test\.py$"
)
# Raw strings of every prefix (r, br, cr): tried before identifiers, so a
# `cr#"..."#` is never read as the identifier `cr` and a string ending early.
RAW_STRING = re.compile(r'[bc]?r(#*)"')
CHAR = re.compile(r"'(?:\\(?:u\{[0-9A-Fa-f_]*\}|x[0-9A-Fa-f]{2}|.)|[^\\'\n])'")
ASCII_CONTINUE = re.compile(r"[A-Za-z0-9_]*")
# A Cargo target root by convention, relative to its package's directory.
# Every file under benches/ and examples/ is booked as a root: a helper there
# that is not one only loses a test verdict it could never have had.
ROOT = re.compile(
    r"(src/(lib|main)\.rs|src/bin/[^/]+\.rs|src/bin/[^/]+/main\.rs|build\.rs"
    r"|(benches|examples)/.+\.rs)$"
)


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


def tokens(text):
    """Yield (token, line) for the code of a Rust file: identifiers, string
    literals (a '"' and the body) and single punctuation characters. Comments,
    whitespace, char literals and lifetimes yield nothing."""
    i, n, line = 0, len(text), 1
    while i < n:
        c = text[i]
        if c.isspace():
            line += c == "\n"
            i += 1
        elif text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j
        elif text.startswith("/*", i):
            depth, i = 1, i + 2
            while i < n and depth:
                if text.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                elif text.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                else:
                    line += text[i] == "\n"
                    i += 1
        elif m := RAW_STRING.match(text, i):
            close = '"' + m.group(1)
            j = text.find(close, m.end())
            j = n if j < 0 else j
            yield '"' + text[m.end():j], line
            line += text.count("\n", i, j)
            i = j + len(close)
        elif c == '"' or text.startswith(('b"', 'c"'), i):
            start = j = i + 1 + (c != '"')
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            yield '"' + text[start:j], line
            line += text.count("\n", i, j)
            i = j + 1
        elif c == "'":
            m = CHAR.match(text, i)
            i = m.end() if m else i + 1
        elif word := identifier(text, i):
            yield word, line
            i += len(word)
        else:
            yield c, line
            i += 1


def identifier(text, i=0, raw=True):
    """The identifier at `text[i]`, `r#` included, or "" if none starts there.
    Rust identifiers are XID_Start or `_`, then XID_Continue (stable since
    1.53), the rule `str.isidentifier` implements. Python's Unicode word
    class is not that rule: it refuses the combining marks of NFC `नमस्ते`.
    The ASCII class only skips ahead between checks."""
    start = i + 2 if raw and text.startswith("r#", i) else i
    j = start
    while j < len(text) and (text[start:j] + text[j]).isidentifier():
        j = ASCII_CONTINUE.match(text, j + 1).end()
    if j == start:
        return identifier(text, i, False) if start > i else ""
    return text[i:j]


def is_identifier(word):
    return bool(word) and identifier(word) == word


def cfg_test(body):
    """Whether an attribute's tokens are `cfg(test)` or `cfg(all(.., test, ..))`.
    Rust allows a trailing comma in both lists: `cfg(test,)` is `cfg(test)`,
    and `all(test, unix,)` reads the same once its `test` is found."""
    if body[:4] == ["cfg", "(", "test", ")"] or body[:5] == ["cfg", "(", "test", ",", ")"]:
        return True
    if body[:4] != ["cfg", "(", "all", "("]:
        return False
    depth = 0
    for token in body[4:]:
        if token == ")" and depth == 0:
            return False
        depth += {"(": 1, ")": -1}.get(token, 0)
        if token == "test" and depth == 0:
            return True
    return False


class Decl:
    """One `mod name;` or `mod name { ... }` in a file."""

    def __init__(self, name, inline, test, path, within, in_block, first, last):
        self.name, self.inline, self.test, self.path = name, inline, test, path
        # The enclosing inline modules, outermost first; `in_block` when a
        # function or other non-module block encloses it.
        self.within, self.in_block = within, in_block
        self.first, self.last = first, last


def declarations(text):
    """The module declarations of a Rust file, and whether its braces
    balanced: when they do not, no answer drawn from them is trusted."""
    toks = list(tokens(text))
    found, stack, attrs, i = [], [], [], 0
    while i < len(toks):
        tok, line = toks[i]
        nxt = [t for t, _ in toks[i + 1:i + 3]] if tok in ("#", "mod") else []
        if tok == "#" and nxt[:1] in (["["], ["!"]):
            inner = nxt[0] == "!"
            j = k = i + 2 + inner
            depth = 1
            while k < len(toks) and depth:
                depth += {"[": 1, "]": -1}.get(toks[k][0], 0)
                k += 1
            body = [t for t, _ in toks[j:k - 1]]
            if not inner:
                value = body[2][1:] if body[:2] == ["path", "="] and len(body) == 3 else None
                attrs.append((line, cfg_test(body), value))
            i = k
            continue
        if tok == "mod" and len(nxt) >= 2 and is_identifier(nxt[0]) and nxt[1] in (";", "{"):
            within = tuple(d for d in stack if d)
            decl = Decl(
                nxt[0].removeprefix("r#"), nxt[1] == "{",
                any(a[1] for a in attrs) or any(d.test for d in within),
                next((a[2] for a in reversed(attrs) if a[2]), None),
                within, None in stack, attrs[0][0] if attrs else line,
                None if nxt[1] == "{" else toks[i + 2][1],
            )
            found.append(decl)
            if decl.inline:
                stack.append(decl)
            attrs, i = [], i + 3
            continue
        if tok == "{":
            stack.append(None)
        elif tok == "}" and stack:
            closed = stack.pop()
            if closed:
                closed.last = line
        if tok in ("{", "}", ";"):
            attrs = []
        i += 1
    return found, not stack


def regions(decls, balanced):
    """The 1-based numbers of the lines of the `#[cfg(test)]` modules."""
    found = set()
    if balanced:
        for decl in decls:
            if decl.test:
                found.update(range(decl.first, decl.last + 1))
    return found


def test_lines(text):
    return regions(*declarations(text))


def mounts(parent, decls, balanced, owns_dir):
    """Yield (path, via_path, in_tests, decl) for each file the declarations of the
    file `parent` load, read as Rust does. `owns_dir` is how `parent` itself
    is loaded: a crate root, a mod.rs or a `#[path]` file keeps its children
    in its own directory, any other foo.rs in foo/. A file declared without
    `#[path]` yields both places the module may live."""
    here = posixpath.dirname(parent)
    own = here if owns_dir else parent[: -len(".rs")]
    for decl in decls:
        if decl.inline:
            continue
        inline = own
        for outer in decl.within:
            inline = posixpath.join(inline, outer.path or outer.name)
        # Only a declaration the file balances, outside any function body,
        # is trusted as a test mount.
        in_tests = decl.test and balanced and not decl.in_block
        if decl.path:
            # Outside inline modules `#[path]` is relative to the file's own
            # directory, inside them to the inline modules' directory.
            base = inline if decl.within else here
            yield posixpath.normpath(posixpath.join(base, decl.path)), True, in_tests, decl
        elif not decl.in_block:
            for path in (f"{decl.name}.rs", f"{decl.name}/mod.rs"):
                yield posixpath.join(inline, path), False, in_tests, decl


class Tree:
    """The files of one revision, each read and parsed at most once."""

    def __init__(self, rev):
        self.rev = rev
        self.files = set(git("ls-tree", "-r", "--name-only", rev).split("\n"))
        self.parsed, self.loaded, self.pathed, self.roots = {}, {}, None, None
        self.verdicts, self.texts = {}, {}
        self.dirs = {}
        for f in self.files:
            self.dirs.setdefault(posixpath.dirname(f), []).append(f)

    def parse(self, path):
        """(declarations, balanced, test lines) of `path`."""
        if path not in self.parsed:
            decls, balanced = declarations(self.text(path))
            self.parsed[path] = (decls, balanced, regions(decls, balanced))
        return self.parsed[path]

    def text(self, path):
        if path not in self.texts:
            self.texts[path] = git("show", f"{self.rev}:{path}")
        return self.texts[path]

    def is_root(self, path):
        """Whether Cargo builds `path` as a target root, by convention or by
        a `path` in a [lib], [[bin]], [[bench]] or [[example]] table, or
        a [package] `build`."""
        if self.roots is None:
            self.roots = set()
            for manifest in (f for f in self.files if posixpath.basename(f) == "Cargo.toml"):
                package = posixpath.dirname(manifest)
                self.roots.add(package)
                try:
                    table = tomllib.loads(git("show", f"{self.rev}:{manifest}"))
                except tomllib.TOMLDecodeError:
                    continue
                build = table.get("package", {}).get("build")
                targets = [table.get("lib", {})] + ([{"path": build}] if isinstance(build, str) else [])
                for kind in ("bin", "bench", "example"):
                    targets += table.get(kind, [])
                for target in targets:
                    if "path" in target:
                        self.roots.add(posixpath.normpath(posixpath.join(package, target["path"])))
        if path in self.roots:
            return True
        for package in (r for r in self.roots if not r.endswith(".rs")):
            prefix = f"{package}/" if package else ""
            if path.startswith(prefix) and ROOT.match(path[len(prefix):]):
                return True
        return False

    def path_parents(self, path):
        """The files with a `#[path]` attribute whose value ends in the file
        name of `path`, or whose value the line does not show: only those
        can load it through `#[path]`. Matching names, not places, keeps a
        large file with many `#[path]` modules unparsed for any other."""
        if self.pathed is None:
            found = subprocess.run(
                ["git", "grep", "-E", "-e", r"#\[[[:space:]]*path\b",
                 # Any `path = "..."` line, so a split attribute is seen too.
                 "-e", r'path[[:space:]]*=[[:space:]]*"', self.rev, "--", "*.rs"],
                capture_output=True, text=True,
            )
            if found.returncode not in (0, 1):
                raise subprocess.CalledProcessError(found.returncode, found.args)
            self.pathed = {}
            for line in found.stdout.split("\n"):
                parent, _, attr = line[len(self.rev) + 1:].partition(":")
                value = re.search(r'path\s*=\s*"([^"]*)"', attr)
                name = posixpath.basename(value.group(1)) if value else None
                if parent:
                    self.pathed.setdefault(name, set()).add(parent)
        return self.pathed.get(posixpath.basename(path), set()) | self.pathed.get(None, set())

    def path_loaded_in(self, directory):
        """The files in `directory` that some `#[path]` may load. Such a file
        keeps its children beside it, whatever its name."""
        self.path_parents("")
        names = self.pathed
        return {
            f for f in self.dirs.get(directory, ())
            if f.endswith(".rs") and (posixpath.basename(f) in names or None in names)
        }


def loads(tree, path):
    """Every way the compiler loads the file `path`, as (owns_dir, own_test,
    where): one for a crate root, one per declaration that loads it, `where`
    being that declaration's (parent, first line, last line) and `own_test`
    whether the declaration itself is a test mount."""
    if path in tree.loaded:
        return tree.loaded[path]
    # A module cycle cannot compile; inside one, no further loads are seen.
    tree.loaded[path] = []
    ways = [(True, False, None)] if tree.is_root(path) else []
    candidates = set(tree.path_parents(path))
    up = posixpath.dirname(path)
    while True:
        # A file can declare a module several directories down through
        # inline modules, so every ancestor's module files are candidates.
        if up:
            candidates.add(f"{up}.rs")
        candidates |= tree.path_loaded_in(up)
        candidates |= {f for f in tree.dirs.get(up, ()) if f.endswith(".rs") and tree.is_root(f)}
        candidates.update(f"{up}/{root}" if up else root for root in ("lib.rs", "main.rs", "mod.rs"))
        if not up:
            break
        up = posixpath.dirname(up)
    for parent in sorted(c for c in candidates if c in tree.files and c != path):
        decls, balanced, _ = tree.parse(parent)
        found = {
            owns_dir: [m for m in mounts(parent, decls, balanced, owns_dir) if m[0] == path]
            for owns_dir in (True, False)
        }
        if not any(found.values()):
            continue  # Asked how the parent is loaded only when it can load this file.
        for owns_dir, _, _ in loads(tree, parent):
            for _, via_path, in_tests, decl in found[owns_dir]:
                owns = via_path or posixpath.basename(path) == "mod.rs"
                where = (parent, decl.first, decl.last)
                ways.append((owns, in_tests, where))
    if category(path) == "tests":
        # A test file by path is tests however it is loaded; one no
        # declaration loads (an integration test root) still loads children.
        ways = ways or [(True, True, None), (False, True, None)]
    tree.loaded[path] = ways
    return ways


def mounted_in_tests(tree, path):
    """Whether the compiler builds the file `path` only in tests: something
    loads it, every load is under `#[cfg(test)]` or from a test file, and
    nothing else in the revision names it."""
    if path not in tree.verdicts:
        # While a verdict is open, a file it meets again counts as
        # production: a cycle of mentions ends on the safe side.
        tree.verdicts[path] = False
        ways = loads(tree, path)
        tree.verdicts[path] = (
            bool(ways)
            and all(test_way(tree, own_test, where) for _, own_test, where in ways)
            and not stray_mentions(tree, path, {w for _, _, w in ways if w})
        )
    return tree.verdicts[path]


def test_way(tree, own_test, where):
    """Whether one way of loading a file is a test-only one: its declaration
    is a test mount, or its parent is tests by path or by its own full
    verdict, the net included. A parent's loads alone are not enough: a
    production use only the net sees would still hand "tests" down."""
    if own_test:
        return True
    if where is None:
        return False  # a crate root
    parent = where[0]
    return category(parent) == "tests" or mounted_in_tests(tree, parent)


def stray_mentions(tree, path, spans):
    """The mentions in the revision that may load `path` other than the test
    mounts in `spans`. The parent search knows Rust's module rules, not
    every way a file reaches a build (`include!`, a manifest path, forms it
    does not read), so a test verdict also needs every mention to be a
    known test mount. Mentions are read from code tokens, never comments:
    a `mod` of the file's module name in its own or an ancestor directory,
    or a string literal (in a .rs file or a Cargo.toml) that can name it.
    A false mention leaves a test file in the production budget, never the
    reverse."""
    name = posixpath.basename(path)
    module = posixpath.basename(posixpath.dirname(path)) if name == "mod.rs" else name[:-3]
    ancestors = [posixpath.dirname(path)]
    while ancestors[-1]:
        ancestors.append(posixpath.dirname(ancestors[-1]))
    # Fixed strings only: nothing from a path becomes a pattern.
    files = grep_files(tree, ["-F", "-e", name], ["*.rs", "*Cargo.toml"])
    if is_identifier(module):
        here = [f":(glob){d}/*.rs" if d else ":(glob)*.rs" for d in ancestors]
        files |= grep_files(tree, ["-F", "-w", "-e", module], here)
    stray = []
    for file in sorted(files - {path}):
        if category(file) == "tests":
            continue
        if file.endswith("Cargo.toml"):
            try:
                values = strings_in(tomllib.loads(git("show", f"{tree.rev}:{file}")))
            except tomllib.TOMLDecodeError:
                values = [path]  # unreadable: assume it names the file
            if any(names(v, path, posixpath.dirname(file), ancestors) for v in values):
                stray.append(file)
            continue
        decls, _, tests = tree.parse(file)
        lines = [
            d.first for d in decls
            if not d.inline and d.name == module and posixpath.dirname(file) in ancestors
            and may_load(tree, file, d, path)
        ] + [
            line for token, line in tokens(tree.text(file))
            if token.startswith('"') and names(token[1:], path, posixpath.dirname(file), ancestors)
        ]
        for line in lines:
            if any(f == file and first <= line <= last for f, first, last in spans):
                continue
            if line in tests or mounted_in_tests(tree, file):
                continue
            stray.append(f"{file}:{line}")
    return stray


def may_load(tree, file, decl, path):
    """Whether the declaration `decl` of `file` can load `path`, under any
    way `file` is loaded (both, when none is known). One `mounts` does not
    resolve, such as a `mod` inside a function body, may load anything."""
    owns = {owns_dir for owns_dir, _, _ in loads(tree, file)} or {True, False}
    balanced = tree.parse(file)[1]
    resolved = [m[0] for o in owns for m in mounts(file, [decl], balanced, o)]
    return not resolved or path in resolved


def names(value, path, here, ancestors):
    """Whether a string written in a file of directory `here` can name the
    file `path`: its last components are the path's, and a relative value
    without `..` stays below `here`, which must then hold the path."""
    if not isinstance(value, str) or posixpath.basename(value) != posixpath.basename(path):
        return False
    parts = posixpath.normpath(value).split("/")
    climbs = value.startswith("/") or ".." in parts
    while parts and parts[0] in ("", ".", ".."):
        parts.pop(0)
    if not parts or path.split("/")[-len(parts):] != parts:
        return False
    return climbs or here in ancestors


def strings_in(value):
    """Every string inside a parsed TOML value."""
    if isinstance(value, dict):
        value = list(value.values())
    if isinstance(value, list):
        return [s for v in value for s in strings_in(v)]
    return [value] if isinstance(value, str) else []


def grep_files(tree, pattern, pathspecs):
    """The files of the revision that `git grep -l <pattern>` finds."""
    found = subprocess.run(
        ["git", "grep", "-l", *pattern, tree.rev, "--", *pathspecs],
        capture_output=True, text=True,
    )
    if found.returncode not in (0, 1):
        raise subprocess.CalledProcessError(found.returncode, found.args, found.stderr)
    return {line[len(tree.rev) + 1:] for line in found.stdout.split("\n") if line}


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
