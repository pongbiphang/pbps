#!/usr/bin/env python3
"""Tests for scripts/check_ignored_test_owners.py. Run: python3 scripts/check_ignored_test_owners_test.py"""

from pathlib import Path
import tempfile
import unittest

import check_ignored_test_owners as check
import ignored_test_inventory as inventory

KEY = ("krate", "test", "live")
OWNERS = {"pg": {"platform": "linux"}, "pgwin": {"platform": "win32"}}


def registry(*names):
    return {"owners": OWNERS, "groups": [{"target": list(KEY), "owner": "pg", "cases": list(names)}] if names else []}


def rules(**prefixes):
    return {"version": 1, "rules": [{"target": list(KEY), "prefix": f"{prefix}::", "owner": owner}
                                    for prefix, owner in prefixes.items()]}


class Fixture(unittest.TestCase):
    def read(self, **files):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        for name, text in files.items():
            path = Path(directory.name, name.replace("__", "/") + ".rs")
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        self.modules = inventory.RustModules()
        return check.source_cases(self.modules, {KEY: Path(directory.name, "live.rs")})

    def names(self, **files):
        return {case[3] for case in self.read(**files)}

    def unowned(self, exact, by_rule, **files):
        cases = self.read(**files)
        return [case[3] for case in check.unowned(self.modules, cases, registry(*exact), rules(**by_rule))]


class Sources(Fixture):
    def test_ignored_tests_are_found_in_every_kind_of_module(self):
        found = self.names(
            live='#[path = "support/far.rs"] mod far;\nmod near;\nmod empty;\n'
                 '#[test] #[ignore = "live"] fn top() {}\n'
                 'mod inline { #[tokio::test] #[cfg_attr(windows, ignore)] pub(crate) async fn inner() {} }\n',
            support__far="mod deeper;\n",
            support__deeper="#[ignore]\n#[test]\nfn leaf() {}\n",
            near="#[test]\n#[ignore]\nfn beside() {}\n",
            empty="fn nothing() {}\n")
        self.assertEqual(found, {"top", "inline::inner", "far::deeper::leaf", "near::beside"})

    def test_what_only_looks_like_an_ignored_test_is_not_one(self):
        found = self.names(live='// #[ignore]\n#[test] fn a() {}\nfn b() { let ignore = "#[ignore] fn c() {}"; }\n'
                                "#[allow(dead_code)] fn d() { match b { ignore => 1 } }\n")
        self.assertEqual(found, set())

    def test_a_table_row_is_two_tests_and_an_arm_in_its_body_is_none(self):
        found = self.names(live="mod both { on_both_servers! {\n a => |pg| f(pg),\n"
                                " b => |pg| match pg { arm => 1, other => 2 },\n} }\n"
                                "fn after() { match x { late => 1 } }\n")
        self.assertEqual(found, {"both::a::pg16", "both::a::pg18", "both::b::pg16", "both::b::pg18"})

    def test_a_module_whose_file_cannot_be_told_is_an_error(self):
        with self.assertRaises(inventory.InventoryError):
            self.names(live='#[cfg_attr(feature = "x", path = "a.rs")] mod m;\n')


class Owners(Fixture):
    LIVE = "#[test] #[ignore] fn plain() {}\nmod m { #[test] #[ignore] fn same() {} }\n" \
           "mod n { #[test] #[ignore] fn same() {} }\n"

    def test_a_test_with_no_entry_and_no_rule_is_unowned(self):
        self.assertEqual(self.unowned(["plain", "m::same", "n::same"], {}, live=self.LIVE), [])
        self.assertEqual(self.unowned(["m::same", "n::same"], {}, live=self.LIVE), ["plain"])

    def test_an_entry_of_the_same_function_elsewhere_does_not_count(self):
        self.assertEqual(self.unowned(["plain", "m::same"], {}, live=self.LIVE), ["n::same"])

    def test_each_server_of_a_table_row_needs_its_entry(self):
        self.assertEqual(self.unowned(["a::pg16"], {}, live="on_both_servers! { a => f }\n"), ["a::pg18"])

    def test_a_rule_is_enough_only_where_the_windows_build_agrees(self):
        for attribute, owner, unowned in (("", "pg", ["m::t"]), ("#[cfg(unix)]", "pg", []), ("", "pgwin", []),
                                          ("#[cfg(windows)]", "pg", ["m::t"])):
            with self.subTest(attribute=attribute, owner=owner):
                live = f"{attribute} mod m {{ #[test] #[ignore] fn t() {{}} }}\n"
                self.assertEqual(self.unowned([], {"m": owner}, live=live), unowned)
        self.assertEqual(self.unowned(["m::t"], {"m": "pg"}, live="mod m { #[test] #[ignore] fn t() {} }"), [])

    def test_a_rule_that_matches_nothing_here_is_left_to_the_inventory(self):
        self.assertEqual(self.unowned(["plain", "m::same", "n::same"], {"gone": "pg"}, live=self.LIVE), [])


if __name__ == "__main__":
    unittest.main()
