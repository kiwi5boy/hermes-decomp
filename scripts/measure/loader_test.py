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
        one = 'import * as Icon from "Icon" /* 7 */;'
        two = one + '\nimport IconDefault from "Icon" /* 7 */;'
        self.assertEqual(rows(one, EXPORTS, DEFAULT), [(1, 7, "two loaders, one value")])
        self.assertEqual(rows(two, EXPORTS, DEFAULT), [])
        self.assertEqual(rows(one + '\nf(importDefault("Icon"));', EXPORTS, DEFAULT), [])

    def test_a_call_names_the_loader_the_app_calls(self):
        self.assertEqual(rows('f(require("Icon" /* 7 */));', DEFAULT), [(1, 7, "calls require")])
        self.assertEqual(rows('f(importDefault("Icon" /* 7 */));', DEFAULT), [])

    def test_an_import_has_the_form_of_its_loader(self):
        plain, star, one = (f'import {x} from "Icon" /* 7 */;' for x in ("Icon", "* as Icon", "{ Size }"))
        self.assertEqual(rows(plain, EXPORTS), [(1, 7, "imports the default")])
        self.assertEqual(rows(star, DEFAULT), [(1, 7, "imports the namespace")])
        self.assertEqual(rows(one, DEFAULT), [(1, 7, "imports the names")])
        for body, load in ((plain, DEFAULT), (star, EXPORTS), (star, ("importAll", ("dep", 0))), (one, EXPORTS)):
            self.assertEqual(rows(body, load), [])

    def test_a_name_without_an_id_is_a_dependency_not_printed(self):
        self.assertEqual(rows('f(require("Icon"));', DEFAULT), [(1, "Icon", "calls require")])
        self.assertEqual(rows('f(require("Icon"));', EXPORTS), [])
        self.assertEqual(rows('f("return require(\\"ajv\\")", require("x"));'), [])

    def test_a_loader_kept_in_a_variable(self):
        one = 'import * as Icon from "Icon" /* 7 */;\ntmp5 = %s;\nf(tmp5(7));'
        self.assertEqual(rows(one % "importDefault", EXPORTS, DEFAULT), [])
        self.assertEqual(rows(one % "importDefault", EXPORTS), [(1, 7, "calls importDefault")])

    def test_a_load_the_app_never_makes(self):
        self.assertEqual(rows('f(require("module_2"));', EXPORTS), [(1, 2, "calls require")])

    def test_an_id_kept_in_a_variable_says_nothing(self):
        self.assertEqual(rows('f(require("Icon" /* 7 */));', ("importDefault", None)), [])


# The factory keeps `importDefault` and its dependencies in its scope, and LOAD loads the first.
OUTER = [("CreateFunctionEnvironment", ["r0", "2"]), ("LoadParam", ["r1", "3"]), ("StoreToEnvironment", ["r0", "0", "r1"]),
         ("LoadParam", ["r2", "7"]), ("StoreToEnvironment", ["r0", "1", "r2"])]
LOAD = [("LoadFromEnvironment", ["r2", "r1", "0"]), ("LoadFromEnvironment", ["r3", "r1", "1"]),
        ("GetByIndex", ["r3", "r3", "0"]), ("Call2", ["r2", "r2", "r4", "r3"])]


class Followed(unittest.TestCase):
    """Functions as `(instruction, operands)`: the factory is 1, and 2 loads its first dependency."""

    def test_a_class_constructor(self):
        inner = [("GetParentEnvironment", ["r1", "0"]), *LOAD]
        for made in (("CreateBaseClass", ["r5", "r6", "r0", "2"]), ("CreateDerivedClass", ["r5", "r6", "r0", "r7", "2"])):
            self.assertEqual(lc.loads({1: [*OUTER, made], 2: inner}, 1), {DEFAULT})

    def test_a_function_made_in_a_scope_a_generator_saved(self):
        # The closure is made, by text, above the line that saves the scope it is made in.
        generator = [("GetParentEnvironment", ["r1", "0"]), ("LoadFromEnvironment", ["r8", "r1", "5"]), ("CreateClosure", ["r9", "r8", "3"]),
                     ("CreateFunctionEnvironment", ["r7", "1"]), ("StoreToEnvironment", ["r1", "5", "r7"])]
        inner = [("GetParentEnvironment", ["r1", "1"]), *LOAD]
        self.assertEqual(lc.loads({1: [*OUTER, ("CreateClosure", ["r5", "r0", "2"])], 2: generator, 3: inner}, 1), {DEFAULT})


if __name__ == "__main__":
    unittest.main()
