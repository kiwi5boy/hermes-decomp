"""Work check: does each function of our output do what the app's function does, as often?

The recompile check (recompile_check.py) asks whether a fact is anywhere in a module. This one
pairs the functions of each module and compares how often each does a thing: arithmetic, tests,
reads and writes of a property, calls, throws. A join printed twice shows as one `+` too many.

Our output is compiled twice, with hermesc's inlining and without; a count is a row only when
the app's is outside both. A template counts one join for each piece but the first. Compare
two builds' rows: most rows of one build are the compiler's doing (a block copied into two
places, a folded constant), an import, or a literal filled another way.

usage: python scripts/measure/work_check.py <bundle.hbc> <decompiled.js> [--rows <out.tsv>]
           [--counts <out.tsv>]
           [--decomp <exe>] [--hermesc <exe>] [--app-dis <cached disassembly>] [--jobs N]

rows: module, function id in the app, its name, fact, count in the app, count in ours
counts: the rows of work_counts.sh, without the facts a compiler or a literal moves (soft), but
        with a store made fewer times (store_lost), and with the calls that are inside a `try`
        in one of the two and outside it in the other (moved)
"""

import argparse
import concurrent.futures as cf
import json
import os
import re
import struct
import sys
import tempfile
from collections import Counter, defaultdict
from functools import cache

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import recompile_check as rc

FAMILY = {}
for fam, ops in {
    "+": "Add AddN AddS Add32 Inc Dec Sub SubN Sub32", "*": "Mul MulN Mul32", "/": "Div DivN Divi32",
    "%": "Mod", "&": "BitAnd", "|": "BitOr", "^": "BitXor", "<<": "LShift", ">>": "RShift",
    ">>>": "URshift", "neg": "Negate", "~": "BitNot",
    "===": "StrictEq StrictNeq JStrictEqual JStrictNotEqual",
    "==": "Eq Neq JEqual JNotEqual",
    "<": "Less LessEq Greater GreaterEq JLess JLessEqual JGreater JGreaterEqual JNotLess"
         " JNotLessEqual JNotGreater JNotGreaterEqual JLessN JLessEqualN JGreaterN JGreaterEqualN"
         " JNotLessN JNotLessEqualN JNotGreaterN JNotGreaterEqualN",
    "in": "IsIn", "instanceof": "InstanceOf",
    "throw": "Throw", "delete": "DelByIdLoose DelByIdStrict DelByValLoose DelByValStrict DelById DelByVal",
    "read []": "GetByVal GetByIndex", "put []": "PutByValLoose PutByValStrict PutByVal",
}.items():
    for op in ops.split():
        FAMILY[op] = fam
HEAD = re.compile(r'function (\d+)(?: \("((?:[^"\\]|\\.)*)"\))?')
GET = re.compile(r'(?:Try)?GetById\w* r\d+, r\d+, .*"((?:[^"\\]|\\.)*)"')
PUT = re.compile(r'(?:Try)?PutById\w* .*"((?:[^"\\]|\\.)*)"')


# How deep in `try`s the calls after this line of `disasm --tries` are.
TRIES = re.compile(r"\s*; in (\d+) try$")
IN_A_TRY = "calls in a try"


# A v96 generator goes on after a `yield` or an `await` here. A `.return()` goes where the jump
# does, to a copy of each `finally` around; or, where that tests for false, it falls through to one.
RESUME = re.compile(r"\s*ResumeGenerator r\d+, (r\d+)")
JUMP = re.compile(r"\s*J\w+ (L\d+)(?:, (r\d+))?")
LEAVES = re.compile(r"\s*(?:Ret|Throw|Jmp|JmpLong|Unreachable)\b")
LABEL = re.compile(r"\s*(L\d+):")


def return_sides(body):
    """The lines of a function (by index) that run only when a generator is told to return. A
    `catch` counts as the source's own: what throws is not told apart."""
    if not any("ResumeGenerator" in line for line in body):
        return frozenset()
    sides, past, at, last = set(), set(), {}, None
    for i, line in enumerate(body):
        m = LABEL.match(line)
        if m:
            at[m[1]] = i
            continue
        m = JUMP.match(line)
        if m and last and m[2] == last:
            if line.lstrip().startswith("JmpTrue"):
                sides.add(i)
            elif line.lstrip().startswith("JmpFalse"):
                past.add(i)
        m = RESUME.match(line)
        last = m[1] if m else None
    if not sides and not past:
        return frozenset()
    left = [0, *(i for i, line in enumerate(body) if line.lstrip().startswith("Catch "))]
    seen = set()
    while left:
        i = left.pop()
        while i < len(body) and i not in seen:
            seen.add(i)
            line = body[i]
            if i not in sides and not LABEL.match(line):
                left += [at[x] for x in re.findall(r"\bL\d+\b", line) if x in at]
            if LEAVES.match(line) or i in past:
                break
            i += 1
    return frozenset(range(len(body))) - seen


class Facts(Counter):
    """What a function does, how often, and beside it how many calls it makes how deep in `try`s."""

    def __init__(self, facts=(), deep=()):
        super().__init__(facts)
        self.deep = Counter(deep)

    def __reduce__(self):
        return Facts, (dict(self), dict(self.deep))


def moved(app, ours):
    """How many calls the app makes at a lesser depth and we at a greater (below 0: the other way):
    the most that crossed the border of any depth. A call one of the two makes more often is none."""
    best = 0
    for k in range(1, max([*app, *ours, 0]) + 1):
        out = sum(n for d, n in app.items() if d < k) - sum(n for d, n in ours.items() if d < k)
        in_ = sum(n for d, n in ours.items() if d >= k) - sum(n for d, n in app.items() if d >= k)
        if out * in_ > 0:
            best = max(best, min(out, in_, key=abs), key=abs)
    return best


def alike(app, ours, paired):
    """Of our functions that do just what one of the app's does (`paired` holds the others), one for
    each: of its name if only one has it, then one whose calls are as deep, then any."""
    once = [Counter(f[1] for f in side) for side in (app, ours)]
    named = {f[1]: f[2] for f in ours if f[1] and once[0][f[1]] == once[1][f[1]] == 1}
    pool = defaultdict(list)
    for f in ours:
        if f[1] not in named:
            pool[frozenset(f[2].items())].append(f[2])
    out, left = {}, []
    for i, name, c in app:
        if i in paired:
            continue
        if name in named:
            out[i] = named[name]
            continue
        same = pool.get(frozenset(c.items()), [])
        k = next((k for k, g in enumerate(same) if g.deep == c.deep), None)
        if k is None:
            left.append((i, same))
        else:
            out[i] = same.pop(k)
    out.update((i, same.pop()) for i, same in left if same)
    return out


@cache
def soft(fact):
    """Counts that differ for other reasons than our printing: how a literal is filled, how a
    call or an indexed read is compiled, a `throw` hermesc adds for a `const`."""
    return fact in ("call", "read []", "put []", "throw") or fact.startswith("put .")


def store_lost(name, fact, app, ours):
    """A store our function makes fewer times than the app's: `d[31] &= 127; d[31] |= 64` with
    the first left out. One it never makes is most likely in a literal, and a module's own are
    its exports."""
    return fact.startswith("put ") and name != "<module>" and app > ours >= 1


def base_op(op):
    return op.removesuffix("Long")


def functions(lines, root):
    """`{module: [(id, name, Counter)]}`."""
    own, parent, module, names = {}, {}, {}, {}
    cur, c, held, text, joins, internal = None, None, {}, {}, set(), set()
    deep = 0
    lines = list(lines)
    heads = [i for i, line in enumerate(lines) if line.startswith("function ")]
    ends = dict(zip(heads, [*heads[1:], len(lines)], strict=True))
    start, apart = 0, frozenset()
    for n, line in enumerate(lines):
        if line.startswith("function "):
            start, apart = n + 1, return_sides(lines[n + 1 : ends[n]])
            m = HEAD.match(line)
            cur, held, text, joins, internal = int(m[1]), {}, {}, set(), set()
            names[cur] = m[2] or ""
            c = own[cur] = Facts()
            deep = 0
            r = root(cur, line)
            if r is not None:
                module[cur] = r
            continue
        s = line.strip()
        if cur is None or not s:
            continue
        op = s.split(None, 1)[0]
        if op == ";":
            m = TRIES.match(line)
            deep = int(m[1]) if m else deep
            continue
        if op.endswith(":"):
            held = {}
            continue
        if op.startswith("Create") and re.search("Closure|Generator|Class", op):
            ids = re.findall(r", (\d+)\b", s)
            if ids:
                parent.setdefault(int(ids[-1]), cur)
        fam = FAMILY.get(op) or FAMILY.get(base_op(op))
        if fam:
            c[fam] += 1
        # A global read again gives the same.
        m = None if op.startswith("Try") else GET.match(s)
        if m:
            x = rc.unescape(m[1])
            if x not in rc.IDIOM:
                c["read ." + x] += 1
        m = PUT.match(s)
        if m:
            x = rc.unescape(m[1])
            if x not in rc.IDIOM:
                c["put ." + x] += 1
        m = rc.CALL.match(s)
        if m and not op.startswith("CallBuiltin"):
            argc = int(m[1]) if m[1] in ("1", "2", "3", "4") else int((re.findall(r", (\d+)", m[3]) or "1")[0])
            if m[2] in joins:
                # `HermesInternal.concat`, a template: one join for each piece but the first.
                regs = re.findall(r"r\d+", m[3])
                # A longer call's arguments are the highest registers, the receiver on top.
                this = regs[0] if regs else max(text, key=lambda x: int(x[1:]), default=None)
                empty = text.get(this) == ""
                c["+"] += max(argc - 1 - empty, 0)
            else:
                c["call"] += 1
                if n - start not in apart:
                    c.deep[deep] += 1
        m = rc.READ.match(s)
        w = rc.WRITES.match(s)
        if m:
            of = held.get(m[2])
            x = rc.unescape(m[3])
            held[m[1]] = f"call of {of}" if x == "call" and of else x
        elif w:
            held.pop(w[1], None)
        # Kept across labels: hermesc loads it once, above the branches that use it.
        of_internal = m and m[2] in internal
        if w:
            joins.discard(w[1])
            internal.discard(w[1])
        if m and m[3] == "HermesInternal":
            internal.add(m[1])
        elif of_internal and m[3] == "concat":
            joins.add(m[1])
        if w:
            k = re.match(r'LoadConstString\w* r\d+, "(.*)"$', s)
            text[w[1]] = k[1] if k else None
    out = defaultdict(list)
    for f, c in own.items():
        g, seen = f, set()
        while g is not None and g not in module and g not in seen:
            seen.add(g)
            g = parent.get(g)
        if g in module and c:
            out[module[g]].append((f, names[f] if f not in module else "<module>", c))
    return out


def weight(facts):
    """How much two functions' shared facts say, in fifths: a call or an indexed read may be an import."""
    return sum(n * (1 if soft(k) else 5) for k, n in facts.items())


def shared(a, b):
    """`weight(a & b)`."""
    if len(a) > len(b):
        a, b = b, a
    return sum(min(n, b[k]) * (1 if soft(k) else 5) for k, n in a.items() if k in b)


def pair(app, ours):
    """Pairs of functions: those of one name only one function has on either side, then the
    exact ones, then the rest by what they share."""
    once = [Counter(f[1] for f in side) for side in (app, ours)]
    named = {f[1]: f for f in ours if f[1] and once[0][f[1]] == once[1][f[1]] == 1}
    same, pairs = 0, []
    for f in app:
        if f[1] in named:
            if f[2] == named[f[1]][2]:
                same += 1
            else:
                pairs.append((f, named[f[1]]))
    pool = defaultdict(list)
    for f in ours:
        if f[1] not in named:
            pool[frozenset(f[2].items())].append(f)
    left = []
    for f in app:
        if f[1] in named:
            continue
        k = frozenset(f[2].items())
        if pool[k]:
            pool[k].pop()
            same += 1
        else:
            left.append(f)
    rest = [f for fs in pool.values() for f in fs]
    scored = []
    weights = [weight(b[2]) for b in rest]
    for i, a in enumerate(left):
        own = weight(a[2])
        for j, b in enumerate(rest):
            more = 0.25 if a[1] and a[1] == b[1] else 0
            # What two functions share is no more than the smaller one, of no less than the larger.
            if min(own, weights[j]) < (0.599 - more) * max(own, weights[j]):
                continue
            if (a[1] == "<module>") != (b[1] == "<module>"):
                continue
            both = shared(a[2], b[2])
            if both and both / (own + weights[j] - both) + more >= 0.6:
                scored.append((-both / (own + weights[j] - both) - more, i, j))
    di, dj = set(), set()
    for _, i, j in sorted(scored):
        if i in di or j in dj:
            continue
        di.add(i)
        dj.add(j)
        pairs.append((left[i], rest[j]))
    return same, pairs, [f for i, f in enumerate(left) if i not in di]


def compiled(args, tag, flags, inputs=None, loads=None):
    """The functions of one batch, compiled with these flags. `inputs` gets what input_check.py
    says of each."""
    decomp, hermesc, work, index = args[:4]
    with open(f"{work}/w{index}.json", encoding="utf-8") as f:
        modules = json.load(f)
    found = {}

    def go(tag, part):
        js, hbc, dis = (f"{work}/{tag}.{x}" for x in ("js", "hbc", "dis"))
        with open(js, "w", encoding="utf-8", newline="\n") as f:
            f.write("".join(t for _, t in part))
        r = rc.run([hermesc, "-O", *flags, "-w", "-emit-binary", "-out", hbc, js])
        if r.returncode == 0:
            rc.disassemble(decomp, hbc, dis)
            with open(dis, encoding="utf-8", errors="replace") as f:
                lines = f.readlines()
            new = functions([x.replace('"__jsx"', '"jsx"') for x in lines], rc.wrapped_root)
            found.update(new)
            if inputs is not None:
                import input_check

                inputs.update(input_check.functions(lines, input_check.modules_of(new), loads))
            return
        m = re.search(r":(\d+):\d+: error: ", r.stderr)
        bad = 0 if len(part) == 1 else rc.at_line(part, int(m[1])) if m else None
        if bad is None:
            half = len(part) // 2
            go(tag + "a", part[:half])
            go(tag + "b", part[half:])
        elif part[:bad] + part[bad + 1:]:
            go(tag + "r", part[:bad] + part[bad + 1:])

    go(f"{tag}{index}", modules)
    return found


def batch(args):
    return compiled(args, "b", []), compiled(args, "c", ["-fno-inline"])


def read_app(decomp, bundle, dis):
    """The app's own functions."""
    r = rc.run([decomp, "modules", "--ids", "--json", bundle])
    factory = {m["function_id"]: m["module_id"] for m in json.loads(r.stdout[r.stdout.index("{"):])["modules"]}
    if not os.path.exists(dis):
        rc.disassemble(decomp, bundle, dis)
    return app_functions(dis, factory)


def app_functions(dis, factory):
    with open(dis, encoding="utf-8", errors="replace") as f:
        return functions(f, lambda i, _: factory.get(i))


def compared(app, ours, apart):
    """What `compare` takes, in parts for a pool."""
    both = [(m, app[m], ours[m], apart.get(m, [])) for m in sorted(app.keys() & ours.keys())]
    return [both[i:i + 100] for i in range(0, len(both), 100)]


def gather(parts):
    rows, n = [], Counter()
    for found, count in parts:
        rows += found
        n += count
    return rows, n


def write(path, lines):
    if path:
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.writelines("\t".join(map(str, r)).replace("\n", " ").replace("\r", " ") + "\n" for r in lines)


def write_counts(path, rows, n):
    """The rows of work_counts.sh, and the line that sums them up."""
    hard = [(m, i, k, abs(x - y), f"{name} app {x}, ours {y}".strip()) for m, i, name, k, x, y in rows
            if not soft(k) or store_lost(name, k, x, y)]
    write(path, hard)
    return (f"counted apart: {len(hard)} in {len({r[1] for r in hard})} functions; "
            f"{n['unpaired']} functions with no counterpart")


def compare(modules):
    """The rows of some modules, each `(id, app, ours, ours without inlining)`."""
    rows, n = [], Counter()
    for m, app, ours, apart in modules:
        # Compiled with and without inlining: what the app has should be either, or between.
        by = []
        for side in (ours, apart):
            same, pairs, alone = pair(app, side)
            by.append({x[0]: y[2] for x, y in pairs})
            n["same"] += same
            by.append({x[0] for x in alone})
        in_, gone, out, lost = by
        exact = None
        for i, name, c in app:
            if any(c.deep[k] for k in c.deep if k):
                exact = exact or [alike(app, side, p.keys() | a) for side, p, a in ((ours, in_, gone), (apart, out, lost))]
                facts = [e.get(i) or p.get(i) for e, p in zip(exact, (in_, out))]
                by_ = min((moved(c.deep, g.deep) for g in facts if g is not None), key=abs, default=0)
                if by_:
                    inside = sum(k for d, k in c.deep.items() if d)
                    rows.append((m, i, name, IN_A_TRY, inside, inside + by_))
            if i in gone or i in lost:
                n["unpaired"] += 1
                continue
            sides = [in_.get(i, c), out.get(i, c)]
            found = [(k, c[k], *(s[k] for s in sides)) for k in sorted(set(c) | set(sides[0]) | set(sides[1]))]
            found = [x for x in found if not min(x[2:]) <= x[1] <= max(x[2:])]
            n["differ"] += bool(found)
            rows += [(m, i, name, k, a_, min((b, o), key=lambda v: abs(v - a_))) for k, a_, b, o in found]
    return rows, n


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("bundle")
    ap.add_argument("js")
    ap.add_argument("--rows")
    ap.add_argument("--counts", help="write the rows of work_counts.sh here")
    ap.add_argument("--decomp", default=os.path.join(rc.HERE, "../../target/release/hermes-decomp.exe"))
    ap.add_argument("--hermesc")
    ap.add_argument("--app-dis")
    ap.add_argument("--jobs", type=int, default=4)
    a = ap.parse_args()
    with open(a.bundle, "rb") as f:
        version = struct.unpack("<I", f.read(12)[8:])[0]
    hermesc = a.hermesc or rc.find_hermesc(version)
    hold = tempfile.TemporaryDirectory(prefix="work_")
    work = hold.name
    ours, apart = {}, {}
    with cf.ProcessPoolExecutor(a.jobs) as pool:
        app = pool.submit(read_app, a.decomp, a.bundle, a.app_dis or f"{work}/app.dis")
        wrap = [os.path.join(rc.HERE, "recompile_wrap.mjs"), a.js, work, str(rc.BATCH)]
        lower = ["--lower"] if version < 98 else []
        r = rc.run(["node", "--max-old-space-size=8192", *wrap, *lower])
        if r.returncode:
            sys.exit(r.stderr[-800:])
        with open(f"{work}/wrap.json", encoding="utf-8") as f:
            batches = json.load(f)["batches"]
        for found, other in pool.map(batch, [(a.decomp, hermesc, work, i) for i in range(batches)]):
            ours.update(found)
            apart.update(other)
        app = app.result()
        rows, n = gather(pool.map(compare, compared(app, ours, apart)))
    write(a.rows, rows)
    kinds = Counter((("more" if r[5] > r[4] else "fewer"), re.sub(r"(read|put) \..*|(call) .*", r"\1\2 name", r[3])) for r in rows)
    print(write_counts(a.counts, rows, n))
    print(dict(n), "rows", len(rows))
    print(kinds.most_common(40))
    hold.cleanup()


if __name__ == "__main__":
    main()
