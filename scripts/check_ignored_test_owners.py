#!/usr/bin/env python3
"""Refuse an `#[ignore]` test with no owner, from source, before anything is compiled (DEC-3622.2).

ignored_test_inventory.py decides who runs each ignored test from the list the
compiled test binaries give, so it answers late. This reads the same list from
the sources and applies the same two answers to it: a case needs an exact entry
in ignored-test-owners.json or a rule in ignored-test-rules.json, and a case the
Windows build lists too needs the entry, unless its rule's owner runs there. Then
it runs the inventory's own validation, all of it that needs no compiled list.

It walks every test target of the workspace by rustc's module rules, and then
counts: every `#[ignore]` written in a source file must have been met on the walk,
so a shape the reader does not know is an error and never a test it leaves out.
A test a macro makes is not written in the source. `on_both_servers!`, which most of
those come from, is read here; the others are left to the inventory, which stays
the authority. So is an entry whose test is gone.
"""

import json
from pathlib import Path
import re
import subprocess
import sys

import ignored_test_inventory as inventory

# A module file with none of these holds no ignored test and leads to no other file.
# Many are such, and reading a file's tokens takes far longer than this search. What
# it lets through is only read in full.
IGNORE = r"\bignore\b"
RELEVANT = re.compile(IGNORE + r"|\bon_both_servers\b|\binclude\s*[!/]|\bmod\b[^;{]*;")


def groups(tokens, start, end):
    """(index, end) of the bracketed groups directly in tokens[start:end]."""
    i = start
    while i < end:
        if tokens[i] in inventory.GROUPS:
            close = inventory.skip_balanced(tokens, i)
            yield i, close
            i = close
        else:
            i += 1


def invocations(tokens, start, end):
    """(name, open, close) of each `on_both_servers!` and `include!` directly in tokens[start:end]."""
    names = {"on_both_servers", "include"}
    if names.isdisjoint(tokens[start:end]):
        return
    for opened, close in groups(tokens, start, end):
        if tokens[opened - 1] == "!" and tokens[opened - 2] in names:
            yield tokens[opened - 2], opened, close


def table_rows(tokens, opened, close):
    """The two tests of each row of `on_both_servers! { name => body, .. }`; an arm inside a body is no row."""
    inside = {i for body in groups(tokens, opened + 1, close - 1) for i in range(*body)}
    for i in range(opened + 1, close - 3):
        if i not in inside and tokens[i + 1:i + 3] == ["=", ">"]:
            yield from (f"{tokens[i]}::pg16", f"{tokens[i]}::pg18")


def written(tokens):
    """How many attributes of a file name `ignore`, outside the macros it defines."""
    count = i = 0
    while i < len(tokens):
        if tokens[i:i + 2] == ["macro_rules", "!"]:
            i = inventory.skip_balanced(tokens, i + 3)
        elif tokens[i] == "#" and "[" in (following := tokens[i + 1:i + 3]) and following[0] in ("[", "!"):
            close = inventory.skip_balanced(tokens, i + 1 + following.index("["))
            count += "ignore" in tokens[i:close]
            i = close
        else:
            i += 1
    return count


def module_paths(attributes):
    """Every file a `mod` may name, on any platform: its default place, and each `path = ".."`."""
    paths = [attribute[i + 2][1] for attribute in attributes for i, token in enumerate(attribute[:-2])
             if token == "path" and attribute[i + 1] == "=" and isinstance(attribute[i + 2], tuple)]
    unconditional = any(attribute[:1] == ["path"] for attribute in attributes)
    return paths if unconditional else [None, *paths]


class Walk:
    """The ignored tests of one target, and how many attributes made them, by file."""

    def __init__(self, modules, root):
        self.modules, self.met = modules, {}
        self.crate = next((above for above in root.parents if (above / "Cargo.toml").is_file()), root.parent)

    def included(self, path, tokens):
        """The file of `include!("..")` or `include!(concat!(env!("CARGO_MANIFEST_DIR"), ".."))`."""
        parts = [token[1] for token in tokens if isinstance(token, tuple)]
        if parts[:1] == ["CARGO_MANIFEST_DIR"]:
            return Path(str(self.crate) + "".join(parts[1:]))
        return path.parent / "".join(parts)

    def file(self, path, state, prefix=""):
        _, items, tokens = self.modules.file_module(path)
        self.met[path] = 0
        yield from self.module(path, state, tokens, items, (0, len(tokens)), prefix)

    def module(self, path, state, tokens, items, span, prefix):
        for macro, opened, close in invocations(tokens, *span):
            if macro == "on_both_servers":
                yield from (prefix + row for row in table_rows(tokens, opened, close))
                continue
            file = self.included(path, tokens[opened:close])
            if file.is_file() and RELEVANT.search(file.read_text(encoding="utf-8")):
                yield from self.file(file, (file.parent, None), prefix)
        for kind, name, attributes, body in items:
            if kind == "fn":
                ignored = sum("ignore" in attribute for attribute in attributes)
                self.met[path] += ignored
                if ignored:
                    yield prefix + name
                continue
            inner = inventory.rust_items(tokens, *body)[1] if body is not None else None
            for index, given in enumerate(module_paths(attributes)):
                if body is not None:
                    met = self.met[path]
                    yield from self.module(path, inventory.inline_state(state, name, given), tokens, inner, body,
                                           f"{prefix}{name}::")
                    self.met[path] = met if index else self.met[path]   # the same attributes, met again
                    continue
                located = self.modules.child_file(state, given, name)
                if located and RELEVANT.search(located[0].read_text(encoding="utf-8")):
                    yield from self.file(*located, f"{prefix}{name}::")


def source_cases(modules, targets, files):
    """{(package, kind, target, test name): root source file} of every ignored test in the sources."""
    found, met = {}, {}
    for key, root in targets.items():
        walk = Walk(modules, root)
        for name in walk.file(root, (root.parent, None)):
            found[(*key, name)] = root
        met.update(walk.met)
    met = {path.resolve(): count for path, count in met.items()}
    for path in files:
        if re.search(IGNORE, path.read_text(encoding="utf-8")):
            count = written(modules.read(path))
            inventory.require(met.get(path.resolve(), 0) == count,
                              f"{path} has {count} `#[ignore]`, and the walk of the modules met "
                              f"{met.get(path.resolve(), 0)}: this reader does not know how one of them is written")
    return found


def owned_by_rule(cases, registry, rules):
    """{case: owner} of the cases with a rule and no exact entry."""
    owners, exact = registry["owners"], inventory.exact_entries(registry)
    # No platform: whether a rule still matches anything is the inventory's to say.
    assigned = inventory.rule_assignments(owners, rules, {*exact, *cases}, None)
    for case in sorted(assigned.keys() & exact.keys()):
        rule, entry = assigned[case], exact[case]["owner"]
        # Owners of two platforms can both be right, which takes the compiled list to say.
        inventory.require(rule == entry or owners[rule]["platform"] != owners[entry]["platform"],
                          f"rule and legacy owners disagree for {case}: {rule} != {entry}")
    return {case: owner for case, owner in assigned.items() if case not in exact}


def unowned(modules, cases, registry, rules):
    by_rule = owned_by_rule(cases, registry, rules)
    missing = []
    for case in sorted(set(cases) - inventory.exact_entries(registry).keys()):
        owner = by_rule.get(case)
        if owner is None or (registry["owners"][owner]["platform"] != "win32"
                             and modules.still_ignored_on_windows(cases[case], case[3])):
            missing.append(case)
    return missing


def validate(root, cases, registry, rules):
    """The inventory's own validation, with the cases from the sources and without a compiled list."""
    groups = [inventory.rule_group(registry["owners"], case, owner)
              for case, owner in owned_by_rule(cases, registry, rules).items()]
    inventory.validate(root, {**registry, "groups": registry["groups"] + groups}, {}, None, rules)


def test_targets(root):
    """Every target `cargo test --all-targets` builds, as the inventory does: examples too, which
    Cargo's own `test` flag leaves out, and no build script."""
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version=1"], cwd=root, text=True, encoding="utf-8"))
    return {(package["name"], target["kind"][0], target["name"]): Path(target["src_path"])
            for package in metadata["packages"] for target in package["targets"]
            if target["kind"] != ["custom-build"]}


def main():
    root = Path(__file__).resolve().parents[1]
    try:
        registry, rules = (json.loads((root / "scripts" / name).read_text(encoding="utf-8"))
                           for name in ("ignored-test-owners.json", "ignored-test-rules.json"))
        modules = inventory.RustModules()
        files = [root / name for name in subprocess.check_output(
            ["git", "ls-files", "-z", "crates/*.rs"], cwd=root, text=True, encoding="utf-8").split("\0") if name]
        cases = source_cases(modules, test_targets(root), files)
        inventory.require(cases, "found no ignored test in the sources")
        missing = unowned(modules, cases, registry, rules)
        if not missing:
            validate(root, cases, registry, rules)
    except (inventory.InventoryError, OSError, subprocess.SubprocessError, ValueError) as error:
        raise SystemExit(f"cannot check the owners of ignored tests: {error}") from error
    for case in missing:
        print(f"no owner for the ignored test {case[3]} of {case[:3]}", file=sys.stderr)
    if missing:
        raise SystemExit("Add an exact entry to scripts/ignored-test-owners.json, or keep the test out of the Windows\n"
                         "build with #[cfg(unix)] where a rule already covers it (docs/TEST-EXECUTION.md).")
    print(f"{len(cases)} ignored tests in the sources have an owner.")


if __name__ == "__main__":
    main()
