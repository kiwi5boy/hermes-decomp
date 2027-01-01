"""Tests of work_check.py's calls in a `try`, on small listings of `disasm --tries`."""

import os
import pickle
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import work_check as wc

CALL = "  Call1 r0, r1, r2"
# `try { a(); b(); } catch … c();`, and with the last one inside.
APP = ["; in 1 try", CALL, CALL, "; in 0 try", CALL]
INSIDE = ["; in 1 try", CALL, CALL, CALL, "; in 0 try"]


def listing(*bodies, names=None):
    out = []
    for i, body in enumerate(bodies):
        name = (names or {}).get(i)
        out += [f'function {i} ("{name}"):' if name else f"function {i}:", *(x if x[0] == " " else "  " + x for x in body), ""]
    return wc.functions(out, lambda i, _: 7)[7]


def rows(app, ours, apart=None):
    found, _ = wc.compare([(7, app, ours, apart or ours)])
    return [(r[1], r[4], r[5]) for r in found if r[3] == wc.IN_A_TRY]


class CallsInATry(unittest.TestCase):
    def test_a_call_moved_in(self):
        self.assertEqual(rows(listing(APP), listing(INSIDE)), [(0, 2, 3)])

    def test_a_call_moved_out(self):
        self.assertEqual(rows(listing(INSIDE), listing(APP)), [(0, 3, 2)])

    def test_the_same_is_no_row(self):
        self.assertEqual(rows(listing(APP), listing(APP)), [])

    def test_a_call_made_once_more_is_not_moved(self):
        self.assertEqual(wc.moved({0: 1, 1: 2}, {0: 1, 1: 3}), 0)
        self.assertEqual(wc.moved({0: 2, 1: 2}, {0: 1, 1: 2}), 0)

    def test_from_an_outer_try_to_an_inner(self):
        self.assertEqual(wc.moved({1: 2, 2: 1}, {1: 1, 2: 2}), 1)

    def test_either_compile_will_do(self):
        self.assertEqual(rows(listing(APP), listing(INSIDE), listing(APP)), [])

    def test_of_two_alike_each_gets_its_own(self):
        self.assertEqual(rows(listing(APP, INSIDE), listing(INSIDE, APP)), [])
        self.assertEqual(rows(listing(APP, INSIDE), listing(INSIDE, INSIDE)), [(0, 2, 3)])

    def test_a_function_without_a_try_ends_the_one_before(self):
        self.assertEqual(listing(["; in 1 try", CALL], [CALL])[1][2].deep, {0: 1})

    def test_what_runs_on_a_return_of_a_generator_is_left_out(self):
        on = ["ResumeGenerator r0, r4", "JmpTrueLong L9, r4", CALL]
        side = ["L9:", "; in 1 try", CALL, "; in 0 try", CALL, "Ret r0"]
        self.assertEqual(listing([*on, "Ret r0", *side])[0][2].deep, {0: 1})
        # Not where the code goes there as well.
        self.assertEqual(listing([*on, "Jmp L9", *side])[0][2].deep, {0: 2, 1: 1})
        # Nor behind another test of the same register.
        self.assertEqual(listing(["JmpTrue L9, r4", CALL, "Ret r0", *side])[0][2].deep, {0: 2, 1: 1})

    def test_a_return_side_the_jump_falls_through_to_is_left_out(self):
        side = ["; in 1 try", CALL, "Ret r0"]
        on = ["L9:", "; in 0 try", CALL, "Ret r0"]
        resume = ["ResumeGenerator r0, r4", "JmpFalseLong L9, r4"]
        self.assertEqual(listing([*resume, *side, *on])[0][2].deep, {0: 1})
        # Any other test of false has both ways in the source.
        self.assertEqual(listing(["JmpFalse L9, r4", *side, *on])[0][2].deep, {0: 1, 1: 1})

    def test_the_depths_cross_to_another_process(self):
        c = listing(APP)[0][2]
        self.assertEqual(pickle.loads(pickle.dumps(c)).deep, c.deep)


if __name__ == "__main__":
    unittest.main()
