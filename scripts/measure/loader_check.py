"""Loader check: does our text load a module the way the app does?

Metro gives a module three loaders. `require(N)` is all that module N exports, `importDefault(N)` its
default export, `importAll(N)` a namespace object. This reads from the bytecode which loader each
module calls with which dependency, and reports where our text says otherwise:

    module, dependency, fact

    two loaders, one value    the app asks two loaders for the dependency and we bind it once
    calls <loader>            we print a call of that loader, which the app never makes for it

Everything comes from the bytecode and the printed text, nothing from the decompiler's own notes.

    python -I loader_check.py <bundle.hbc> <out.js> --decomp <exe> --rows <rows.tsv>
"""

import argparse
import os
import re
import struct
import subprocess
import sys
import tempfile
from collections import defaultdict

# The factory's parameters as `LoadParam` counts them, `this` being 0.
LOADERS = {2: "require", 3: "importDefault", 4: "importAll"}
NO_RESULT = ("Put", "Store", "J", "Define", "Throw", "Ret", "TryPut", "Switch", "Own")
NUMBER = re.compile(r"-?\d+$")


def read_functions(path, last=None):
    """Each function's instructions: (opcode, operands), strings left out. None past function `last`."""
    functions, now = {}, None
    with open(path, encoding="utf8", errors="replace") as f:
        for line in f:
            if line.startswith("function "):
                if last is not None and last in functions:
                    break
                now = functions.setdefault(int(line.split(None, 2)[1].rstrip(":")), [])
                continue
            op, _, rest = line.strip().partition(" ")
            if now is None or not op[:1].isupper() or op.endswith(":"):
                continue
            if '"' in rest:
                rest = re.sub(r'"(?:[^"\\]|\\.)*"', "S", rest)
            now.append((op, [x.strip() for x in rest.split(";")[0].split(",")]))
    return functions


def registrations(code):
    """Module id -> (factory, its dependency array), from the global function's `__d` calls."""
    at, modules = {}, {}
    for op, a in code:
        if op in ("Call3", "Call4"):  # `__d(factory, 3)` has no dependencies
            factory, module, deps = (at.get(r) for r in [*a[3:6], None][:3])
            if isinstance(factory, str) and isinstance(module, int):
                modules[module] = (int(factory), deps if isinstance(deps, tuple) else (0, 0))
            at[a[0]] = None
        elif op == "LoadConstZero":
            at[a[0]] = 0
        elif op.startswith("LoadConst") and len(a) > 1 and NUMBER.match(a[1]):
            at[a[0]] = int(a[1])
        elif op.startswith("CreateClosure"):
            at[a[0]] = a[-1]
        elif op.startswith("NewArrayWithBuffer"):
            at[a[0]] = (int(a[2]), int(a[3]))
        elif op.startswith("Mov"):
            at[a[0]] = at.get(a[1])
        elif a[0].startswith("r") and not op.startswith(NO_RESULT):
            at[a[0]] = None
    return modules


def literals(data, at, count):
    """`count` integers (or nulls) of a literal buffer, or None where it holds anything else."""
    out = []
    while len(out) < count:
        if at + 1 >= len(data):
            return None
        tag = data[at]
        kind, n = tag & 0x70, tag & 15
        at += 1
        if tag & 0x80:
            n, at = n << 8 | data[at], at + 1
        size = {0x70: 4, 0x30: 8, 0: 0}.get(kind)
        if size is None or not n or at + size * n > len(data):
            return None
        if not size:
            out += [None] * n  # an optional dependency the app was built without
            continue
        read = struct.unpack_from(f"<{n}{'i' if size == 4 else 'd'}", data, at)
        if not all(v == v // 1 for v in read):
            return None
        out += map(int, read)
        at += size * n
    return out[:count]


def dependencies(bundle, modules):
    """Module id -> its dependencies, or None where the file does not read that way. A function's
    header is 12 bytes from bytecode version 97 on, and the literals follow the strings."""
    with open(bundle, "rb") as f:
        data = f.read()
    (version,) = struct.unpack_from("<I", data, 8)
    functions, kinds, identifiers, strings, overflow, storage = struct.unpack_from("<6I", data, 40)
    at = 128 + functions * (12 if version > 96 else 16)
    at += 4 * (kinds + identifiers + strings) + 8 * overflow
    at = (at + storage + 3) & ~3
    read = {m: literals(data, at + o, n) if n else [] for m, (_, (n, o)) in modules.items()}
    known = [d in modules for deps in read.values() for d in deps or ()]
    if None in read.values() or sum(known) < 0.99 * len(known):
        return None
    return read


def loads(functions, factory, where=None):
    """(loader, dependency index or module id) of each loader call in a factory and the functions
    inside it. A loader is the factory's own parameter, followed through the environments.
    `where` gets {function: {instruction: what it loads}}, the reads of a variable that is only
    ever set to one module among them."""
    found, slots, parents = set(), {}, {}
    kept, reads, loaded = {}, [], {}
    todo, seen = [(factory, None)], set()
    while todo:
        f, outer = todo.pop(0)
        if f in seen:
            continue
        seen.add(f)
        saved = False  # a generator reads the scope it saved before the line that saves it
        for _ in range(2):
            at, made, inner = {}, 0, []
            for k, (op, a) in enumerate(functions.get(f, ())):
                if op.startswith("LoadParam"):
                    at[a[0]] = ("param", int(a[1])) if f == factory else None
                elif op.startswith("Mov"):
                    at[a[0]] = at.get(a[1])
                elif op == "LoadConstZero":
                    at[a[0]] = ("number", 0)
                elif op.startswith("LoadConst") and len(a) > 1 and NUMBER.match(a[1]):
                    at[a[0]] = ("number", int(a[1]))
                elif op.startswith("GetByIndex") and is_deps(at.get(a[1])):
                    at[a[0]] = ("dep", int(a[2]))
                elif op.startswith("GetByVal") and is_deps(at.get(a[1])):
                    i = at.get(a[2])
                    at[a[0]] = ("dep", i[1]) if i and i[0] == "number" else None
                elif op in ("CreateFunctionEnvironment", "CreateTopLevelEnvironment", "CreateEnvironment"):
                    made += 1
                    env = (f, made)
                    parent = at.get(a[1]) if op == "CreateEnvironment" and len(a) > 1 else None
                    parents[env] = parent[1] if parent and parent[0] == "env" else outer
                    at[a[0]] = ("env", env)
                elif op.startswith(("GetEnvironment", "GetParentEnvironment", "GetClosureEnvironment")):
                    up = [int(v) for v in a[1:] if v.isdigit()]
                    env = outer
                    if op.startswith("GetEnvironment") and not a[1].isdigit():  # counted from a register's
                        env = (at.get(a[1]) or (None, outer))[1]
                    for _ in range(up[-1] if up else 0):
                        env = parents.get(env)
                    at[a[0]] = ("env", env)
                elif op.startswith(("StoreToEnvironment", "StoreNPToEnvironment")):
                    env, value = at.get(a[0]), at.get(a[2])
                    if env and env[0] == "env" and value and value[0] in ("param", "env"):
                        slots.setdefault((env[1], a[1]), value)
                        saved = saved or value[0] == "env"
                    if env and env[0] == "env":
                        module = value if value and value[0] == "loaded" else None
                        kept[env[1], a[1]] = module if kept.get((env[1], a[1]), module) == module else None
                elif op.startswith("LoadFromEnvironment"):
                    env = at.get(a[1])
                    at[a[0]] = slots.get((env[1], a[2])) if env and env[0] == "env" else None
                    if env and env[0] == "env" and not at[a[0]]:
                        reads.append((f, k, (env[1], a[2])))
                elif op.startswith(("CreateClosure", "CreateAsync", "CreateGenerator", "CreateBaseClass", "CreateDerivedClass")):
                    env = at.get(a[2] if "Class" in op else a[1])
                    if a[-1].isdigit():
                        inner.append((int(a[-1]), env[1] if env and env[0] == "env" else None))
                    at[a[0]] = None
                elif op.startswith("Call"):
                    callee = at.get(a[1]) if len(a) > 1 else None
                    if callee and callee[0] == "param" and callee[1] in LOADERS:
                        given = [v for v in (at.get(r) for r in a[2:]) if v and v[0] in ("dep", "number")]
                        found.add((LOADERS[callee[1]], given[-1] if given else None))
                        at[a[0]] = ("loaded", given[-1]) if given else None
                        if given:
                            loaded[f, k] = given[-1]
                    else:
                        at[a[0]] = None
                elif a[0].startswith("r") and not op.startswith(NO_RESULT):
                    at[a[0]] = None
            if not saved:
                break
        todo += inner
    if where is not None:
        loaded.update({(f, k): kept[slot][1] for f, k, slot in reads if kept.get(slot)})
        for (f, k), what in loaded.items():
            where.setdefault(f, {})[k] = what
    return found


def is_deps(value):
    return value in (("param", 7), ("param", 5))


IMPORT = re.compile(r'^import (.+?) from "[^"\n]*" /\* (\d+) \*/', re.MULTILINE)
NAMED = re.compile(r'"([^"\n]+)" /\* (\d+) \*/')
CALL = re.compile(r'(?<![.\w$])(require|importDefault|importAll)\("([^"\n]*)"(?: /\* (\d+) \*/)?\)')
# A loader kept in a variable, and a call of one with an id: `tmp5 = importDefault; … tmp5(6159)`.
HELD = re.compile(r"(?<![.\w$])([\w$]+) = (require|importDefault|importAll);")
BY_ID = re.compile(r"(?<![.\w$])([\w$]+)\((\d+)\)")
MODULE = re.compile(r"^// Module (-?\d+)", re.MULTILINE)


def compare(text, app, deps):
    """The rows, sorted. `app`: module -> its loads; `deps`: module -> its dependency list."""
    ids = defaultdict(set)
    for name, n in NAMED.findall(text):
        ids[name].add(int(n))
    starts = [(int(m[1]), m.start()) for m in MODULE.finditer(text)]
    rows = set()
    for (module, start), (_, end) in zip(starts, [*starts[1:], (None, len(text))]):
        if module not in app:
            continue
        asked, unknown = defaultdict(set), False
        for loader, what in app[module]:
            if what and what[0] == "dep" and what[1] < len(deps[module]):
                asked[deps[module][what[1]]].add(loader)
            elif what and what[0] == "number":
                asked[what[1]].add(loader)
            else:
                unknown = True
        body, printed = text[start:end], defaultdict(set)
        for names, n in IMPORT.findall(body):
            printed[int(n)].add("{" if "{" in names else names)
            form = "namespace" if names.startswith("* as ") else "names" if "{" in names else "default"
            gives = {"importDefault"} if form == "default" else {"require", "importAll"}
            if not unknown and not gives & asked.get(int(n), set()):
                rows.add((module, int(n), f"imports the {form}"))
        unnamed = []
        for loader, name, n in CALL.findall(body):
            ours = {int(n)} if n else ids[name] & set(asked) or ids[name]
            if not ours and re.fullmatch(r"module_\d+", name):
                ours = {int(name[7:])}
            for d in ours:
                printed[d].add(loader)
            if not ours:
                unnamed.append((loader, name))
            elif not unknown and not any(loader in asked.get(d, ()) for d in ours):
                rows.add((module, min(ours), f"calls {loader}"))
        held = defaultdict(set)
        for name, loader in HELD.findall(body):
            held[name].add(loader)
        for name, n in BY_ID.findall(body) if held else ():
            loaders = held.get(name, set())
            printed[int(n)] |= loaders
            if loaders and not unknown and int(n) in asked and not loaders & asked[int(n)]:
                rows.add((module, int(n), f"calls {min(loaders)}"))
        # A name with no id anywhere is one of the dependencies nothing else here prints. Where
        # none is left it is text in one of the app's own strings.
        left = {d for d in asked if d not in printed}
        for loader, name in unnamed:
            if left and not unknown and not any(loader in asked[d] for d in left):
                rows.add((module, name, f"calls {loader}"))
            for d in left:
                printed[d].add(loader)
        for d, loaders in asked.items():
            if len(loaders) > 1 and len(printed[d]) < 2:
                rows.add((module, d, "two loaders, one value"))
    return sorted(rows, key=str)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("bundle")
    ap.add_argument("text")
    ap.add_argument("--decomp", required=True)
    ap.add_argument("--rows", required=True)
    args = ap.parse_args()
    with tempfile.TemporaryDirectory(prefix="loaders_") as tmp:
        asm = os.path.join(tmp, "app.asm")
        made = subprocess.run([args.decomp, "disasm", args.bundle, "-o", asm],
                              stdin=subprocess.DEVNULL, capture_output=True, text=True, check=False)
        if made.returncode:
            sys.exit(f"loader_check: disasm failed: {made.stderr[-300:]}")
        functions = read_functions(asm)
    modules = registrations(functions.get(0, ()))
    deps = dependencies(args.bundle, modules) if modules else {}
    if deps is None:
        sys.exit("loader_check: the dependency lists do not read as module ids")
    app = {m: loads(functions, factory) for m, (factory, _) in modules.items()}
    with open(args.text, encoding="utf8", errors="replace", newline="") as f:
        rows = compare(f.read(), app, deps)
    with open(args.rows, "w", encoding="utf8", newline="\n") as f:
        f.writelines(f"{m}\t{d}\t{fact}\t1\n" for m, d, fact in rows)
    calls = sum(len(v) for v in app.values())
    print(f"loaders: {len(rows)} loads of another kind, of {calls} in {len(app)} modules")


if __name__ == "__main__":
    main()
