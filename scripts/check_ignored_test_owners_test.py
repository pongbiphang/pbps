#!/usr/bin/env python3
"""Tests for scripts/check_ignored_test_owners.py. Run: python3 scripts/check_ignored_test_owners_test.py"""

import json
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
        root = Path(directory.name)
        return check.source_cases(self.modules, {KEY: root / "live.rs"}, sorted(root.rglob("*.rs")))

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

    def test_a_table_is_read_in_any_brackets(self):
        for table in ("on_both_servers!(a => f);", "on_both_servers![a => f];", "crate::on_both_servers! { a => f }"):
            with self.subTest(table=table):
                self.assertEqual(self.names(live=table), {"a::pg16", "a::pg18"})

    def test_a_macro_named_by_its_path_does_not_hide_what_follows(self):
        found = self.names(live="tokio::task_local! { static A: u8; }\n#[test] #[ignore] fn after() {}\n")
        self.assertEqual(found, {"after"})

    def test_a_raw_identifier_names_its_file_without_the_prefix_and_its_tests_with_it(self):
        found = self.names(live="mod r#type;\nmod r#mod { mod inner; }\n", type="#[test] #[ignore] fn t() {}\n",
                           mod__inner="#[test] #[ignore] fn r#fn() {}\n")
        self.assertEqual(found, {"r#type::t", "r#mod::inner::r#fn"})

    def test_every_spelling_of_the_attribute_and_of_a_name_is_one(self):
        found = self.names(live="mod a;\nmod c;\n#[test] fn inner() { #![ignore] }\n",
                           a="#[test] #[ignore /* why */] fn comment() {}\n#[test] #[r#ignore] fn r#raw() {}\n",
                           c="mod /* why */ b /* here */ ;\n",
                           c__b="#[test] #[ignore // why\n = \"x\"] fn line() {}\n")
        self.assertEqual(found, {"inner", "a::comment", "a::raw", "c::b::line"})

    def test_a_module_is_read_from_its_file_on_every_platform(self):
        leaf = "#[test] #[ignore] fn {}() {{}}\n"
        found = self.names(live='#[cfg_attr(unix, path = "linux.rs")] mod m;\n'
                                '#[cfg_attr(windows, path = "w")] mod n { #[test] #[ignore] fn once() {} mod o; }\n',
                           linux=leaf.format("unix"), m=leaf.format("default"),
                           w__o=leaf.format("moved"), n__o=leaf.format("kept"))
        self.assertEqual(found, {"m::unix", "m::default", "n::once", "n::o::moved", "n::o::kept"})

    def test_an_included_file_is_part_of_the_module(self):
        found = self.names(live='mod m { include!("support/shared.rs"); }\n'
                                'include!(concat!(env!("CARGO_MANIFEST_DIR"), "/support/more.rs"));\n',
                           support__shared='include!("once_more.rs");\n',
                           support__once_more="#[test] #[ignore] fn shared() {}\n",
                           support__more="mod below;\n", support__below="#[test] #[ignore] fn leaf() {}\n")
        self.assertEqual(found, {"m::shared", "below::leaf"})

    def test_an_ignored_test_the_walk_does_not_meet_is_an_error(self):
        for files in ({"live": "", "orphan": "#[test] #[ignore] fn t() {}\n"},
                      {"live": "proptest! { #[test] #[ignore] fn t() {} }\n"},
                      {"live": "#[test] #[ignore] fn t() {}\nmacro! { #[ignore] fn u() {} }\n"}):
            with self.subTest(files=files), self.assertRaisesRegex(inventory.InventoryError, "does not know how"):
                self.read(**files)
        self.assertEqual(self.names(live="macro_rules! m { () => { #[test] #[ignore] fn t() {} } }\n"), set(),
                         "a macro's own definition is no test")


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

    def test_an_entry_of_an_owner_that_does_not_exist_is_an_error(self):
        cases = self.read(live=self.LIVE)
        entries = registry("plain", "m::same", "n::same")
        entries["groups"][0]["owner"] = "gp"
        with self.assertRaisesRegex(inventory.InventoryError, "unknown owner: gp"):
            check.unowned(self.modules, cases, entries, rules())

    def test_a_name_is_read_to_its_end_and_as_rustc_prints_it(self):
        # What rustc printed for each on the left, measured.
        printed = {"probe": "probe", "probe\u0301": "prob\u00e9", "\u2118x": "\u2118x", "a\u00b7b": "a\u00b7b",
                   "\u540d\u524d": "\u540d\u524d", "a\u0085": "a", "b\u200e": "b"}
        live = "".join(f"#[test] #[ignore]\u2028fn {name}() {{}}\n" for name in printed)
        self.assertEqual(self.unowned(["probe"], {}, live=live), sorted(set(printed.values()) - {"probe"}))
        self.assertEqual(self.unowned(list(printed.values()), {}, live=live), [])

    def test_a_rule_and_an_entry_that_name_two_owners_of_one_platform_are_an_error(self):
        cases = self.read(live=self.LIVE)
        entries = registry("plain", "m::same", "n::same")
        for owner, platform in (("mssql", "linux"), ("localdb", "win32")):
            entries["owners"][owner] = dict(entries["owners"]["pg"], platform=platform)
        entries["groups"][0]["owner"] = "localdb"
        check.unowned(self.modules, cases, entries, rules(m="pg"))   # the compiled list says which holds
        entries["groups"][0]["owner"] = "mssql"
        with self.assertRaisesRegex(inventory.InventoryError, "owners disagree for .*m::same"):
            check.unowned(self.modules, cases, entries, rules(m="pg"))

    def test_a_rule_that_matches_nothing_here_is_left_to_the_inventory(self):
        self.assertEqual(self.unowned(["plain", "m::same", "n::same"], {"gone": "pg"}, live=self.LIVE), [])


class Validation(unittest.TestCase):
    def test_a_case_of_a_rule_is_held_to_every_rule_that_needs_no_compiled_list(self):
        root = Path(check.__file__).resolve().parents[1]
        entries, by_rule = (json.loads((root / "scripts" / name).read_text(encoding="utf-8"))
                            for name in ("ignored-test-owners.json", "ignored-test-rules.json"))
        case = ("pbps-cli", "test", "flow_pg", "a_new_module::a_case")
        for owner, refusal in (("pg", None), ("quick", "ordinary runner skips"), ("mssql", "CI no longer executes")):
            with self.subTest(owner=owner):
                rule = {"target": list(case[:3]), "prefix": "a_new_module::", "owner": owner}
                given = {"version": 1, "rules": [r for r in by_rule["rules"] if r["target"] != rule["target"]] + [rule]}
                if refusal is None:
                    check.validate(root, {case: None}, entries, given)
                    continue
                with self.assertRaisesRegex(inventory.InventoryError, refusal):
                    check.validate(root, {case: None}, entries, given)


class Targets(unittest.TestCase):
    def test_every_target_the_inventory_compiles_is_walked(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("src/lib.rs", "src/main.rs", "tests/t.rs", "examples/e.rs", "benches/b.rs", "build.rs"):
                (root / name).parent.mkdir(exist_ok=True)
                (root / name).write_text("fn main() {}\n", encoding="utf-8")
            (root / "Cargo.toml").write_text('[package]\nname = "krate"\nversion = "0.1.0"\nedition = "2024"\n'
                                             "[workspace]\n", encoding="utf-8")
            self.assertEqual({key[1:] for key in check.test_targets(root)},
                             {("lib", "krate"), ("bin", "krate"), ("test", "t"), ("example", "e"), ("bench", "b")})


if __name__ == "__main__":
    unittest.main()
