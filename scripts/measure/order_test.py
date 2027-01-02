"""What recompile_check.py's order check and work_check.py must find, and what they must not take for
a finding.

usage: python -I scripts/measure/order_test.py        (gates.sh runs it with the tests)
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import recompile_check as rc
import work_check as wc


def function(number, name, *body):
    head = f'function {number} ("{name}"):\n' if name else f"function {number}:\n"
    return [head, *(f"  {line}\n" for line in body)]


def read(register, name):
    return f'GetById {register}, r9, 1, "{name}"'


ALPHA = [read("r1", "alpha"), "Call1 r2, r1, r0"]
BETA = [read("r3", "beta"), "Call1 r2, r3, r0"]
LEFT = "Ret r2"
SWAPPED = ["call alpha/0; call beta/0", "call beta/0; call alpha/0"]


def rows(app, ours):
    sides = [rc.facts(lines, lambda *_: 1)[1] for lines in (app, ours)]
    of = [[[x for k, x in side if k == kind] for side in sides] for kind in ("order", "named")]
    found, _, _ = rc.reordered(*of[0], [set(x) for x in of[1]])
    return [[a, b] for kind, _, a, b in found if kind == "effect"]


class Order(unittest.TestCase):
    def test_two_calls_swapped(self):
        for name in ("f", ""):
            app = function(1, name, *ALPHA, *BETA, LEFT)
            self.assertEqual(rows(app, function(1, name, *BETA, *ALPHA, LEFT)), [SWAPPED])
            self.assertEqual(rows(app, app), [])

    def test_swapped_where_it_was_inlined(self):
        app = function(1, "f", *ALPHA, *BETA, LEFT) + function(2, "g", LEFT)
        self.assertEqual(rows(app, function(2, "g", *BETA, *ALPHA, LEFT)), [SWAPPED])

    def test_each_place_is_a_row(self):
        gamma = [read("r4", "gamma"), "Call1 r2, r4, r0"]
        app = function(1, "f", *ALPHA, *BETA, *gamma, LEFT) + function(2, "g", *BETA, *ALPHA, *gamma, LEFT)
        ours = function(1, "f", *gamma, *ALPHA, *BETA, LEFT) + function(2, "g", *gamma, *BETA, *ALPHA, LEFT)
        sides = [rc.facts(lines, lambda *_: 1)[1] for lines in (app, ours)]
        found, _, _ = rc.reordered(*[[x for k, x in s if k == "order"] for s in sides], [{"f", "g"}] * 2)
        moved = [(where, a.split("; ")[0], b.split("; ")[1]) for kind, where, a, b in found if kind == "effect"]
        self.assertEqual(moved, [("f", "call alpha/0", "call alpha/0"), ("g", "call beta/0", "call beta/0")])

    def test_two_functions_of_their_own_are_not_compared(self):
        app = function(1, "f", *ALPHA, *BETA, LEFT) + function(2, "g", LEFT)
        ours = function(1, "f", LEFT) + function(2, "g", *BETA, *ALPHA, LEFT)
        self.assertEqual(rows(app, ours), [])

    def test_a_name_holds_past_an_if(self):
        before = [ALPHA[0], BETA[0], "JmpFalse L5, r7", "LoadConstZero r8", "L5:"]
        app = function(1, "f", *before, ALPHA[1], BETA[1], LEFT)
        ours = function(1, "f", *before, BETA[1], ALPHA[1], LEFT)
        self.assertEqual(rows(app, ours), [SWAPPED])

    def test_a_name_ends_where_a_way_there_writes_the_register(self):
        after = [ALPHA[1], BETA[1], LEFT]
        branch = [ALPHA[0], BETA[0], "JmpFalse L5, r7", "LoadConstZero r1", "L5:"]
        loop = [ALPHA[0], BETA[0], "L5:", *after[:2], "LoadConstZero r1", "JmpTrue L5, r7", LEFT]
        for body in ([*branch, *after], loop):
            facts = rc.facts(function(1, "f", *body), lambda *_: 1)[1]
            seqs = [x[0] for k, x in facts if k == "order"]
            self.assertIn(("call ?#1", "call beta/0"), seqs)

    def test_new_is_no_call(self):
        app = function(1, "f", "Call2 r1, r2, r3, r4", 'PutById r5, r1, 1, "x"', "Ret r1")
        ours = function(1, "f", 'PutById r5, r1, 1, "x"', "Construct r1, r2, 2", "Ret r1")
        self.assertEqual(rows(app, ours), [])


class Stores(unittest.TestCase):
    def listed(self, *rows):
        full = [(1, 2, name, fact, app, ours) for name, fact, app, ours in rows]
        with tempfile.TemporaryDirectory() as hold:
            path = os.path.join(hold, "counts.tsv")
            wc.write_counts(path, full, {"unpaired": 0})
            with open(path, encoding="utf-8") as f:
                return [line.split("\t")[2] for line in f]

    def test_a_store_left_out_is_a_row(self):
        self.assertEqual(self.listed(("sign", "put []", 4, 3), ("f", "put .refs", 2, 1)), ["put []", "put .refs"])

    def test_a_literal_and_the_exports_are_not(self):
        rows = [("f", "put []", 1, 0), ("f", "put .x", 1, 2), ("<module>", "put .x", 2, 1), ("f", "call", 4, 3)]
        self.assertEqual(self.listed(*rows), [])


class Wrapped(unittest.TestCase):
    def wrapped(self, *lines):
        with tempfile.TemporaryDirectory() as hold:
            js = os.path.join(hold, "out.js")
            with open(js, "w", encoding="utf-8", newline="\n") as f:
                f.write("\n".join(["// === Module 7: a ===", *lines, ""]))
            subprocess.run(["node", os.path.join(rc.HERE, "recompile_wrap.mjs"), js, hold, "10"], check=True)
            with open(os.path.join(hold, "wrap.json"), encoding="utf-8") as f:
                self.imports = json.load(f)["imports"]
            with open(os.path.join(hold, "w0.json"), encoding="utf-8") as f:
                return json.load(f)[0][1]

    def test_the_require_we_bind_is_the_loader(self):
        text = self.wrapped("const require = globalThis.__r;", 'const a = require("a");')
        self.assertIn("var require = __load;", text)
        self.assertNotIn("__r;", text)

    def test_the_other_loaders_we_bind_are_too(self):
        text = self.wrapped("const importDefault = globalThis.__r.importDefault;", "const a = globalThis.__r.importAll;")
        self.assertIn("var importDefault = __load;", text)
        self.assertIn("globalThis.__r.importAll;", text)

    def test_an_import_keeps_the_id_it_names(self):
        text = self.wrapped('import("A" /* 12600 */); import("./b" /* 9 */); import("c"); import("A" /* 12600 */);')
        self.assertEqual(self.imports, {"7": [-1, 12600, 9, -1]})
        self.assertIn("__load(__deps[0])(__deps[1], __deps.paths);", text)
        self.assertIn('__load(__deps[0])(__deps[2], __deps.paths, "./b");', text)
        self.assertIn("__load(__deps[0])(__deps[3], __deps.paths);", text)

    def test_a_read_of_the_loader_in_the_app_stays(self):
        text = self.wrapped("const load = globalThis.__r;", "function f() { const require = globalThis.__r; }")
        self.assertEqual(text.count("globalThis.__r;"), 2)


if __name__ == "__main__":
    unittest.main()
