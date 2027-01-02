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


# What a function does without comparing or calling anything, which has tests of its own below.
SIMPLE = ("param", "test", "return", "throw", "own.", "put ", "put[")


def simple(text):
    return {f for f in told(text) if " ".join(f).startswith(SIMPLE)}


def does(text):
    return set(told(text)) - simple(text)


def row(app, ours, name="f"):
    """The rows for one function whose counts agree."""
    count = Counter({"===": 1})
    sides = ([(1, name, count)], [(9, name, count)])
    rows = ic.compare([(5, sides, ({1: told(app)}, {9: told(ours)}))])[0]
    return [r for r in rows if not r[2].startswith(SIMPLE)]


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
        rows = ic.compare([(5, sides, ({1: a}, {9: b}, {4: b}))])[0]
        self.assertEqual([r[2] for r in rows], ["param arg0", '=== "ok" arg0.kind'])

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

    def test_what_a_function_gives_tests_and_throws(self):
        text = """
            LoadParam r0, 1
            LoadParam r1, 2
            GetById r2, {0}, 1, "a"
            JmpFalse L1, r2
            Throw r2
            L1:
            Ret {0}
        """
        read = {("param", "arg0")}
        said = {("test", "arg0.a"), ("throw", "arg0.a"), ("return", "arg0")}
        self.assertEqual(simple(text.format("r0")), read | said)
        # A default's own test, a closure and a sum: nothing, or a fact of its own.
        for v in ("LoadConstNull r0", "CreateClosure r0, r1, 5", "LoadParam r0, 1\nAdd r0, r0, r0"):
            self.assertEqual({f for f in simple(v + "\nRet r0") if f[0] == "return"}, set())
        self.assertEqual(simple("LoadParam r0, 1\nJmpUndefined L1, r0\nL1:"), {("param", "arg0")})

    def test_a_parameter_ours_does_not_read(self):
        app = {1: told("LoadParam r0, 1\nLoadParam r1, 2\nJmpTrue L1, r1\nL1:\nRet r0")}
        sides = ([(1, "f", Counter())], [(9, "f", Counter())])
        (one,) = ic.compare([(5, sides, (app, {9: told("LoadParam r0, 1\nRet r0")}))])[0]
        self.assertEqual(one[2:], ("param arg1", 1, "f: ours does not read it"))
        # The app loads it and does nothing with it: a default hermesc found no use for.
        idle = "LoadParam r0, 1\nLoadConstNull r1\nEq r2, r0, r1\nMov r3, r2"
        self.assertEqual(simple(idle + "\nRet r1"), set())
        self.assertEqual(simple(idle + "\nRet r3"), {("param", "arg0")})
        long = "LoadParam r0, 1\nLoadParam r5, 2\nMov r8, r5\nCallLong r1, r2, 3"
        self.assertEqual(simple(long), {("param", "arg1")})
        # A generator's wrapper: the generator reads the parameter itself in our text.
        outer = "LoadParam r2, 1\nStoreToEnvironment r1, 0, r2\nCreateGenerator r1, r1, 5\nRet r1"
        self.assertEqual(simple(outer), set())
        # `super(…)`.
        self.assertEqual(simple(long.replace("CallLong r1, r2, 3", "CallWithNewTarget r1, r2, r3, 3")), {("param", "arg1")})

    def test_the_keys_of_an_object(self):
        v96 = 'LoadParam r1, 1\nNewObject r0\nPutNewOwnByIdShort r0, r1, "b"'
        v99 = 'LoadParam r1, 1\nNewObjectWithBuffer r0, 26, 9 ; "a", "b"\nMov r2, r0\nPutOwnBySlotIdx r2, r1, {}'
        self.assertIn(("own.b", "arg0"), simple(v96))
        self.assertIn(("own.b", "arg0"), simple(v99.format(1)))
        self.assertIn(("own.a", "arg0"), simple(v99.format(0)))
        self.assertEqual(simple(v99.format(7)), {("param", "arg0")})
        # A value not known fits the app's.
        unknown = v96.replace("LoadParam r1, 1", "LoadFromEnvironment r1, r5, 1")
        self.assertEqual(simple(unknown), {("own.b", "?")})
        sides = ([(1, "f", Counter())], [(9, "f", Counter())])
        both = [{1: told(v96.replace("LoadParam r1, 1", 'LoadConstString r1, "x"'))}, {9: told(unknown)}]
        self.assertEqual(ic.compare([(5, sides, both)])[0], [])
        self.assertEqual(ic.compare([(5, sides, ({1: both[1][9]}, {9: both[0][1]}))])[0], [])
        # recompile_wrap.mjs writes an element's children its own way.
        self.assertEqual(simple(v96.replace('"b"', '"children"')), {("param", "arg0")})
        slot = "LoadParam r0, 1\nLoadParam r1, 2\nLoadConstUInt8 r2, 14\nPutByVal r0, r2, r1"
        self.assertIn(("put[14]", "arg1"), simple(slot))

    def test_an_element_is_its_type(self):
        text = """
            LoadParam r0, 1
            GetById r1, r0, 0, "{}"
            LoadParam r2, {}
            LoadParam r3, 3
            Call3 r4, r1, r0, r2, r3
        """
        self.assertEqual(does(text.format("jsxs", 2)), {("jsx", "arg1")})
        self.assertEqual(row(text.format("jsx", 2), text.format("__jsx", 2)), [])
        self.assertEqual(len(row(text.format("jsx", 2), text.format("__jsx", 3))), 1)

    def test_an_import_is_of_the_module_it_names(self):
        text = """
            LoadFromEnvironment r0, r9, 0
            LoadFromEnvironment r1, r9, 1
            Call2 r2, r0, r8, r7
            {}
            GetById r4, r1, 0, "paths"
            Call3 r5, r2, r8, r3, r4
        """
        by_index, by_id = text.format("GetByIndex r3, r1, 2"), text.format("GetByIndex r3, r1, 1")
        count = Counter({"call": 1})

        def rows(ours, deps, text=by_id):
            app, on = {5: {1: told(by_index)}}, {5: {9: told(text)}}
            ic.name_imports(app, deps)
            ic.name_imports(on, {5: [-1, ours]})
            return ic.compare([(5, ([(1, "f", count)], [(9, "f", count)]), (app[5], on[5]))])[0]

        self.assertEqual(rows(12600, {5: [7, 8, 12600]}), [])
        self.assertEqual([r[2] for r in rows(8, {5: [7, 8, 12600]})], ["call ?() - ?[12600] ?.paths"])
        # A call not printed as an import passes the id.
        for n in (12600, 8):
            own = by_id.replace("GetByIndex r3, r1, 1", f"LoadConstInt r3, {n}")
            self.assertEqual(len(rows(0, {5: [7, 8, 12600]}, own)), n == 8)
        # Some apps pass the path as written too.
        by_index = by_index.replace("Call3 r5, r2, r8, r3, r4", 'LoadConstString r6, "./x"\nCall4 r5, r2, r8, r3, r4, r6')
        self.assertEqual(rows(12600, {5: [7, 8, 12600]}), [])
        # Not known: the list is too short, or there is none.
        self.assertEqual([r[2] for r in rows(12600, {5: [7]})], ["call ?() - ?[2] ?.paths"])
        self.assertEqual([r[2] for r in rows(12600, {})], ["call ?() - ?[2] ?.paths"])

    def test_like_functions_paired_the_wrong_way_round(self):
        get = "LoadParam r0, 1\nGetById r1, r0, 0, \"{}\"\nRet r1"
        count = Counter({"get": 1})

        def rows(ours):
            """`x => x.a` is paired with the first of ours that counts the same by name."""
            sides = ([(1, "f", count)], [(8 + i, "f" if i == 0 else "g", count) for i in range(len(ours))])
            app = {1: told(get.format("a")), 2: told(get.format("b"))}
            return ic.compare([(5, sides, (app, {8 + i: told(x) for i, x in enumerate(ours)}))])[0]

        # Another of ours is the one, and the one it was paired with is another of the app's.
        self.assertEqual(rows([get.format("b"), get.format("a")]), [])
        # None is, or the one it was paired with is like none of the app's.
        self.assertEqual(len(rows([get.format("b")])), 1)
        self.assertEqual(len(rows([get.format("c"), get.format("a")])), 1)


if __name__ == "__main__":
    unittest.main()
