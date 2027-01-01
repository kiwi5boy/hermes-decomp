"""Tests of input_check.py: what it reads from a function, and which inputs it calls different.

usage: python -I scripts/measure/input_test.py
"""

import os
import sys
import unittest
from collections import Counter

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import input_check as ic


def told(text):
    return ic.operations([x.strip() for x in text.strip().split("\n")])


def does(text):
    return set(told(text))


def row(app, ours, name="f"):
    """The rows for one function whose counts agree."""
    count = Counter({"===": 1})
    sides = ([(1, name, count)], [(9, name, count)])
    return ic.compare([(5, sides, ({1: told(app)}, {9: told(ours)}))])[0]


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

    def test_a_typeof_test_in_its_three_forms(self):
        old = """
            LoadParam r0, 1
            TypeOf r1, r0
            LoadConstString r2, "{}"
            JStrictNotEqual L1, r1, r2
            L1:
            Ret r0
        """
        jump = "LoadParam r0, 1\nJmpTypeOfIsLong L1, r0, {}\nL1:\nRet r0"
        held = "LoadParam r0, 1\nTypeOfIs r1, r0, {}\nRet r1"
        for name, mask in (("number", 32), ("object", 258), ("function", 128)):
            for m in (mask, 511 ^ mask):
                self.assertEqual(does(jump.format(m)), {("typeof", "arg0", name)})
                self.assertEqual(does(held.format(m)), {("typeof", "arg0", name)})
            self.assertEqual(does(old.format(name)), {("typeof", "arg0", name)})
        self.assertEqual(len(row(old.format("number"), jump.format(4))), 1)

    def test_the_this_of_an_apply(self):
        text = """
            LoadParam r0, 1
            GetById r1, r0, 0, "apply"
            LoadParam r2, {}
            LoadParam r3, 2
            Call3 r0, r1, r0, r2, r3
        """
        self.assertEqual(does(text.format(0)), {("apply", "arg0.apply", "-", "this", "arg1")})
        self.assertEqual(len(row(text.format(0), text.format(3))), 1)

    def test_a_call_through_call_is_a_call(self):
        plain = """
            LoadParam r0, 1
            GetById r1, r0, 0, "go"
            Call2 r2, r1, r0, r0
            LoadConstString r3, "ok"
            StrictEq r2, r2, r3
        """
        through = plain.replace("Call2 r2, r1,", 'GetById r4, r1, 1, "call"\nCall3 r2, r4, r1,')
        self.assertEqual(does(plain), does(through))
        self.assertIn(("===", '"ok"', "arg0.go()"), does(plain))

    def test_one_done_twice_for_the_other(self):
        two = """
            LoadParam r0, 1
            LoadParam r1, {}
            LoadParam r2, 3
            Less r3, r0, r2
            Less r3, r1, r2
        """
        self.assertEqual(row(two.format(2), two.format(2)), [])
        (one,) = row(two.format(2), two.format(1))
        self.assertEqual(one[2], "< arg1 arg2")
        # The app's own operation twice, and ours with another beside it: nothing is missing.
        (one,) = row(two.format(1), two.format(2))
        self.assertEqual(one[2], "ONLY OURS < arg1 arg2")

    def test_what_counts_as_the_other_one(self):
        def near(x, y):
            return bool(ic.near(tuple(x.split()), {tuple(y.split()): 1}))

        self.assertTrue(near("call f - a", "call f - b"))
        self.assertTrue(near("typeof a string", "typeof b string"))
        self.assertFalse(near("call f a b", "call f c d"))
        # An `async` function in place of the generator the app wraps, and an unread argument.
        self.assertFalse(near("call f - g()", "call f - fn"))
        self.assertFalse(near("call f - a", "call f - undefined"))
        # Nothing known is the same in both.
        self.assertFalse(near("call ? - a", "call ? - b"))

    def test_the_global_object_is_no_receiver(self):
        self.assertEqual(ic.called("f", "global", ["a"]), ic.called("f", "undefined", ["a"]))
        self.assertTrue(ic.same("?.Buffer", "Buffer"))

    def test_what_inlining_changes_is_no_row(self):
        count = Counter({"===": 1})
        a, b = (told(KIND.format(i, "StrictEq")) for i in (1, 2))
        sides = ([(1, "f", count)], [(9, "f", count)], [(4, "f", count)])
        self.assertEqual(ic.compare([(5, sides, ({1: a}, {9: b}, {4: a}))])[0], [])
        self.assertEqual(len(ic.compare([(5, sides, ({1: a}, {9: b}, {4: b}))])[0]), 1)

    def test_a_method_called_without_its_object(self):
        call = """
            LoadParam r0, 1
            LoadConstUndefined r1
            {}
            GetById r2, r0, 1, "test"
            Mov r3, r2
            Call1 r4, r3, {}
            Ret r4
        """
        app, ours = call.format("", "r1"), call.format("", "r0")
        (one,) = row(app, ours)
        self.assertEqual(one[2:], ("WITHOUT ITS OBJECT call .test", 1, "f: 1 in the app, 0 in ours"))
        self.assertEqual(row(app, app), [])
        self.assertEqual(row(ours, ours), [])
        # `require(7).test`, an import, and one a module keeps in its environment.
        load = "LoadConstUInt8 r5, 7\nCall2 r0, r0, r1, r5"
        self.assertEqual(row(call.format(load, "r1"), call.format(load, "r0")), [])
        kept = "GetParentEnvironment r5, 0\nLoadFromEnvironment r0, r5, 2"
        self.assertEqual(row(call.format(kept, "r1"), call.format(kept, "r0")), [])
        # What a method of a module gives back is no module.
        made = 'GetById r5, r0, 1, "load"\nCall2 r0, r5, r0, r1'
        self.assertEqual(len(row(call.format(made, "r1"), call.format(made, "r0"))), 1)


if __name__ == "__main__":
    unittest.main()
