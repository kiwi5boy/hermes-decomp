"""Module check: does each function of our output use the modules the app's function uses?

input_check.py compares what a function works on, and takes a module for anything: the app loads it
where it is used (`require(dependencyMap[19]).intl`) and our text has an import at its top. Here both
carry the module's id. In the app each loader call is followed from the factory's parameter
(loader_check.py), and so is a variable only ever set to one module; in ours each use of an import
inside a function is compiled as a global `mod$1212` (recompile_wrap.mjs --modules). A row is a thing
the app does with one module and the function of ours it is paired with does with another:

    module, function, what the app does, 1, "name: ours <what we do>"

Of many like functions the counts often pair the wrong two. Such a row is left out where another of
ours uses the app's modules and the one it was paired with uses those of another of the app's: a swap
in two functions that are alike but for the module is not seen. Not where the name names one function
on each side. Module bodies are left out, as in input_check.py.

    python -I module_check.py <bundle.hbc> <out.js> --decomp <exe> --rows <rows.tsv>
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

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import input_check as ic
import loader_check as lc
import recompile_check as rc
import work_check as wc

MODULE = re.compile(r"mod\$\d+")
# A worklet's id is a hash, and our text has most worklets in place of their import.
HIGHEST = 999999


def app_loads(dis, bundle):
    """{function: {instruction: module id}} of the app."""
    functions = lc.read_functions(dis)
    modules = lc.registrations(functions.get(0, ()))
    deps = lc.dependencies(bundle, modules) if modules else {}
    if deps is None:
        sys.exit("module_check: the dependency lists do not read as module ids")
    out = {}
    for m, (factory, _) in modules.items():
        where = {}
        lc.loads(functions, factory, where)
        for f, at in where.items():
            named = {k: i if kind == "number" else deps[m][i] if i < len(deps[m]) else None for k, (kind, i) in at.items()}
            out[f] = {k: i for k, i in named.items() if i is not None and i <= HIGHEST}
    return out


def with_modules(facts):
    return [x for x in facts or () if "mod$" in " ".join(x)]


def alike(a, b):
    """Whether two functions do the same with the same modules."""
    return bool(a and b) and not ic.without(a, b) and not ic.without(b, a)


def compare(modules):
    """The rows of some modules, each `(id, (app, ours), their operations)`."""
    rows, n = [], Counter()
    for m, (app, ours), (app_on, our_on) in modules:
        to = ic.pairs(app, ours, app_on, our_on)
        once = [Counter(f[1] for f in side) for side in (app, ours)]
        uses = [{f: with_modules(x) for f, x in side.items()} for side in (app_on, our_on)]
        for f, name, _ in app:
            a, b = app_on.get(f), our_on.get(to.get(f))
            if not a or not b or name == "<module>":
                continue
            n["compared"] += 1
            by_shape = defaultdict(list)
            for y in ic.without(with_modules(b), a):
                by_shape[MODULE.sub("mod$", " ".join(y))].append(" ".join(y))
            found = [(" ".join(x), by_shape[s]) for x in ic.without(with_modules(a), b) if (s := MODULE.sub("mod$", " ".join(x))) in by_shape]
            if not found:
                continue
            sure = name and once[0][name] == once[1][name] == 1
            if not sure and any(alike(uses[0][f], x) for x in uses[1].values()) and any(alike(uses[1][to[f]], x) for x in uses[0].values()):
                n["paired wrong"] += 1
                continue
            rows += [(m, f, x, 1, f"{name}: ours {'; '.join(y[:3])}") for x, y in found]
    return [(m, f, *(re.sub(r"\s+", " ", x)[: ic.LONGEST] if isinstance(x, str) else x for x in r)) for m, f, *r in rows], n


def compile_batch(args):
    """What each function of a batch does, and on what; `args` ends with hermesc's own flags."""
    on = {}
    return wc.compiled(args, args[4], args[5:], on, {}), on


def both_ways(rows, again):
    """The rows of a compile that one without inlining has too: what hermesc inlines in our text and
    not in the app's is no row."""
    seen = {r[:3] for r in again}
    return [r for r in rows if r[:3] in seen]


def apart(work, batches, wanted):
    """A batch of the modules with rows, or None where there are none."""
    some = []
    for i in range(batches):
        with open(f"{work}/w{i}.json", encoding="utf-8") as f:
            some += [x for x in json.load(f) if x[0] in wanted]
    with open(f"{work}/w{batches}.json", "w", encoding="utf-8") as f:
        json.dump(some, f)
    return batches if some else None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("bundle")
    ap.add_argument("text")
    ap.add_argument("--decomp", required=True)
    ap.add_argument("--rows", required=True)
    ap.add_argument("--jobs", type=int, default=6)
    a = ap.parse_args()
    with open(a.bundle, "rb") as f:
        version = struct.unpack("<I", f.read(12)[8:])[0]
    hermesc = rc.find_hermesc(version)
    with tempfile.TemporaryDirectory(prefix="modules_") as work, cf.ProcessPoolExecutor(a.jobs) as pool:
        dis = f"{work}/app.dis"
        opened = pool.submit(rc.open_app, a.decomp, a.bundle, dis)
        flags = ["--lower"] * (version < 98) + ["--modules"]
        wrap = os.path.join(rc.HERE, "recompile_wrap.mjs")
        r = rc.run(["node", "--max-old-space-size=8192", wrap, a.text, work, str(rc.BATCH), *flags])
        if r.returncode:
            sys.exit(f"module_check: wrap failed: {r.stderr[-800:]}")
        with open(f"{work}/wrap.json", encoding="utf-8") as f:
            batches = json.load(f)["batches"]
        factory = opened.result()
        does = pool.submit(wc.app_functions, dis, factory)
        found = pool.map(compile_batch, [(a.decomp, hermesc, work, i, "m") for i in range(batches)])
        loads = app_loads(dis, a.bundle)
        app = does.result()
        module_of = {f: m for f, m in ic.modules_of(app).items() if loads.get(f)}
        pieces = [pool.submit(ic.app_functions, x, module_of, loads) for x in ic.app_pieces(dis, 4 * a.jobs)]
        ours, our_on, app_on = {}, {}, defaultdict(dict)
        for did, on in found:
            ours.update(did)
            our_on.update(on)
        for piece in pieces:
            for m, fs in piece.result().items():
                app_on[m].update(fs)
        both = [(m, (app[m], ours[m]), (app_on[m], our_on.get(m, {}))) for m in sorted(app_on.keys() & ours.keys())]
        rows, n = wc.gather(pool.map(compare, [both[i : i + 100] for i in range(0, len(both), 100)]))
        again = apart(work, batches, {r[0] for r in rows})
        if again is not None:
            did, on = compile_batch((a.decomp, hermesc, work, again, "n", "-fno-inline"))
            rows = both_ways(rows, compare([(m, (app[m], did[m]), (app_on[m], on.get(m, {}))) for m in did])[0])
    wc.write(a.rows, sorted(rows))
    print(f"modules: {len(rows)} uses of another module, in {len({r[1] for r in rows})} functions of {n['compared']} compared")


if __name__ == "__main__":
    main()
