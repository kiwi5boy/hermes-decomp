"""Recompile check: does our output still hold what the app's bytecode holds?

Each decompiled module is made into one plain function (recompile_wrap.mjs), compiled with the
hermesc of the bundle's own bytecode version, and disassembled. For every module, the facts its
bytecode uses are compared with the facts the recompiled module uses:

    str   names and strings, those inside object and array literals too
    re    regular expressions
    num   numbers other than small integers
    call  `name/argument count` for each call of a property or global just read
    op    whether anything throws

--order writes the straight-line stretches of code that hold the same calls, stores and reads
as the app's, but in another order (`Block`): a call printed on the wrong side of a store or of
another call. Two functions that both sides have by name are never compared with each other.
`effect` rows are about calls and stores; a `read` row moved only a property read
past a call, which matters when the call changes that property.

A fact is there or not: how often is not compared, since inlined and shared code print a
different number of times. So a swapped branch or a wrong local variable doesn't show.
Nothing is run, only compiled.

`lost` is in the app and not in ours, `new` in ours and not in the app. A lost string that is
nowhere in the module's printed text is marked `gone`: read those first. The path Metro passes
`require` after the module (`require(deps[3], "./utils")`) is left out where the bytecode uses the
string for nothing else (`only_paths`): we print the import without it. A module hermesc
refuses is reported as `refused` with its message; it isn't compared.

usage: python -I scripts/measure/recompile_check.py <bundle.hbc> <decompiled.js> --report <out.tsv>
           [--decomp <hermes-decomp>] [--hermesc <hermesc.exe>] [--work <dir>] [--jobs N]
           [--base <earlier report.tsv>]    list only the rows that report lacks
           [--order <rows.tsv>]             the stretches in another order, and how many were comparable
           [--counts <rows.tsv>]            also what work_check.py counts, from the same compile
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
sys.path.insert(0, HERE)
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
# What Babel's `_createClass(X, [{ key: "m", value }])` and its `super` spell, where the module
# now prints `class X extends Y`.
CLASS_LOST = {"key", "constructor"}
CLASS = re.compile(r"^\s*(?:export (?:default )?)?class \w[\w$]*(?: extends .*)? \{$", re.MULTILINE)
ESCAPE = re.compile(r"\\(u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|.)", re.DOTALL)
SHORT = {"n": "\n", "t": "\t", "r": "\r", "b": "\b", "f": "\f", "v": "\v", "0": "\0"}
LITERAL = re.compile(r'"((?:[^"\\]|\\.)*)"')
NUMBER = re.compile(r"LoadConst(?:Int|Double)\w* r\d+, (\S+)")
READ = re.compile(r'(?:Try)?GetById\w* (r\d+), (r\d+), .*?"((?:[^"\\]|\\.)*)"')
CALL = re.compile(r"(?:Call|Construct)(\w*) r\d+, (r\d+)(.*)")
WRITES = re.compile(r"\w+ (r\d+)\b")
STORE = re.compile(r"Store(?:NP)?ToEnvironmentL? r\d+, \d+, (r\d+)")
PUT = re.compile(r'(?:Try)?(Put|Del)ById\w* (r\d+), (?:r\d+, )?.*?"((?:[^"\\]|\\.)*)"')
FUNCTION = re.compile(r'function \d+ \("(.*)"\)')
LABEL = re.compile(r"L\d+:")
TARGET = re.compile(r"\bL\d+\b")
HIDDEN_JUMP = re.compile(r"\w*Switch\w*Imm|SaveGen|ResumeGen|StartGen")
CONST = re.compile(r"LoadConst(\w+) r\d+(?:, (.*))?")
ENDS = re.compile(r"J|Ret|Throw$|Switch|Catch|SaveGen|ResumeGen|StartGen")


def unescape(s):
    return ESCAPE.sub(
        lambda m: chr(int(m[1][1:], 16)) if len(m[1]) > 1 else SHORT.get(m[1], m[1]), s
    )


class Names:
    """The name each register was last read by, for the calls of `Block`.

    At a label a register keeps its name when every way there gives it the same one:
    `t = a.f; if (c) { … } t(x)` is a call of `f`. A register written between a label and
    a jump back to it loses its name there. A handler starts with none, and so does every
    label of a function with a jump table or a generator's states: the disassembly does not
    say where those lead.
    """

    def __init__(self, lines):
        self.held, self.reached = {}, True
        self.waiting, self.looped = {}, defaultdict(set)
        self.unknown = any(HIDDEN_JUMP.match(x) for x in lines)
        if self.unknown:
            return
        at = {x.split(":")[0]: i for i, x in enumerate(lines) if LABEL.match(x)}
        for i, x in enumerate(lines):
            if x.startswith("J"):
                for label in TARGET.findall(x):
                    if at.get(label, i) < i:
                        self.looped[label].update(
                            w[1] for w in map(WRITES.match, lines[at[label]:i]) if w
                        )

    def label(self, label):
        ways = self.waiting.pop(label, [])
        if self.reached:
            ways.append(self.held)
        self.reached = True
        self.held = {}
        if ways and not self.unknown:
            first, *rest = ways
            self.held = {
                r: n for r, n in first.items()
                if r not in self.looped[label] and all(w.get(r) == n for w in rest)
            }

    def step(self, op, line):
        if op == "Catch":
            self.held = {}
        elif op.startswith("J"):
            for label in TARGET.findall(line):
                self.waiting.setdefault(label, []).append(dict(self.held))
            self.reached = op not in ("Jmp", "JmpLong")
        elif op in ("Ret", "Throw"):
            self.reached = False
        m, w = READ.match(line), WRITES.match(line)
        if m:
            of, name = self.held.get(m[2]), unescape(m[3])
            self.held[m[1]] = f"call of {of}" if name == "call" and of else name
        elif w and not op.startswith("J"):
            self.held.pop(w[1], None)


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


class Block:
    """The calls, stores and reads of one straight-line stretch, in order.

    Between two calls a store and a read of different names can swap, so each gap between
    calls is a bag. What hermesc or our printer places freely is left out: a store of
    `undefined`, a closure or a parameter (declarations and prologues), object literals,
    reads off the global object.

    `undefined` is the function's registers that last got `undefined`: hermesc loads it once and
    fills the slots of every later scope from there, often right after an unrelated call.
    """

    def __init__(self, undefined):
        self.calls, self.gaps, self.undefined = [], [[]], undefined
        self.value = dict.fromkeys(undefined, "")

    def step(self, op, line, held):
        m = STORE.match(line)
        if m:
            what = self.value.get(m[1], "?")
            if what:
                self.gaps[-1].append(f"store {what}")
            return
        m = PUT.match(line)
        if m:
            self.gaps[-1].append(f"{m[1].lower()} .{m[3]}")
            return
        m = CALL.match(line)
        w = WRITES.match(line)
        reg = w[1] if w else None
        if op == "LoadConstUndefined":
            self.undefined.add(reg)
        else:
            self.undefined.discard(reg)
        if m and not op.startswith("CallBuiltin"):
            f = call_fact(m, held)
            count = m[1] if m[1] in ("1", "2", "3", "4") else (re.findall(r", (\d+)", m[3]) or "?")[0]
            name = f[1] if f else f"{held.get(m[2], '?')}#{count}"
            if op.startswith("Construct"):
                name = "new " + name
            self.calls.append(name)
            self.gaps.append([])
            self.value[reg] = "the result of " + name
            return
        m = READ.match(line)
        if m:
            name = unescape(m[3])
            if self.value.get(m[2]) != "global" and name not in IDIOM:
                self.gaps[-1].append(f"read .{name}")
            self.value[reg] = "." + name
        elif op == "GetGlobalObject":
            self.value[reg] = "global"
        elif op.startswith("LoadConst"):
            m = CONST.match(line)
            self.value[reg] = "" if m[1] == "Undefined" else m[2] or m[1].lower()
        elif re.match("Create.*Closure|LoadParam", op):
            self.value[reg] = ""
        elif reg:
            self.value.pop(reg, None)

    def end(self):
        """`(events in order, with each gap sorted)`, or None with nothing to compare."""
        if not self.calls or len(self.calls) + sum(map(len, self.gaps)) < 2:
            return None
        out = []
        for i, gap in enumerate(self.gaps):
            out += sorted(gap)
            if i < len(self.calls):
                out.append("call " + self.calls[i])
        return tuple(out)


def two_functions(a, b, named):
    """Whether the functions named in `a` and in `b` are different ones, both on both sides.

    `renderIOS` calls what `renderAndroid` does the other way round: each has its own
    counterpart to be compared with. One without a name, or missing on a side, may have been
    inlined into the other.
    """
    return not a & b and all(x and x in named[1] for x in a) and all(x and x in named[0] for x in b)


def reordered(app, ours, named):
    """The stretches of two modules with the same events in another order.

    `app` and `ours` are `(events, function name, its number)`, `named` each side's function names.
    A row is `(kind, function, the app's order, ours)`, one for each of the app's stretches.
    """
    def effects(seq):
        return tuple(e for e in seq if not e.startswith("read "))

    rows, same = [], 0
    for kind, view in (("effect", effects), ("read", lambda s: s)):
        by_key = [defaultdict(lambda: defaultdict(set)), defaultdict(lambda: defaultdict(set))]
        for side, blocks in zip(by_key, (app, ours), strict=True):
            for seq, name, _ in blocks:
                seq = view(seq)
                if len(seq) > 1:
                    side[tuple(sorted(seq))][seq].add(name)
        both = by_key[0].keys() & by_key[1].keys()
        same += len(both) if kind == "effect" else 0
        for k in sorted(both):
            x, y = by_key[0][k], by_key[1][k]
            for a in sorted(x.keys() - y.keys()):
                others = [b for b in y.keys() - x.keys() if not two_functions(x[a], y[b], named)]
                if not others:
                    continue
                # One in the same function is likelier its counterpart.
                b = min(others, key=lambda b: (not x[a] & y[b], b))
                if kind == "read" and effects(a) != effects(b):
                    continue
                where = ", ".join(sorted({n or f"F{f}" for s, n, f in app if view(s) == a}))
                rows.append((kind, where, "; ".join(a), "; ".join(b)))
    return rows, same, len({tuple(sorted(effects(s))) for s, *_ in app if len(effects(s)) > 1})


def function_lines(lines):
    """Each function's header and its lines, stripped, without the empty ones and `; in 1 try`."""
    head, body = None, []
    for line in lines:
        if line.startswith("function "):
            if head:
                yield head, body
            head, body = line, []
        elif head and (line := line.strip()) and line[0] != ";":
            body.append(line)
    if head:
        yield head, body


def facts(lines, root):
    """Facts per module: each function's own, summed over the module that creates it."""
    own = defaultdict(Counter)
    parent, module = {}, {}
    cur, held, name = None, {}, ""
    undefined = set()
    block = Block(undefined)

    def close():
        seq = block.end()
        if seq and cur is not None:
            own[cur][("order", (seq, name, cur))] += 1
        return Block(undefined)

    for head, body in function_lines(lines):
        undefined = set()
        block = Block(undefined)
        cur, held = int(head.split()[1].rstrip(":")), {}
        names = Names(body)
        # `?anon_0_f` is the machine of an unnamed async function.
        m = FUNCTION.match(head)
        name = m[1] if m and not m[1].startswith("?") else ""
        own[cur][("named", name)] += 1
        r = root(cur, head)
        if r is not None:
            module[cur] = r
        for line in body:
            op = line.split(None, 1)[0]
            if op.endswith(":"):
                block = close()
                held = {}
                names.label(op[:-1])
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
            block.step(op, line, names.held)
            names.step(op, line)
            if ENDS.match(op):
                block = close()
            m = CALL.match(line)
            if m:
                f = call_fact(m, held)
                if f:
                    c[f] += 1
            m = READ.match(line)
            w = WRITES.match(line)
            if m:
                read = unescape(m[3])
                of = held.get(m[2])
                held[m[1]] = f"call of {of}" if read == "call" and of else read
            elif w:
                held.pop(w[1], None)
        close()
    out = defaultdict(Counter)
    for f, c in own.items():
        seen = set()
        while f is not None and f not in module and f not in seen:
            seen.add(f)
            f = parent.get(f)
        if f in module:
            out[module[f]] += c
    return out


def only_a_path(code, at, reg):
    """Whether the string loaded into `reg` just before `code[at]` only ever is the last argument
    of `require(deps[N], string)`, on every way on from there."""
    labels = {s[:-1]: i for i, s in enumerate(code) if s.endswith(":")}
    todo, seen, calls = [(at, reg)], set(), 0
    while todo:
        i, r = todo.pop()
        if i >= len(code) or (i, r) in seen:
            continue
        seen.add((i, r))
        op, _, rest = LITERAL.sub('""', code[i]).partition(" ")
        if op.endswith(":"):
            todo.append((i + 1, r))
            continue
        regs = re.findall(r"\br\d+\b", rest)
        writes = not re.match("J|Store|Put|Ret|Throw|Define|Switch|String", op)
        if r in (regs[1:] if writes else regs):
            if op == "Mov":
                todo.append((i + 1, regs[0]))
            elif op == "Call3" and regs[4:] == [r] and r not in regs[1:4]:
                # The module: the last thing written to that register is `deps[N]`.
                before = (x for x in reversed(code[:i]) if re.match(rf"\w+ {regs[3]}\b", x))
                if not next(before, "").startswith("GetByIndex"):
                    return False
                calls += 1
            else:
                return False
        todo += [(labels[x], r) for x in re.findall(r"\bL\d+\b", rest) if x in labels]
        if not (writes and regs[:1] == [r]) and op not in ("Ret", "Throw", "Jmp", "JmpLong"):
            todo.append((i + 1, r))
    return calls > 0


def only_paths(lines, factory, wanted):
    """Of `wanted` (string: modules), the (module, string) pairs that are only require's path."""
    parent, uses, cur, code = {}, [], None, []

    def close():
        for i, s in enumerate(code):
            for x in map(unescape, LITERAL.findall(s)) if '"' in s else ():
                if x in wanted:
                    m = re.match(r"LoadConstString\w* (r\d+), ", s)
                    uses.append((cur, x, bool(m) and only_a_path(code, i + 1, m[1])))

    for line in lines:
        if line.startswith("function "):
            close()
            cur, code = int(line.split()[1].rstrip(":")), []
        elif cur is not None and (s := line.strip()) and s[0] != ";":
            code.append(s)
            if re.match(r"Create\w*(?:Closure|Generator|Class)", s):
                ids = re.findall(r", (\d+)\b", s)
                if ids:
                    parent.setdefault(int(ids[-1]), cur)
    close()
    found = defaultdict(list)
    for f, x, ok in uses:
        seen = set()
        while f is not None and f not in factory and f not in seen:
            seen.add(f)
            f = parent.get(f)
        if factory.get(f) in wanted[x]:
            found[factory[f], x].append(ok)
    return {k for k, v in found.items() if all(v)}


def run(cmd):
    return subprocess.run(
        cmd, check=False, capture_output=True, text=True, encoding="utf-8", errors="replace",
        stdin=subprocess.DEVNULL,
    )


def disassemble(decomp, hbc, out):
    r = run([decomp, "disasm", "--literals", "--tries", hbc, "-o", out])
    if r.returncode:
        sys.exit(f"recompile_check: disasm of {hbc} failed: {r.stderr[-400:]}")


def wrapped_root(_, line):
    m = re.search(r'\("__m_(n?\d+)"\)', line)
    return int(m[1].replace("n", "-")) if m else None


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
    decomp, hermesc, work, index, counts, inputs = args
    with open(f"{work}/w{index}.json", encoding="utf-8") as f:
        modules = json.load(f)
    found, refused, does = {}, [], {}
    on = {}
    if counts:
        import work_check
    if inputs:
        import input_check

    def go(tag, part):
        js, hbc, dis = (f"{work}/{tag}.{x}" for x in ("js", "hbc", "dis"))
        with open(js, "w", encoding="utf-8", newline="\n") as f:
            f.write("".join(text for _, text in part))
        r = run([hermesc, "-O", "-w", "-emit-binary", "-out", hbc, js])
        if r.returncode == 0:
            disassemble(decomp, hbc, dis)
            with open(dis, encoding="utf-8", errors="replace") as f:
                lines = f.readlines()
            # An element is made by `jsx` in the app; only input_check.py needs to tell ours apart.
            plain = [x.replace('"__jsx"', '"jsx"') for x in lines]
            found.update(facts(plain, wrapped_root))
            if counts:
                did = work_check.functions(plain, wrapped_root)
                does.update(did)
            if inputs:
                on.update(input_check.functions(lines, input_check.modules_of(did)))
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
    return found, refused, does, on


def compile_apart(args):
    """The same batch without hermesc's inlining, for the counts: what each function does, and on what."""
    import work_check

    on = {}
    return work_check.compiled(args, "c", ["-fno-inline"], on if args[5] else None), on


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


def open_app(decomp, bundle, dis):
    """The app's disassembly, written to `dis`, and which module each factory makes."""
    r = run([decomp, "modules", "--ids", "--json", bundle])
    if r.returncode:
        sys.exit(f"recompile_check: modules failed: {r.stderr[-400:]}")
    modules = json.loads(r.stdout[r.stdout.index("{"):])["modules"]
    factory = {m["function_id"]: m["module_id"] for m in modules}
    disassemble(decomp, bundle, dis)
    return factory


def app_facts(dis, factory):
    with open(dis, encoding="utf-8", errors="replace") as f:
        return facts(f, lambda i, _: factory.get(i))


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
    ap.add_argument("--order", help="write the stretches of code in another order here")
    ap.add_argument("--counts", help="write the rows of work_counts.sh here (work_check.py)")
    ap.add_argument("--inputs", help="with --counts, write the rows of inputs.sh here (input_check.py)")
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

    lower = ["--lower"] if version < 98 else []
    wrap = [os.path.join(HERE, "recompile_wrap.mjs"), a.js, a.work, str(BATCH), *lower]
    ours, does, apart = {}, {}, {}
    on, apart_on = {}, {}
    if a.inputs and not a.counts:
        ap.error("--inputs needs --counts")
    app_dis = f"{a.work}/app.dis"
    counted = worked_on = None
    with cf.ProcessPoolExecutor(a.jobs) as pool:
        opened = pool.submit(open_app, a.decomp, a.bundle, app_dis)
        r = run(["node", "--max-old-space-size=8192", *wrap])
        if r.returncode:
            sys.exit(f"recompile_check: wrap failed: {r.stderr[-800:]}")
        with open(f"{a.work}/wrap.json", encoding="utf-8") as f:
            wrapped = json.load(f)
        refused = [(m, f"wrap: {e}") for m, e in wrapped["failed"]]
        factory = opened.result()
        original = pool.submit(app_facts, app_dis, factory)
        if a.counts:
            import work_check
            app_does = pool.submit(work_check.app_functions, app_dis, factory)
        work = [(a.decomp, hermesc, a.work, i, bool(a.counts), bool(a.inputs)) for i in range(wrapped["batches"])]
        batches = pool.map(compile_batch, work)
        plain = pool.map(compile_apart, work) if a.counts else []
        if a.inputs:
            import input_check
            import loader_check

            app_does = app_does.result()
            modules = input_check.modules_of(app_does)
            pieces = [pool.submit(input_check.app_functions, x, modules) for x in input_check.app_pieces(app_dis, 4 * a.jobs)]
        elif a.counts:
            app_does = app_does.result()
        for found, bad, did, worked in batches:
            ours.update(found)
            refused += bad
            does.update(did)
            on.update(worked)
        for did, worked in plain:
            apart.update(did)
            apart_on.update(worked)
        app = original.result()
        if a.counts:
            parts = work_check.compared(app_does, does, apart)
            counted = work_check.write_counts(a.counts, *work_check.gather(pool.map(work_check.compare, parts)))
        if a.inputs:
            app_on = {}
            for piece in pieces:
                for m, fs in piece.result().items():
                    app_on.setdefault(m, {}).update(fs)
            registered = loader_check.registrations(loader_check.read_functions(app_dis, last=0).get(0, ()))
            input_check.name_imports(app_on, loader_check.dependencies(a.bundle, registered) or {})
            imports = {int(m): ids for m, ids in wrapped["imports"].items()}
            input_check.name_imports(on, imports)
            input_check.name_imports(apart_on, imports)
            parts = input_check.parts(app_does, does, apart, (app_on, on, apart_on))
            rows, n = work_check.gather(pool.map(input_check.compare, parts))
            work_check.write(a.inputs, sorted(rows))
            worked_on = input_check.summed(rows, n)

    with open(a.js, encoding="utf-8", errors="replace") as f:
        parts = re.split(r"(?m)^(?=// === Module -?\d+)", f.read())[1:]
    printed = {int(re.match(r"// === Module (-?\d+)", p)[1]): p for p in parts}
    rows = [("refused", m, "-", e, "") for m, e in refused]
    compared = sorted(app.keys() & ours.keys())
    clean = 0
    moved, comparable, stretches = [], 0, 0
    for m in compared:
        blocks, named = [], []
        for side in (app[m], ours[m]):
            blocks.append([x for k, x in side if k == "order"])
            named.append({x for k, x in side if k == "named"})
            for kind, x in [k for k in side if k[0] in ("order", "named")]:
                del side[(kind, x)]
        found, same, total = reordered(*blocks, named)
        moved += [(kind, m, *row) for kind, *row in found]
        comparable += same
        stretches += total
        text = plain = None
        before = len(rows)
        for kind, x in sorted(app[m].keys() - ours[m].keys()):
            if known(kind, x, IDIOM_LOST):
                continue
            if kind == "str" and x in CLASS_LOST and CLASS.search(printed[m]):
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

    wanted = defaultdict(set)
    for side, m, kind, x, where in rows:
        if where and kind == "str":
            wanted[x].add(m)
    with open(f"{a.work}/app.dis", encoding="utf-8", errors="replace") as f:
        paths = only_paths(f, factory, wanted) if wanted else set()
    rows = [r for r in rows if not (r[2] == "str" and r[4] and (r[1], r[3]) in paths)]

    lines = ["\t".join((s, str(m), k, repr(x[:200]), w)) for s, m, k, x, w in rows]
    with open(a.report, "w", encoding="utf-8", newline="\n") as f:
        f.writelines(x + "\n" for x in lines)

    if a.order:
        with open(a.order, "w", encoding="utf-8", newline="\n") as f:
            f.writelines("\t".join(re.sub(r"[\t\r\n]", " ", str(x)) for x in r) + "\n" for r in sorted(moved))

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
    print(f"  gone from the text: {len(gone)} in {len({r[1] for r in gone})} modules"
          f" ({len(paths)} paths of a require left out)")
    kinds = Counter(r[0] for r in moved)
    print(f"  in another order: {kinds['effect']} stretches of code by calls and stores, "
          f"{kinds['read']} by reads only; {comparable} of {stretches} could be compared")
    if counted:
        print(counted)
    if worked_on:
        print(worked_on)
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
