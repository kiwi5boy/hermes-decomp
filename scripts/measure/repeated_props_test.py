"""const_assign.mjs counts props left behind an element that was given them, when that makes
a call run twice, and nothing else that looks alike.

usage: python -I scripts/measure/repeated_props_test.py        (gates.sh runs it with the tests)
"""
import json
import os
import subprocess
import tempfile
import unittest

CHECK = os.path.join(os.path.dirname(os.path.abspath(__file__)), "const_assign.mjs")


def repeated(body):
    with tempfile.TemporaryDirectory() as folder:
        path = os.path.join(folder, "out.js")
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write("// === Module 1: a ===\nfunction F(k) { " + body + " }\n")
        ran = subprocess.run(["node", CHECK, path], capture_output=True, text=True, check=True)
    counts = json.loads(ran.stdout)
    assert counts["unparsedChunks"] == 0, body
    return counts["repeatedProps"]


class RepeatedProps(unittest.TestCase):
    def test_props_left_behind(self):
        for body in (
            "({ x: 1, y: f(k) }); return <V x={1} y={f(k)} />;",
            "const o = { on: true, children: f(k) }; return <V on>{f(k)}</V>;",
            "const o = { y: f(k) }; return jsx(k, { y: f(k) }, k);",
            "const o = { y: f(k) }; const items = [k]; return <V y={f(k)}>{items}</V>;",
        ):
            self.assertEqual(repeated(body), 1, body)

    def test_others(self):
        for body in (
            # Read: the app builds two alike.
            "const o = { y: f(k) }; use(o); return <V y={f(k)} />;",
            # The call is inside a function: nothing runs twice.
            "({ y: () => f(k) }); return <V y={() => f(k)} />;",
            # No call.
            "({ y: k }); return <V y={k} />;",
            # Other props.
            "const o = { style: k.a, y: f(k) }; return <V style={k.b} y={f(k)} />;",
        ):
            self.assertEqual(repeated(body), 0, body)


if __name__ == "__main__":
    unittest.main()
