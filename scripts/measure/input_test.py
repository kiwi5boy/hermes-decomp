"""Tests of input_check.py: what it reads from a function, and which inputs it calls different.

usage: python -I scripts/measure/input_test.py
"""

import os
import sys
import unittest
from collections import Counter

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import input_check as ic


def does(text):
    return set(ic.operations([x.strip() for x in text.strip().split("\n")]))


def row(app, ours, name="f"):
    """The rows for one function whose counts agree."""
    count = Counter({"===": 1})
    sides = ([(1, name, count)], [(9, name, count)])
    return ic.compare([(5, sides, ({1: tuple(does(app))}, {9: tuple(does(ours))}))])[0]


KIND = """
    LoadParam r0, {0}
    GetById r1, r0, 1, "kind"
    LoadConstString r2, "ok"
    {1} r3, r1, r2
    Ret r3
"""


class Inputs(unittest.TestCase):
    def test_a_value_is_followed_to_what_filled_it(self):
        self.assertEqual(does(KIND.format(1, "StrictEq")), {("===", '"ok"', "arg0.kind")})

    def test_another_argument_is_a_row(self):
        app, ours = KIND.format(1, "StrictEq"), KIND.format(2, "StrictEq")
        self.assertEqual(row(app, ours), [(5, 1, '=== "ok" arg0.kind', 1, 'f: ours === "ok" arg1.kind')])

    def test_a_jump_on_it_is_the_same_test(self):
        ours = """
            LoadParam r1, 1
            GetByIdShort r1, r1, 0, "kind"
            LoadConstString r0, "ok"
            JStrictNotEqualLong L9, r0, r1
            L9:
            Ret r0
        """
        self.assertEqual(row(KIND.format(1, "StrictEq"), ours), [])

    def test_less_the_other_way_round(self):
        a = "LoadParam r0, 1\nLoadParam r1, 2\nLess r2, r0, r1\nRet r2"
        b = "LoadParam r0, 1\nLoadParam r1, 2\nGreater r2, r1, r0\nRet r2"
        self.assertEqual(does(a), does(b))
        self.assertEqual(len(row(a, b.replace("r1, r0", "r0, r1"))), 1)

    def test_a_value_from_an_environment_fits_any(self):
        ours = KIND.format(1, "StrictEq").replace("LoadParam r0, 1", "LoadFromEnvironment r0, r7, 1")
        self.assertEqual(row(KIND.format(1, "StrictEq"), ours), [])

    def test_two_ways_to_a_register(self):
        two = """
            LoadParam r0, 1
            LoadParam r1, 2
            JmpTrue L1, r0
            Mov r1, r0
            L1:
            LoadParam r2, 3
            Less r3, r1, r2
            Ret r3
        """
        (fact,) = does(two)
        self.assertEqual(fact, ("<", "{arg0 / arg1}", "arg2"))
        self.assertTrue(ic.match(fact, ("<", "arg7", "arg2")))
        (other,) = does(two.replace("LoadParam r0, 1", "LoadParam r0, 6").replace("LoadParam r1, 2", "LoadParam r1, 5"))
        self.assertFalse(ic.match(fact, other))

    def test_the_arguments_of_a_long_call(self):
        long = """
            LoadParam r1, 1
            GetById r2, r1, 0, "go"
            LoadConstString r3, "b"
            LoadConstString r4, "a"
            Mov r5, r1
            Call r0, r2, 3
        """
        self.assertEqual(does(long), {("call", "arg0.go", "-", '"a"', '"b"')})

    def test_a_loop_ends(self):
        loop = """
            LoadConstZero r0
            L1:
            Inc r0, r0
            LoadParam r1, 1
            JLess L1, r0, r1
            Ret r0
        """
        self.assertIn("<", {f[0] for f in does(loop)})

    def test_a_comma_in_a_string(self):
        self.assertEqual(ic.operands(r'r1, r2, 3, "a, \"b\", c"'), ["r1", "r2", "3", r'"a, \"b\", c"'])

    def test_what_inlining_changes_is_no_row(self):
        count = Counter({"===": 1})
        a, b = (tuple(does(KIND.format(i, "StrictEq"))) for i in (1, 2))
        sides = ([(1, "f", count)], [(9, "f", count)], [(4, "f", count)])
        self.assertEqual(ic.compare([(5, sides, ({1: a}, {9: b}, {4: a}))])[0], [])
        self.assertEqual(len(ic.compare([(5, sides, ({1: a}, {9: b}, {4: b}))])[0]), 1)


if __name__ == "__main__":
    unittest.main()
