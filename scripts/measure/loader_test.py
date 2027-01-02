"""Tests of loader_check.py, on a few printed modules and what the app loads in them."""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import loader_check as lc

DEPS = {1: [7, 8]}


def rows(body, *loads):
    return lc.compare(f"// Module 1\n{body}\n", {1: set(loads)}, DEPS)


EXPORTS, DEFAULT = ("require", ("dep", 0)), ("importDefault", ("dep", 0))


class Loaders(unittest.TestCase):
    def test_two_loaders_are_two_imports(self):
        one = 'import Icon from "Icon" /* 7 */;'
        two = one + '\nimport IconDefault from "Icon" /* 7 */;'
        self.assertEqual(rows(one, EXPORTS, DEFAULT), [(1, 7, "two loaders, one value")])
        self.assertEqual(rows(two, EXPORTS, DEFAULT), [])
        self.assertEqual(rows(one + '\nf(importDefault("Icon"));', EXPORTS, DEFAULT), [])

    def test_a_call_names_the_loader_the_app_calls(self):
        self.assertEqual(rows('f(require("Icon" /* 7 */));', DEFAULT), [(1, 7, "calls require")])
        self.assertEqual(rows('f(importDefault("Icon" /* 7 */));', DEFAULT), [])

    def test_a_name_without_an_id_is_a_dependency_not_printed(self):
        self.assertEqual(rows('f(require("Icon"));', DEFAULT), [(1, "Icon", "calls require")])
        self.assertEqual(rows('f(require("Icon"));', EXPORTS), [])
        self.assertEqual(rows('f("return require(\\"ajv\\")", require("x"));'), [])

    def test_a_loader_kept_in_a_variable(self):
        one = 'import Icon from "Icon" /* 7 */;\ntmp5 = %s;\nf(tmp5(7));'
        self.assertEqual(rows(one % "importDefault", EXPORTS, DEFAULT), [])
        self.assertEqual(rows(one % "importDefault", EXPORTS), [(1, 7, "calls importDefault")])

    def test_a_load_the_app_never_makes(self):
        self.assertEqual(rows('f(require("module_2"));', EXPORTS), [(1, 2, "calls require")])

    def test_an_id_kept_in_a_variable_says_nothing(self):
        self.assertEqual(rows('f(require("Icon" /* 7 */));', ("importDefault", None)), [])


if __name__ == "__main__":
    unittest.main()
