"""Tests of module_check.py: a use of another module is found, a wrong pairing is not one.

usage: python -I scripts/measure/module_test.py
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from collections import Counter

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import input_check as ic
import loader_check as lc
import module_check as mc

# `require(dependencyMap[0]).intl(x)`, the loaded module in r1.
APP = """
    GetByIndex r1, r9, 0
    Call2 r1, r8, r7, r1
    GetById r2, r1, 0, "{}"
    LoadParam r3, 1
    Call2 r4, r2, r1, r3
"""
OURS = APP.replace("GetByIndex r1, r9, 0\n    Call2 r1, r8, r7, r1", 'TryGetById r1, r0, 0, "mod${}"')


def lines(text):
    return [x.strip() for x in text.strip().split("\n")]


def rows(app, ours):
    """`app` and `ours`: (function's name, module, what it reads off it)."""
    count = Counter({"call": 1})
    sides = ([(i, x[0], count) for i, x in enumerate(app)], [(i, x[0], count) for i, x in enumerate(ours)])
    on = {i: ic.operations(lines(APP.format(x[2])), {1: x[1]}) for i, x in enumerate(app)}
    our_on = {i: ic.operations(lines(OURS.format(*x[1:])), {}) for i, x in enumerate(ours)}
    return mc.compare([(5, sides, (on, our_on))])[0]


class Used(unittest.TestCase):
    def test_another_module_is_a_row(self):
        self.assertEqual(rows([("f", 7, "intl")], [("f", 7, "intl")]), [])
        found = rows([("f", 7, "intl")], [("f", 8, "intl")])
        self.assertIn((5, 0, "call mod$7.intl - arg0", 1, "f: ours call mod$8.intl - arg0"), found)
        self.assertIn((5, 0, "of mod$7 intl", 1, "f: ours of mod$8 intl"), found)
        # Another thing altogether is not this check's.
        self.assertEqual(rows([("f", 7, "intl")], [("f", 8, "t")]), [])

    def test_like_functions_paired_the_wrong_way_round(self):
        # A pair is made by the counts; these have no name to tell them apart.
        app = [("render", 7, "a"), ("render", 8, "a")]
        self.assertEqual(rows(app, [("render", 8, "a"), ("render", 7, "a")]), [])
        self.assertTrue(rows(app, [("render", 7, "a"), ("render", 9, "a")]))
        # A name only one function has on each side says which is which.
        self.assertTrue(rows([("open", 7, "a"), ("shut", 8, "a")], [("open", 8, "a"), ("shut", 7, "a")]))

    def test_what_only_inlining_makes_is_none(self):
        row = (5, 1, "test mod$7()", 1, "f: ours test mod$8()")
        self.assertEqual(mc.both_ways([row], [(5, 1, "test mod$7()", 1, "f: ours another")]), [row])
        self.assertEqual(mc.both_ways([row], []), [])


class Loads(unittest.TestCase):
    def test_a_variable_set_to_a_module(self):
        load = [("LoadParam", ["r1", "2"]), ("LoadParam", ["r2", "7"]), ("GetByIndex", ["r3", "r2", "4"]), ("Call2", ["r3", "r1", "r0", "r3"])]
        scope = [("CreateFunctionEnvironment", ["r4", "2"]), ("StoreToEnvironment", ["r4", "0", "r3"])]
        make = [("CreateClosure", ["r5", "r4", "1"])]
        read = [("GetParentEnvironment", ["r1", "0"]), ("LoadFromEnvironment", ["r2", "r1", "0"])]
        where = {}
        lc.loads({0: load + scope + make, 1: read}, 0, where)
        self.assertEqual(where, {0: {3: ("dep", 4)}, 1: {1: ("dep", 4)}})
        where = {}
        lc.loads({0: load + scope + [("StoreToEnvironment", ["r4", "0", "r0"])] + make, 1: read}, 0, where)
        self.assertEqual(where, {0: {3: ("dep", 4)}})


class Marked(unittest.TestCase):
    def marked(self, *body):
        with tempfile.TemporaryDirectory() as hold:
            js = os.path.join(hold, "out.js")
            text = ["// === Module 5: a ===", 'import * as A from "A" /* 7 */;', 'import { b } from "B" /* 8 */;',
                    'import W from "W" /* 11483208342003 */;', *body, "// === Module 7: b ===", ""]
            with open(js, "w", encoding="utf-8", newline="\n") as f:
                f.write("\n".join(text))
            wrap = os.path.join(mc.rc.HERE, "recompile_wrap.mjs")
            subprocess.run(["node", wrap, js, hold, "10", "--modules"], check=True)
            with open(os.path.join(hold, "w0.json"), encoding="utf-8") as f:
                return json.load(f)[0][1]

    def test_a_use_in_a_function_is_the_module(self):
        text = self.marked("function f(x) { return A.y(b, { A, b: x.A }, W); }", "const top = A;")
        self.assertIn("return mod$7.y(mod$8.b, { A: mod$7, b: x.A }, W);", text)
        self.assertIn("const top = A;", text)

    def test_a_name_of_the_functions_own_is_not(self):
        text = self.marked("function f(A) { { const b = 1; g(A, b); } return b; }", "const h = ({ A = 1 }) => A;")
        self.assertIn("g(A, b); } return mod$8.b;", text)
        self.assertIn("const h = ({ A = 1 }) => A;", text)

    def test_a_load_and_an_element(self):
        text = self.marked('function f(r) { r(7); r(6); require("B" /* 8 */).c; return <A.V x={b} />; }')
        self.assertIn("mod$7; r(6); mod$8.c;", text)
        self.assertIn("__jsx(mod$7.V, { \"x\": mod$8.b })", text)


if __name__ == "__main__":
    unittest.main()
