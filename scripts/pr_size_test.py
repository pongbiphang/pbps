#!/usr/bin/env python3
"""Tests for scripts/pr-size.py. Run: python3 scripts/pr_size_test.py"""

import contextlib
import importlib.util
import os
import subprocess
import tempfile
import unicodedata
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "pr_size", Path(__file__).with_name("pr-size.py")
)
ps = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ps)

SOURCE = """\
pub fn shown() -> u8 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_is_one() {
        assert_eq!(shown(), 1);
    }
}
"""


ENV = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
           GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")


@contextlib.contextmanager
def repository(*commits):
    """A repository with one commit per mapping of path to text (None
    deletes), the working directory inside it while the block runs."""
    with tempfile.TemporaryDirectory() as repo:
        def run(*args):
            subprocess.run(args, cwd=repo, check=True, env=ENV,
                           capture_output=True)

        run("git", "init", "-q", "-b", "master")
        for number, files in enumerate(commits):
            for path, text in files.items():
                if text is None:
                    Path(repo, path).unlink()
                else:
                    Path(repo, path).parent.mkdir(parents=True, exist_ok=True)
                    Path(repo, path).write_text(text)
            run("git", "add", "-A")
            run("git", "commit", "-q", "-m", f"c{number}")
            run("git", "tag", f"c{number}")
        cwd = os.getcwd()
        os.chdir(repo)
        try:
            yield
        finally:
            os.chdir(cwd)


class Category(unittest.TestCase):
    def test_docs_and_markdown_count_toward_neither_budget(self):
        self.assertEqual(ps.category("docs/decisions/cli.md"), "docs")
        self.assertEqual(ps.category("AGENTS.md"), "docs")

    def test_fixtures_golden_data_and_script_tests_count_as_tests(self):
        for path in (
            "crates/pbps-cli/tests/flow.rs",
            "crates/pbps-pg/tests/fixtures/one.yaml",
            "crates/pbps-diff/src/order/tests.rs",
            "crates/pbps-diff/src/order_tests.rs",
            "crates/pbps-diff/src/scenes.golden",
            "scripts/pr_size_test.py",
        ):
            self.assertEqual(ps.category(path), "tests", path)

    def test_scripts_and_workflows_are_production(self):
        self.assertEqual(ps.category("scripts/pr-size.py"), "production")
        self.assertEqual(ps.category(".github/workflows/ci.yml"), "production")

    def test_a_name_merely_containing_test_is_not_a_test_file(self):
        self.assertEqual(ps.category("crates/pbps-cli/src/attest.rs"), "rust")
        self.assertEqual(ps.category("scripts/contest.py"), "production")


class TestLines(unittest.TestCase):
    def test_an_inline_cfg_test_module_counts_as_tests(self):
        self.assertEqual(ps.test_lines(SOURCE), set(range(5, 14)))

    def test_code_after_the_test_module_is_production(self):
        found = ps.test_lines(SOURCE + "\npub fn after() {}\n")
        self.assertNotIn(15, found)

    def test_extra_attributes_between_cfg_and_mod_stay_in_the_region(self):
        text = "#[cfg(test)]\n#[allow(dead_code)]\nmod tests {\n    fn a() {}\n}\n"
        self.assertEqual(ps.test_lines(text), {1, 2, 3, 4, 5})

    def test_cfg_test_on_an_item_that_is_not_a_module_opens_no_region(self):
        text = "#[cfg(test)]\nuse std::fmt;\n\npub fn real() {}\n"
        self.assertNotIn(4, ps.test_lines(text))

    def test_a_comment_between_cfg_test_and_the_module_stays_in_the_region(self):
        text = (
            "#[cfg(test)]\n"
            "// Why the lint is allowed here.\n"
            "#[allow(clippy::wildcard_enum_match_arm)]\n"
            "mod tests {\n"
            "    fn a() {}\n"
            "}\n"
            "\n"
            "pub fn after() {}\n"
        )
        self.assertEqual(ps.test_lines(text), set(range(1, 7)))

    def test_a_comment_before_an_item_that_is_not_a_module_opens_no_region(self):
        text = "#[cfg(test)]\n// A helper.\nuse std::fmt;\n\npub fn real() {}\n"
        self.assertEqual(ps.test_lines(text), set())

    def test_a_cfg_test_module_declaration_counts_as_tests(self):
        text = "pub fn real() {}\n#[cfg(test)]\n// Kept apart.\nmod tests;\n"
        self.assertEqual(ps.test_lines(text), {2, 3, 4})

    def test_block_comments_between_cfg_test_and_the_module_stay_in_the_region(self):
        text = (
            "#[cfg(test)]\n"
            "/* why */\n"
            "/*\n"
            "mod fake {\n"
            "*/\n"
            "mod helper;\n"
            "pub fn after() {}\n"
        )
        self.assertEqual(ps.test_lines(text), set(range(1, 7)))

    def test_a_trailing_comment_keeps_the_declaration(self):
        text = "#[cfg(test)]\nmod helper; // c\npub fn after() {}\n"
        self.assertEqual(ps.test_lines(text), {1, 2})

    def test_a_raw_identifier_module_counts_as_tests(self):
        self.assertEqual(ps.test_lines("#[cfg(test)]\nmod r#type;\n"), {1, 2})

    def test_a_raw_c_string_hides_what_it_spells(self):
        text = (
            # One quote inside: misread, it would end the literal and pair
            # with the closing quote, leaving the lines between as code.
            'const S: &CStr = cr#"say "hi\n'
            "#[cfg(test)]\n"
            "mod helper;\n"
            '"#;\n'
            "pub fn real() {}\n"
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    fn a() {}\n"
            "}\n"
        )
        self.assertEqual(ps.test_lines(text), {6, 7, 8, 9})
        decls, _ = ps.declarations(text)
        self.assertEqual([d.name for d in decls], ["tests"])

    def test_every_string_prefix_is_one_string_token(self):
        for literal, body in (
            ('cr"x"', "x"),
            ('cr#"a"b"#', 'a"b'),
            ('c"x"', "x"),
            ('b"x"', "x"),
            ('br#"a"b"#', 'a"b'),
            ('r#"a"b"#', 'a"b'),
        ):
            self.assertEqual([t for t, _ in ps.tokens(literal)], ['"' + body], literal)
        # Without a quote, the same letters are identifiers.
        self.assertEqual([t for t, _ in ps.tokens("crate cr c br")], ["crate", "cr", "c", "br"])

    def test_a_unicode_module_name_counts_as_tests(self):
        text = "#[cfg(test)]\nmod café {\n    fn t() {}\n}\nfn naïve() {}\n"
        # Negative: the non-ASCII function after the module stays production.
        self.assertEqual(ps.test_lines(text), {1, 2, 3, 4})
        decls, _ = ps.declarations(text)
        self.assertEqual([d.name for d in decls], ["café"])

    def test_a_unicode_identifier_is_one_token(self):
        self.assertEqual(
            [t for t, _ in ps.tokens("mod café; r#naïve _ü x9")],
            ["mod", "café", ";", "r#naïve", "_ü", "x9"],
        )
        # A digit still cannot start one, ASCII or not.
        self.assertEqual([t for t, _ in ps.tokens("9a ٣b")], ["9", "a", "٣", "b"])

    def test_an_identifier_with_combining_marks_counts_as_tests(self):
        # NFC still keeps the combining marks (Mn) of Devanagari: XID_Continue
        # accepts them, a Unicode `\w` does not.
        name = unicodedata.normalize("NFC", "नमस्ते")
        self.assertTrue(any(unicodedata.category(c) == "Mn" for c in name))
        text = f"#[cfg(test)]\nmod {name} {{\n    fn t() {{}}\n}}\nfn after() {{}}\n"
        self.assertEqual(ps.test_lines(text), {1, 2, 3, 4})
        decls, _ = ps.declarations(text)
        self.assertEqual([d.name for d in decls], [name])
        self.assertEqual([t for t, _ in ps.tokens(f"mod {name};")], ["mod", name, ";"])

    def test_a_trailing_comma_in_cfg_test_keeps_the_region(self):
        for attr, lines in (
            ("cfg(test,)", {1, 2, 3, 4}),
            ("cfg(all(test, unix,),)", {1, 2, 3, 4}),
            ("cfg(all(unix, test,))", {1, 2, 3, 4}),
            # Negative: a comma does not turn `not` or `any` into a test guard.
            ("cfg(not(test),)", set()),
            ("cfg(any(test, unix),)", set()),
        ):
            text = f"#[{attr}]\nmod tests {{\n    fn a() {{}}\n}}\npub fn real() {{}}\n"
            self.assertEqual(ps.test_lines(text), lines, attr)

    def test_unbalanced_braces_open_no_region(self):
        text = "#[cfg(test)]\nmod tests {\n    fn a() {}\n"
        self.assertEqual(ps.test_lines(text), set())

    def test_a_module_spelled_inside_a_raw_string_opens_no_region(self):
        text = (
            'const FIXTURE: &str = r#"\n'
            "#[cfg(test)]\n"
            "mod tests {\n"
            '"#;\n'
            "pub fn real() {}\n"
            "}\n"
        )
        self.assertEqual(ps.test_lines(text), set())

    def test_a_module_spelled_inside_a_block_comment_opens_no_region(self):
        text = "/*\n#[cfg(test)]\nmod tests {\n*/\npub fn real() {}\n}\n"
        self.assertEqual(ps.test_lines(text), set())

    def test_a_string_continuation_keeps_later_lines_aligned(self):
        text = SOURCE.replace(
            "        assert_eq!(shown(), 1);\n",
            '        let s = "one \\\n            two \\\n            three";\n'
            "        assert_eq!(shown(), 1);\n",
        )
        # Each continuation, if dropped, cuts one line off the end of the
        # file; two reach the module's closing brace.
        self.assertEqual(ps.test_lines(text), set(range(5, 17)))

    def test_a_quote_char_literal_does_not_open_a_string(self):
        text = "fn q() -> char {\n    '\"'\n}\n\n" + SOURCE
        self.assertEqual(ps.test_lines(text), set(range(9, 18)))


MANIFEST = '[package]\nname = "t"\n'


class MountedInTests(unittest.TestCase):
    def verdicts(self, files, *paths):
        # A package, so that src/lib.rs and src/main.rs are its roots.
        with repository({"Cargo.toml": MANIFEST, **files}):
            tree = ps.Tree("HEAD")
            return {path: ps.mounted_in_tests(tree, path) for path in paths}

    def test_a_file_mounted_under_cfg_test_counts_as_tests(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": "pub mod real;\n#[cfg(test)]\nmod helper;\n",
                "src/real.rs": "pub fn r() {}\n",
                "src/helper.rs": "mod inner;\n",
                "src/helper/inner.rs": "fn i() {}\n",
            },
            "src/helper.rs", "src/helper/inner.rs",
        )
        self.assertEqual(verdicts, dict.fromkeys(verdicts, True))

    def test_a_trailing_comma_in_cfg_test_mounts_a_test_file(self):
        for attr, test in (("cfg(test,)", True), ("cfg(not(test),)", False)):
            verdicts = self.verdicts(
                {
                    "src/lib.rs": f"pub mod real;\n#[{attr}]\nmod helper;\n",
                    "src/real.rs": "pub fn r() {}\n",
                    "src/helper.rs": "fn h() {}\n",
                },
                "src/helper.rs",
            )
            self.assertEqual(verdicts, {"src/helper.rs": test}, attr)

    def test_a_path_file_keeps_its_children_in_its_own_directory(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": "pub mod order;\n",
                "src/order/mod.rs": (
                    "#[cfg(test)]\n"
                    "// Shared with the bench.\n"
                    '#[path = "../support/fake.rs"]\n'
                    "mod fake;\n"
                ),
                "src/support/fake.rs": "pub mod deep;\n",
                "src/support/deep.rs": "fn d() {}\n",
                "src/support/fake/deep.rs": "fn unrelated() {}\n",
            },
            "src/support/fake.rs", "src/support/deep.rs",
            "src/support/fake/deep.rs",
        )
        # rustc loads `deep` beside fake.rs, as it would for a mod.rs.
        self.assertEqual(
            verdicts,
            {"src/support/fake.rs": True, "src/support/deep.rs": True,
             "src/support/fake/deep.rs": False},
        )

    def test_a_mod_rs_mounted_under_cfg_test_and_its_children_count_as_tests(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": "mod engine;\n",
                "src/engine.rs": "#[cfg(test)]\nmod kit;\n",
                "src/kit/mod.rs": "mod more;\n",
                "src/engine/kit/mod.rs": "mod more;\n",
                "src/engine/kit/more.rs": "fn m() {}\n",
            },
            "src/engine/kit/mod.rs", "src/engine/kit/more.rs", "src/kit/mod.rs",
        )
        # src/kit/mod.rs is not where src/engine.rs looks for `kit`.
        self.assertEqual(
            verdicts,
            {"src/engine/kit/mod.rs": True, "src/engine/kit/more.rs": True,
             "src/kit/mod.rs": False},
        )

    def test_a_declaration_inside_an_inline_module_is_a_mount(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": (
                    "mod engine;\n"
                    "mod outer {\n"
                    "    mod shared;\n"
                    "}\n"
                    "#[cfg(test)]\n"
                    '#[path = "outer/shared.rs"]\n'
                    "mod again;\n"
                ),
                "src/outer/shared.rs": "fn s() {}\n",
                "src/engine.rs": "#[cfg(test)]\nmod checks {\n    mod helper;\n}\n",
                "src/engine/checks/helper.rs": "fn h() {}\n",
            },
            "src/outer/shared.rs", "src/engine/checks/helper.rs",
        )
        # The inline production mount keeps shared.rs production beside its
        # test-only `#[path]` mount; a mount inside a cfg(test) inline
        # module is tests, found below the owner's directory.
        self.assertEqual(
            verdicts,
            {"src/outer/shared.rs": False, "src/engine/checks/helper.rs": True},
        )

    def test_a_cargo_target_root_stays_production(self):
        verdicts = self.verdicts(
            {
                "Cargo.toml": MANIFEST + '[[bin]]\nname = "run"\npath = "tools/run.rs"\n',
                "src/lib.rs": (
                    "#[cfg(test)]\n"
                    '#[path = "bin/tool.rs"]\n'
                    "mod tool;\n"
                    "#[cfg(test)]\n"
                    '#[path = "../tools/run.rs"]\n'
                    "mod run;\n"
                    "#[cfg(test)]\n"
                    '#[path = "../tools/helper.rs"]\n'
                    "mod helper;\n"
                ),
                "src/bin/tool.rs": "fn main() {}\n",
                "tools/run.rs": "fn main() {}\n",
                "tools/helper.rs": "fn h() {}\n",
            },
            "src/bin/tool.rs", "tools/run.rs", "tools/helper.rs",
        )
        self.assertEqual(
            verdicts,
            {"src/bin/tool.rs": False, "tools/run.rs": False,
             "tools/helper.rs": True},
        )

    def test_block_comments_between_the_tokens_change_nothing(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": (
                    "#[cfg(test)]\n"
                    "/* why */\n"
                    '#[path = "h.rs"]\n'
                    "/*\n"
                    "mod other;\n"
                    "*/\n"
                    "mod helper;\n"
                    "#[cfg(test)] /* one line */ mod near;\n"
                ),
                "src/h.rs": "fn h() {}\n",
                "src/near.rs": "fn n() {}\n",
                "src/other.rs": "fn o() {}\n",
            },
            "src/h.rs", "src/near.rs", "src/other.rs",
        )
        # The module named inside the comment is declared by nothing.
        self.assertEqual(
            verdicts, {"src/h.rs": True, "src/near.rs": True, "src/other.rs": False}
        )

    def test_a_trailing_comment_does_not_hide_a_declaration(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": (
                    "#[cfg(test)]\n"
                    "mod helper; // c\n"
                    "mod plain; // c\n"
                    "#[cfg(test)]\n"
                    '#[path = "shared.rs"]\n'
                    "mod again;\n"
                ),
                "src/main.rs": "mod shared; // also the binary's\n",
                "src/helper.rs": "fn h() {}\n",
                "src/plain.rs": "fn p() {}\n",
                "src/shared.rs": "fn s() {}\n",
            },
            "src/helper.rs", "src/plain.rs", "src/shared.rs",
        )
        self.assertEqual(
            verdicts,
            {"src/helper.rs": True, "src/plain.rs": False, "src/shared.rs": False},
        )

    def production_loads(self, files, path):
        """Whether the parent search alone finds a production load."""
        with repository({"Cargo.toml": MANIFEST, **files}):
            ways = ps.loads(ps.Tree("HEAD"), path)
        return any(not in_tests for _, in_tests, _ in ways)

    def test_a_cargo_root_is_a_parent_of_the_files_beside_it(self):
        # A root keeps its children beside it, whatever its file name.
        files = {
            "Cargo.toml": MANIFEST + '[[bin]]\nname = "run"\npath = "tools/run.rs"\n',
            "src/lib.rs": '#[cfg(test)]\n#[path = "../tools/shared.rs"]\nmod shared;\n',
            "tools/run.rs": "mod shared;\nfn main() {}\n",
            "tools/shared.rs": "fn s() {}\n",
        }
        path = "tools/shared.rs"
        self.assertTrue(self.production_loads(files, path))
        self.assertEqual(self.verdicts(files, path), {path: False})
        files["tools/run.rs"] = "fn main() {}\n"
        self.assertEqual(self.verdicts(files, path), {path: True})

    def test_a_path_attribute_split_across_lines_still_loads_the_file(self):
        files = {
            "src/lib.rs": (
                "mod a;\nmod b;\n"
                '#[cfg(test)]\n#[path = "shared/x.rs"]\nmod y;\n'
            ),
            # rustfmt keeps `path = "..."` on one line: the index sees it.
            "src/a.rs": '#[\n    path = "shared/x.rs"\n]\nmod x;\n',
            "src/b.rs": "fn b() {}\n",
            "src/shared/x.rs": "fn x() {}\n",
        }
        self.assertTrue(self.production_loads(files, "src/shared/x.rs"))
        self.assertEqual(self.verdicts(files, "src/shared/x.rs"),
                         {"src/shared/x.rs": False})
        # Split after `=`, only the mention of the name gives it away.
        files["src/a.rs"] = "fn a() {}\n"
        files["src/b.rs"] = '#[path =\n    "../shared/x.rs"]\nmod x;\n'
        self.assertEqual(self.verdicts(files, "src/shared/x.rs"),
                         {"src/shared/x.rs": False})

    def test_a_raw_identifier_module_is_declared_by_its_name(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": "#[cfg(test)]\nmod r#type;\nmod plain;\n",
                "src/plain.rs": "mod r#match;\n",
                "src/type.rs": "fn t() {}\n",
                "src/plain/match.rs": "fn m() {}\n",
            },
            "src/type.rs", "src/plain/match.rs",
        )
        self.assertEqual(
            verdicts, {"src/type.rs": True, "src/plain/match.rs": False}
        )

    def test_a_file_an_include_reads_stays_production(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": (
                    "pub mod real;\n"
                    '#[cfg(test)]\n#[path = "fields.rs"]\nmod fields;\n'
                ),
                "src/real.rs": 'include!("fields.rs");\n',
                "src/fields.rs": "const F: u8 = 1;\n",
            },
            "src/fields.rs",
        )
        self.assertEqual(verdicts, {"src/fields.rs": False})

    def test_a_child_takes_its_parents_full_verdict(self):
        # fields.rs is test-mounted, but include! builds it into production
        # too: the net makes it production, and its child with it.
        files = {
            "src/lib.rs": (
                "pub mod real;\n"
                '#[cfg(test)]\n#[path = "fields.rs"]\nmod fields;\n'
            ),
            "src/real.rs": 'include!("fields.rs");\n',
            "src/fields.rs": '#[path = "more.rs"]\npub mod more;\n',
            "src/more.rs": "pub const M: u8 = 1;\n",
        }
        paths = ("src/fields.rs", "src/more.rs")
        self.assertEqual(self.verdicts(files, *paths), dict.fromkeys(paths, False))
        files["src/real.rs"] = "pub fn r() {}\n"
        self.assertEqual(self.verdicts(files, *paths), dict.fromkeys(paths, True))

    def test_a_test_mount_in_a_production_parent_stays_tests(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": "pub mod parent;\n",
                "src/parent.rs": "#[cfg(test)]\nmod kid;\n",
                "src/parent/kid.rs": "fn k() {}\n",
            },
            "src/parent.rs", "src/parent/kid.rs",
        )
        self.assertEqual(
            verdicts, {"src/parent.rs": False, "src/parent/kid.rs": True}
        )

    def test_a_package_build_script_is_a_root(self):
        files = {
            "Cargo.toml": '[package]\nname = "t"\nbuild = "tools/setup.rs"\n',
            "src/lib.rs": '#[cfg(test)]\n#[path = "../tools/setup.rs"]\nmod setup;\n',
            "tools/setup.rs": "fn main() {}\n",
        }
        self.assertTrue(self.production_loads(files, "tools/setup.rs"))
        self.assertEqual(self.verdicts(files, "tools/setup.rs"),
                         {"tools/setup.rs": False})

    def test_a_comment_naming_the_file_is_not_a_mention(self):
        files = {
            "src/lib.rs": "#[cfg(test)]\nmod helper;\n// See helper.rs.\n",
            "src/helper.rs": "fn h() {}\n",
        }
        self.assertEqual(self.verdicts(files, "src/helper.rs"), {"src/helper.rs": True})
        # A string literal that names it is: it may be an include.
        files["src/lib.rs"] += 'const SRC: &str = "helper.rs";\n'
        self.assertEqual(self.verdicts(files, "src/helper.rs"), {"src/helper.rs": False})

    def test_an_include_in_a_test_mounted_but_included_file_counts(self):
        # a.rs is test-mounted, but lib.rs also includes it in production,
        # so a.rs's own include of b.rs is production too.
        files = {
            "src/lib.rs": (
                "#[cfg(test)]\nmod a;\n#[cfg(test)]\nmod b;\n"
                'include!("a.rs");\n'
            ),
            "src/a.rs": 'include!("b.rs");\n',
            "src/b.rs": "pub const B: u8 = 1;\n",
        }
        paths = ("src/a.rs", "src/b.rs")
        self.assertEqual(self.verdicts(files, *paths), dict.fromkeys(paths, False))
        files["src/lib.rs"] = "#[cfg(test)]\nmod a;\n#[cfg(test)]\nmod b;\n"
        self.assertEqual(self.verdicts(files, *paths), dict.fromkeys(paths, True))

    def test_a_bare_mod_rs_literal_beside_it_names_it(self):
        files = {
            "Cargo.toml": MANIFEST + '[[bin]]\nname = "run"\npath = "src/widgets/run.rs"\n',
            "src/lib.rs": "#[cfg(test)]\nmod widgets;\n",
            "src/widgets/mod.rs": "pub fn w() {}\n",
            "src/widgets/run.rs": 'include!("mod.rs");\nfn main() {}\n',
        }
        path = "src/widgets/mod.rs"
        self.assertEqual(self.verdicts(files, path), {path: False})
        # The same literal in an unrelated directory names another file.
        files["Cargo.toml"] = MANIFEST + '[[bin]]\nname = "run"\npath = "tools/run.rs"\n'
        files["tools/run.rs"] = files.pop("src/widgets/run.rs")
        self.assertEqual(self.verdicts(files, path), {path: True})

    def test_a_mod_of_the_same_name_elsewhere_is_not_a_mention(self):
        # lib.rs's `common` is src/common.rs; engine.rs's is
        # src/engine/common.rs, which only a test mount loads.
        verdicts = self.verdicts(
            {
                "src/lib.rs": "mod common;\nmod engine;\n",
                "src/common.rs": "pub fn c() {}\n",
                "src/engine.rs": "#[cfg(test)]\nmod common;\n",
                "src/engine/common.rs": "fn e() {}\n",
            },
            "src/engine/common.rs", "src/common.rs",
        )
        self.assertEqual(
            verdicts, {"src/engine/common.rs": True, "src/common.rs": False}
        )

    def test_a_mod_that_resolves_to_the_file_is_a_mention(self):
        # stray.rs is loaded by nothing the parent search knows, so only
        # the net sees its `mod common;`, resolved both ways it could be
        # loaded; one of them is src/common.rs.
        files = {
            "src/lib.rs": "#[cfg(test)]\nmod common;\n",
            "src/stray.rs": "mod common;\n",
            "src/common.rs": "fn c() {}\n",
        }
        self.assertEqual(self.verdicts(files, "src/common.rs"), {"src/common.rs": False})
        files["src/stray.rs"] = "mod other;\n"
        self.assertEqual(self.verdicts(files, "src/common.rs"), {"src/common.rs": True})

    def test_a_mod_the_resolver_cannot_place_is_a_mention(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": "#[cfg(test)]\nmod common;\npub fn f() {\n    mod common;\n}\n",
                "src/common.rs": "fn c() {}\n",
            },
            "src/common.rs",
        )
        self.assertEqual(verdicts, {"src/common.rs": False})

    def test_a_file_name_that_is_not_an_identifier_runs_to_a_verdict(self):
        files = {
            "src/lib.rs": '#[cfg(test)]\n#[path = "extra(.rs"]\nmod helper;\n',
            "src/extra(.rs": "fn e() {}\n",
        }
        self.assertEqual(self.verdicts(files, "src/extra(.rs"), {"src/extra(.rs": True})

    def test_a_mention_inside_a_test_only_file_keeps_the_verdict(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": "#[cfg(test)]\nmod helper;\n",
                "src/helper.rs": "mod inner;\n",
                "src/helper/inner.rs": "//! Shares helper.rs's fixtures.\n",
            },
            "src/helper.rs", "src/helper/inner.rs",
        )
        self.assertEqual(verdicts, dict.fromkeys(verdicts, True))

    def test_a_plain_or_cfg_not_test_mount_stays_production(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": (
                    "mod plain;\n"
                    "#[cfg(not(test))]\n"
                    "mod real;\n"
                    '#[path = "other.rs"]\n'
                    "mod pathed;\n"
                ),
                "src/plain.rs": "mod child;\n",
                "src/plain/child.rs": "fn c() {}\n",
                "src/real.rs": "fn r() {}\n",
                "src/other.rs": "fn o() {}\n",
            },
            "src/plain.rs", "src/plain/child.rs", "src/real.rs", "src/other.rs",
        )
        self.assertEqual(verdicts, dict.fromkeys(verdicts, False))

    def test_a_file_also_mounted_outside_tests_stays_production(self):
        verdicts = self.verdicts(
            {
                "src/lib.rs": "#[cfg(test)]\nmod shared;\n",
                "src/main.rs": "mod shared;\n",
                "src/shared.rs": "fn s() {}\n",
                "src/lone.rs": "fn l() {}\n",
            },
            "src/shared.rs", "src/lone.rs", "src/lib.rs",
        )
        # Mounted by no file at all, a crate root or a stray file is
        # production too.
        self.assertEqual(verdicts, dict.fromkeys(verdicts, False))

    def test_a_file_mounted_by_a_test_file_counts_as_tests(self):
        verdicts = self.verdicts(
            {
                "src/order_tests.rs": "mod cases;\n",
                "src/order_tests/cases.rs": "fn c() {}\n",
            },
            "src/order_tests/cases.rs",
        )
        self.assertEqual(verdicts, {"src/order_tests/cases.rs": True})


class Measure(unittest.TestCase):
    def test_a_file_is_judged_by_its_parents_at_the_side_that_has_it(self):
        base = {
            "Cargo.toml": MANIFEST,
            "src/lib.rs": "#[cfg(test)]\nmod gone;\n#[cfg(test)]\nmod flip;\n",
            "src/gone.rs": "pub fn g() {}\n",
            "src/flip.rs": "pub fn f() {}\n",
        }
        head = {
            # No line in common with the base's lib.rs, so each side's lines
            # are all changed.
            "src/lib.rs": "#[cfg(all(test, unix))]\nmod added;\npub mod flip;\n",
            "src/gone.rs": None,
            "src/flip.rs": "pub fn f2() {}\n",
            "src/added.rs": "pub fn a() {}\n",
        }
        with repository(base, head):
            totals = ps.measure("c0")
        # Tests: lib.rs's four deleted lines and first two added ones, gone.rs
        # (judged at the base, where it is mounted under cfg(test)) and
        # added.rs. Production: `pub mod flip;` and both sides of flip.rs,
        # which the head mounts plainly.
        self.assertEqual(totals, {"production": 3, "tests": 8, "docs": 0})


    def test_a_branch_splits_into_production_tests_and_docs(self):
        with tempfile.TemporaryDirectory() as repo:
            env = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                       GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")

            def run(*args):
                subprocess.run(args, cwd=repo, check=True, env=env,
                               capture_output=True)

            run("git", "init", "-q", "-b", "master")
            Path(repo, "lib.rs").write_text("pub fn a() {}\n")
            Path(repo, "q.sql").write_text("-- x\n")
            run("git", "add", ".")
            run("git", "commit", "-q", "-m", "base")
            run("git", "checkout", "-q", "-b", "topic")
            # One production line removed and one added, the test module, a
            # doc line, and a deleted SQL comment that reads like a header.
            Path(repo, "lib.rs").write_text("pub fn b() {}\n\n" + SOURCE)
            Path(repo, "notes.md").write_text("one\n")
            Path(repo, "q.sql").write_text("")
            run("git", "add", ".")
            run("git", "commit", "-q", "-m", "topic")
            cwd = os.getcwd()
            os.chdir(repo)
            try:
                totals = ps.measure("master")
            finally:
                os.chdir(cwd)
        # lib.rs: one deletion plus six added production lines (the new fn,
        # a blank, SOURCE's first four) and nine test lines; q.sql: one
        # deleted line, which must not be read as a file header.
        self.assertEqual(totals, {"production": 8, "tests": 9, "docs": 1})


if __name__ == "__main__":
    unittest.main()
