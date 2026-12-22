#!/usr/bin/env python3
"""Refuse an `#[ignore]` test with no owner, from source, before anything is compiled (DEC-3622.2).

ignored_test_inventory.py decides who runs each ignored test from the list the
compiled test binaries give, so it answers late. This reads the same list from
the sources and applies the same two answers to it: a case needs an exact entry
in ignored-test-owners.json or a rule in ignored-test-rules.json, and a case the
Windows build lists too needs the entry, unless its rule's owner runs there.

It walks every test target of the workspace by rustc's module rules. A test made
by a macro is not in the source; `on_both_servers!`, which most of those come
from, is read here, and the others are left to the inventory, which stays the
authority. So is an entry whose test is gone.
"""

import json
from pathlib import Path
import re
import subprocess
import sys

import ignored_test_inventory as inventory

# A module file with none of these holds no ignored test and leads to no other file.
# Many are such, and reading a file's tokens takes far longer than this search.
RELEVANT = re.compile(r"\bignore\s*[\]=,)]|\bon_both_servers\b|\bmod\s+(?:r#)?\w+\s*;")


def table_rows(tokens, start, end):
    """The tests of the `on_both_servers! { name => body, .. }` tables directly in tokens[start:end]."""
    i = start if "on_both_servers" in tokens[start:end] else end
    while i < end:
        if tokens[i:i + 3] == ["on_both_servers", "!", "{"]:
            close = inventory.skip_balanced(tokens, i + 2)
            j = i + 3
            while j < close - 1:
                if tokens[j + 1:j + 3] == ["=", ">"]:
                    yield from (f"{tokens[j]}::pg16", f"{tokens[j]}::pg18")
                j = inventory.skip_balanced(tokens, j) if tokens[j] in ("(", "[", "{") else j + 1
            i = close
        else:
            i = inventory.skip_balanced(tokens, i) if tokens[i] in ("(", "[", "{") else i + 1


def module_cases(modules, state, tokens, items, span, prefix=""):
    """The names of the ignored tests of one module and the modules below it."""
    yield from (prefix + row for row in table_rows(tokens, *span))
    for kind, name, attributes, body in items:
        if kind == "fn":
            if any("ignore" in attribute for attribute in attributes):
                yield prefix + name
            continue
        path = inventory.attribute_facts(attributes)[2]
        inventory.require(path is not inventory.UNDECIDED, f"cannot tell which file `mod {name}` is")
        if body is not None:
            inner = inventory.rust_items(tokens, *body)[1]
            yield from module_cases(modules, inventory.inline_state(state, name, path), tokens, inner, body,
                                    f"{prefix}{name}::")
            continue
        located = modules.child_file(state, path, name)
        if located and RELEVANT.search(located[0].read_text(encoding="utf-8")):
            _, inner, own = modules.file_module(located[0])
            yield from module_cases(modules, located[1], own, inner, (0, len(own)), f"{prefix}{name}::")


def source_cases(modules, targets):
    """{(package, kind, target, test name): root source file} of every ignored test found."""
    found = {}
    for key, root in targets.items():
        _, items, tokens = modules.file_module(root)
        for name in module_cases(modules, (root.parent, None), tokens, items, (0, len(tokens))):
            found[(*key, name)] = root
    return found


def unowned(modules, cases, registry, rules):
    owners = registry["owners"]
    exact = {(*group["target"], name) for group in registry["groups"] for name in group["cases"]}
    # No platform: whether a rule still matches anything is the inventory's to say.
    assigned = inventory.rule_assignments(owners, rules, exact | set(cases), None)
    missing = []
    for case in sorted(set(cases) - exact):
        owner = assigned.get(case)
        if owner is None or (owners[owner]["platform"] != "win32"
                             and modules.still_ignored_on_windows(cases[case], case[3])):
            missing.append(case)
    return missing


def test_targets(root):
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version=1"], cwd=root, text=True, encoding="utf-8"))
    return {(package["name"], target["kind"][0], target["name"]): Path(target["src_path"])
            for package in metadata["packages"] for target in package["targets"] if target["test"]}


def main():
    root = Path(__file__).resolve().parents[1]
    try:
        registry, rules = (json.loads((root / "scripts" / name).read_text(encoding="utf-8"))
                           for name in ("ignored-test-owners.json", "ignored-test-rules.json"))
        modules = inventory.RustModules()
        cases = source_cases(modules, test_targets(root))
        inventory.require(cases, "found no ignored test in the sources")
        missing = unowned(modules, cases, registry, rules)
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
