"""Recompile check: does our output still hold what the app's bytecode holds?

Each decompiled module is made into one plain function (recompile_wrap.mjs), compiled with the
hermesc of the bundle's own bytecode version, and disassembled. For every module, the facts its
bytecode uses are compared with the facts the recompiled module uses:

    str   names and strings, those inside object and array literals too
    re    regular expressions
    num   numbers other than small integers
    call  `name/argument count` for each call of a property or global just read
    op    whether anything throws

A fact is there or not: how often is not compared, since inlined and shared code print a
different number of times. So a swapped branch or a wrong local variable doesn't show.
Nothing is run, only compiled.

`lost` is in the app and not in ours, `new` in ours and not in the app. A lost string that is
nowhere in the module's printed text is marked `gone`: read those first. A module hermesc
refuses is reported as `refused` with its message; it isn't compared.

usage: python -I scripts/measure/recompile_check.py <bundle.hbc> <decompiled.js> --report <out.tsv>
           [--decomp <hermes-decomp>] [--hermesc <hermesc.exe>] [--work <dir>] [--jobs N]
           [--base <earlier report.tsv>]    list only the rows that report lacks
           [--losses <rows.tsv>]            the gone and refused rows, as recompile_losses.sh reads them

hermesc is --hermesc, else $HERMESC_V<version>, else beside $HERMES_VM_V<version>, else
C:/src/hermes-v<version>/build/bin/Release/hermesc.exe. Making it: docs/plan_guides/06_write/
reference/HARNESSES_AND_HISTORY.md.
"""

import argparse
import concurrent.futures as cf
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict

HERE = os.path.dirname(os.path.abspath(__file__))
BATCH = 200

# What Babel, Metro, hermesc and our printer spell differently for the same code: IDIOM on
# either side, IDIOM_NEW only where ours has it (what hermesc adds for a class or a spread, a
# prototype-less object, the loader read off the global), IDIOM_LOST only where the app has it
# (messages of helpers we print as syntax).
IDIOM_TEXT = """
    __esModule defineProperty value Object exports HermesInternal concat prototype apply jsx jsxs
    enumerable children get set configurable writable keys forEach default hasOwnProperty call
    createElement assign length globalThis Fragment @@iterator next return done raw __load
    __exports __deps require global function object string number boolean undefined symbol bigint
    module
"""
IDIOM = set(IDIOM_TEXT.split())
IDIOM_NEW = {
    "create", "getPrototypeOf", "construct", "Reflect", "Symbol", "iterator", "__r",
    "TypeError", "slice", "push",
    "Derived constructors may only return an object or undefined.",
}
IDIOM_LOST = {"Trying to call a non-function", "self"}
ESCAPE = re.compile(r"\\(u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|.)", re.DOTALL)
SHORT = {"n": "\n", "t": "\t", "r": "\r", "b": "\b", "f": "\f", "v": "\v", "0": "\0"}
LITERAL = re.compile(r'"((?:[^"\\]|\\.)*)"')
NUMBER = re.compile(r"LoadConst(?:Int|Double)\w* r\d+, (\S+)")
READ = re.compile(r'(?:Try)?GetById\w* (r\d+), (r\d+), .*?"((?:[^"\\]|\\.)*)"')
CALL = re.compile(r"(?:Call|Construct)(\w*) r\d+, (r\d+)(.*)")
WRITES = re.compile(r"\w+ (r\d+)\b")


def unescape(s):
    return ESCAPE.sub(
        lambda m: chr(int(m[1][1:], 16)) if len(m[1]) > 1 else SHORT.get(m[1], m[1]), s
    )


def call_fact(m, held):
    name = held.get(m[2])
    if name is None:
        return None
    # `f.call(self, x)`: a call of `f` with one argument.
    through = name.startswith("call of ")
    name = name.removeprefix("call of ")
    if name in IDIOM:
        return None
    form, rest = m[1], m[3]
    if form in ("1", "2", "3", "4"):
        count = int(form) - 1
    else:
        n = re.match(r", (\d+)", rest)
        if not n:
            return None
        count = int(n[1]) - 1
    count -= through
    return ("call", f"{name}/{count}") if count >= 0 else None


def facts(lines, root):
    """Facts per module: each function's own, summed over the module that creates it."""
    own = defaultdict(Counter)
    parent, module = {}, {}
    cur, held = None, {}
    for line in lines:
        if line.startswith("function "):
            cur = int(line.split()[1].rstrip(":"))
            held = {}
            r = root(cur, line)
            if r is not None:
                module[cur] = r
            continue
        line = line.strip()
        if cur is None or not line:
            continue
        op = line.split(None, 1)[0]
        if op.endswith(":"):
            held = {}
            continue
        c = own[cur]
        if op.startswith("Create") and re.search("Closure|Generator|Class", op):
            ids = re.findall(r", (\d+)\b", line)
            if ids:
                parent.setdefault(int(ids[-1]), cur)
        if op == "Throw":
            c[("op", "throw")] += 1
        if op.startswith("CreateRegExp"):
            c[("re", (LITERAL.findall(line) or [""])[0])] += 1
        elif '"' in line and op != "DeclareGlobalVar":
            for x in LITERAL.findall(line):
                c[("str", unescape(x))] += 1
        m = NUMBER.match(line)
        if m:
            c[("num", m[1])] += 1
        m = CALL.match(line)
        if m:
            f = call_fact(m, held)
            if f:
                c[f] += 1
        m = READ.match(line)
        w = WRITES.match(line)
        if m:
            name = unescape(m[3])
            of = held.get(m[2])
            held[m[1]] = f"call of {of}" if name == "call" and of else name
        elif w:
            held.pop(w[1], None)
    out = defaultdict(Counter)
    for f, c in own.items():
        seen = set()
        while f is not None and f not in module and f not in seen:
            seen.add(f)
            f = parent.get(f)
        if f in module:
            out[module[f]] += c
    return out


def run(cmd):
    return subprocess.run(
        cmd, check=False, capture_output=True, text=True, encoding="utf-8", errors="replace",
        stdin=subprocess.DEVNULL,
    )


def disassemble(decomp, hbc, out):
    r = run([decomp, "disasm", "--literals", hbc, "-o", out])
    if r.returncode:
        sys.exit(f"recompile_check: disasm of {hbc} failed: {r.stderr[-400:]}")


def wrapped_root(_, line):
    m = re.search(r'\("__m_(\d+)"\)', line)
    return int(m[1]) if m else None


def at_line(part, line):
    """Which of the texts written one after another holds this line."""
    for i, (_, text) in enumerate(part):
        line -= text.count("\n")
        if line <= 0:
            return i
    return None


def compile_batch(args):
    """Compile one batch without the modules hermesc refuses.

    The error's line says which module that is; halving is for an error without one.
    """
    decomp, hermesc, work, index = args
    with open(f"{work}/w{index}.json", encoding="utf-8") as f:
        modules = json.load(f)
    found, refused = {}, []

    def go(tag, part):
        js, hbc, dis = (f"{work}/{tag}.{x}" for x in ("js", "hbc", "dis"))
        with open(js, "w", encoding="utf-8", newline="\n") as f:
            f.write("".join(text for _, text in part))
        r = run([hermesc, "-O", "-w", "-emit-binary", "-out", hbc, js])
        if r.returncode == 0:
            disassemble(decomp, hbc, dis)
            with open(dis, encoding="utf-8", errors="replace") as f:
                found.update(facts(f, wrapped_root))
            for x in (js, hbc, dis):
                os.remove(x)
            return
        m = re.search(r":(\d+):\d+: error: (.*)", r.stderr)
        bad = 0 if len(part) == 1 else at_line(part, int(m[1])) if m else None
        if bad is not None:
            refused.append((part[bad][0], (m[2] if m else f"exit {r.returncode}")[:120]))
            rest = part[:bad] + part[bad + 1 :]
            if rest:
                go(tag + "r", rest)
        else:
            half = len(part) // 2
            go(tag + "a", part[:half])
            go(tag + "b", part[half:])

    go(f"b{index}", modules)
    return found, refused


def known(kind, x, side):
    name = x.rsplit("/", 1)[0] if kind == "call" else x
    return name in IDIOM or name in side


def find_hermesc(version):
    given = os.environ.get(f"HERMESC_V{version}")
    vm = os.environ.get(f"HERMES_VM_V{version}")
    beside = os.path.join(os.path.dirname(vm), "hermesc.exe") if vm else None
    for path in (given, beside, f"C:/src/hermes-v{version}/build/bin/Release/hermesc.exe"):
        if path and os.path.exists(path):
            return path
    sys.exit(f"recompile_check: no hermesc for bytecode v{version}; pass --hermesc")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("bundle")
    ap.add_argument("js")
    ap.add_argument("--report", required=True)
    ap.add_argument("--decomp", default=os.path.join(HERE, "../../target/release/hermes-decomp.exe"))
    ap.add_argument("--hermesc")
    ap.add_argument("--work")
    ap.add_argument("--jobs", type=int, default=6)
    ap.add_argument("--base")
    ap.add_argument("--losses", help="write the gone and refused rows here, for recompile_losses.sh")
    a = ap.parse_args()

    with open(a.bundle, "rb") as f:
        version = struct.unpack("<I", f.read(12)[8:])[0]
    hermesc = a.hermesc or find_hermesc(version)
    hold = None
    if not a.work:
        hold = tempfile.TemporaryDirectory(prefix="recompile_")
        a.work = hold.name
    os.makedirs(a.work, exist_ok=True)

    r = run([a.decomp, "modules", "--json", a.bundle])
    if r.returncode:
        sys.exit(f"recompile_check: modules failed: {r.stderr[-400:]}")
    modules = json.loads(r.stdout[r.stdout.index("{"):])["modules"]
    factory = {m["function_id"]: m["module_id"] for m in modules}

    lower = ["--lower"] if version < 98 else []
    wrap = [os.path.join(HERE, "recompile_wrap.mjs"), a.js, a.work, str(BATCH), *lower]
    r = run(["node", "--max-old-space-size=8192", *wrap])
    if r.returncode:
        sys.exit(f"recompile_check: wrap failed: {r.stderr[-800:]}")
    with open(f"{a.work}/wrap.json", encoding="utf-8") as f:
        wrapped = json.load(f)

    def original():
        dis = f"{a.work}/app.dis"
        disassemble(a.decomp, a.bundle, dis)
        with open(dis, encoding="utf-8", errors="replace") as f:
            return facts(f, lambda i, _: factory.get(i))

    ours, refused = {}, [(m, f"wrap: {e}") for m, e in wrapped["failed"]]
    work = [(a.decomp, hermesc, a.work, i) for i in range(wrapped["batches"])]
    with cf.ProcessPoolExecutor(a.jobs) as pool:
        batches = pool.map(compile_batch, work)
        app = original()
        for found, bad in batches:
            ours.update(found)
            refused += bad

    with open(a.js, encoding="utf-8", errors="replace") as f:
        parts = re.split(r"(?m)^(?=// === Module \d+)", f.read())[1:]
    printed = {int(re.match(r"// === Module (\d+)", p)[1]): p for p in parts}
    rows = [("refused", m, "-", e, "") for m, e in refused]
    compared = sorted(app.keys() & ours.keys())
    clean = 0
    for m in compared:
        text = plain = None
        before = len(rows)
        for kind, x in sorted(app[m].keys() - ours[m].keys()):
            if known(kind, x, IDIOM_LOST):
                continue
            where = ""
            if kind in ("str", "re"):
                if text is None:
                    text = printed[m]
                    plain = unescape(text)
                where = "" if x in text or x in plain else "gone"
            rows.append(("lost", m, kind, x, where))
        rows += [
            ("new", m, kind, x, "")
            for kind, x in sorted(ours[m].keys() - app[m].keys())
            if not known(kind, x, IDIOM_NEW)
        ]
        clean += len(rows) == before

    lines = ["\t".join((s, str(m), k, repr(x[:200]), w)) for s, m, k, x, w in rows]
    with open(a.report, "w", encoding="utf-8", newline="\n") as f:
        f.writelines(x + "\n" for x in lines)

    if a.losses:
        lost = sorted({
            (str(m), "refused" if s == "refused" else k, repr(x[:200]))
            for s, m, k, x, w in rows if w or s == "refused"
        })
        with open(a.losses, "w", encoding="utf-8", newline="\n") as f:
            f.writelines("\t".join((*r, "1")) + "\n" for r in lost)

    count = Counter((s, k) for s, _, k, _, _ in rows)
    gone = [r for r in rows if r[4]]
    print(f"v{version}: {wrapped['modules']} modules, {len(compared)} compared, {len(refused)} refused, "
          f"{clean} hold the same facts")
    for side in ("lost", "new"):
        print(f"  {side}: " + ", ".join(f"{k} {n}" for (s, k), n in sorted(count.items()) if s == side))
    print(f"  gone from the text: {len(gone)} in {len({r[1] for r in gone})} modules")
    if a.base:
        with open(a.base, encoding="utf-8") as f:
            old = set(f.read().splitlines())
        added = [x for x in lines if x not in old]
        print(f"  not in {a.base}: {len(added)} rows, {len(old - set(lines))} of its rows gone")
        for x in added[:60]:
            print("  +", x)
    if hold:
        hold.cleanup()


if __name__ == "__main__":
    main()
