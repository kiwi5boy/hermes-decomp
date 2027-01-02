"""Input check: does each function of our output work on the values the app's function works on?

work_check.py counts how often a function does a thing. A sum of the wrong two variables has the
right count. This one follows each register back to what filled it, so a comparison, a sum, a call
or a store becomes a fact with its inputs: `=== arg0.kind "ok"`, `call arg1.push - arg0`. It pairs the
functions as work_check.py does, and a row is an operation both functions do, on other inputs.
Where the app does two operations that differ in one input and ours does one of them twice, the row
says `ours twice`; the other way round it starts with `ONLY OURS`.

`IN A LOOP read .tag` is a thing the app does on each pass of a loop and our function does before or
after one: what it works on is the same, and every pass but the first works on an old value.

`WITHOUT ITS OBJECT call .test` is a method the app reads off an object and calls with no `this`
(`const { test } = o; test(x)`), where our function calls it on the object. An import is called that
way too and printed `mod.fn(x)`: those are left out.

`param arg1` is a parameter the app's function uses and ours does not; `test`, `return`, `throw`, `own.key`,
`put[3]` and `jsx` are what a function does with a value where it compares and calls nothing.

`call ?() - ?[12600] ?.paths` is `import("./x")` as Metro writes it, with the id of the module it loads
in place of where the module's list has it. The path as written, which some apps pass too, is left out.

What it cannot follow is `?`, which fits anything: a value from an environment, a module, an object
literal, a register filled differently on two ways. So a row means two known values differ. Most
are hermesc's doing all the same (a value read again or kept, a branch folded), hence the lists.

The rows are made by recompile_check.py --inputs, from the compile it does anyway:
    module, function id in the app, the app's operation and inputs, 1, "name: ours <what we do>"
Module bodies, whose loads are imports in our text, and functions over MOST instructions are left out.
"""

import os
import re
from collections import Counter, defaultdict
from functools import lru_cache
from heapq import heappop, heappush

import work_check as wc

# Instructions in a function, past which following every register takes minutes.
MOST = 15000
# How far back a value is followed, and how many steps the walk over one function may take.
DEPTH = 3
STEPS = 200000
# How many of our functions without a partner one of the app's is compared with again.
SPARE = 400
# What a row shows of an operation: a string in it can be a page.
LONGEST = 300
UNKNOWN = "?"

OPS = {
    "Add": "+", "AddN": "+", "AddS": "+", "Sub": "-", "SubN": "-", "Mul": "*", "MulN": "*", "Div": "/",
    "DivN": "/", "Mod": "%", "BitAnd": "&", "BitOr": "|", "BitXor": "^", "LShift": "<<", "RShift": ">>",
    "URshift": ">>>", "InstanceOf": "instanceof", "IsIn": "in", "Eq": "==", "Neq": "==", "StrictEq": "===",
    "StrictNeq": "===", "Less": "<", "LessEq": "<=", "Greater": ">", "GreaterEq": ">=",
}
JUMPS = {
    "JStrictEqual": "===", "JStrictNotEqual": "===", "JEqual": "==", "JNotEqual": "==", "JLess": "<",
    "JNotLess": "<", "JLessEqual": "<=", "JNotLessEqual": "<=", "JGreater": ">", "JNotGreater": ">",
    "JGreaterEqual": ">=", "JNotGreaterEqual": ">=",
}
EITHER_WAY = {"===", "==", "*", "&", "|", "^"}
CONSTANTS = {
    "Zero": "0", "Null": "null", "Undefined": "undefined", "True": "true", "False": "false",
    "Empty": UNKNOWN, "BigInt": UNKNOWN,
}
LABEL = re.compile(r"(L\d+):$")
REGISTER = re.compile(r"r\d+$")
AN_INDEX = re.compile(r"\?\[(\d+)\]")
# These name a register first and do not write it.
WRITES_NONE = re.compile(
    r"J|Put|Store|Ret|Throw|Define|Debugger|Switch|Unreachable|IteratorClose|SaveGenerator|StartGenerator"
    r"|CompleteGenerator|Declare|AsyncBreak|Profile"
)
# Calls whose arguments are the highest registers, as many as the last operand says.
PASSES_THE_LAST = re.compile(r"(Call|Construct|CallWithNewTarget|CallBuiltin)(Long)?$")
# These do nothing but fill a register.
IDLE = re.compile(r"(Mov|Mov[LN].*|TypeOf|TypeOfIs|Not|StrictEq|StrictNeq|Eq|Neq|Less|LessEq|Greater|GreaterEq|SelectObject)$")
ENDS = {"Jmp", "JmpLong", "Ret", "Throw", "Unreachable"}
# Calls our text prints as something else, or the app's helpers do: JSX, a spread, a template.
OTHER_FORM = {
    "assign", "concat", "defineProperty", "iterator", "create", "call", "apply", "bind",
}
# What makes an element. `__jsx` is recompile_wrap.mjs's: our text can have a `jsx` of its own.
ELEMENT = {"jsx", "jsxs", "jsxDEV", "createElement", "__jsx"}
A_MODULE = re.compile(r'\?\[.*\]$|\d+$|"module_.*"$|\?$')
# The bits of `TypeOfIs`; `typeof` calls null an object.
TYPES = ("undefined", "object", "string", "symbol", "boolean", "number", "bigint", "function", "null")
SMALL = {UNKNOWN, "undefined", "null", "0", "1"}
# A test that says nothing alone: a default (`x === undefined`), one way of several.
WEAK_TEST = re.compile(r"\(\?(>=?|<|={2,3})[^()]*\)|\{.*\}|.*\?\.default\(\)\[\d+\]|arg\d+")
# A value given, returned or thrown that says nothing: a closure, what an unknown function makes
# (`super(…)` and Babel's helper for it), or an expression, whose parts are facts already.
SAYS_NOTHING = re.compile(r"fn|undefined|null|[01]|(new )?\?(\.default)?(\(\))?|!*\(.*", re.DOTALL)
SAYS_LITTLE = {"undefined", "null", "true", "false", "0", "1", "{}", "[]", "fn"}


class Either(str):
    """A register that holds one of a few known values, by the way taken there."""

    def __new__(cls, ways):
        o = str.__new__(cls, "{" + " / ".join(sorted(ways)) + "}")
        o.ways = frozenset(ways)
        return o

    def __reduce__(self):
        return Either, (self.ways,)


def operands(text):
    """`r1, r2, "a, b"` in its parts."""
    out, at, quoted, i = [], 0, False, 0
    while i < len(text):
        c = text[i]
        if quoted and c == "\\":
            i += 1
        elif c == '"':
            quoted = not quoted
        elif c == "," and not quoted:
            out.append(text[at:i].strip())
            at = i + 1
        i += 1
    last = text[at:].strip()
    return [*out, last] if last else out


class Values:
    """What each register of one function holds at each instruction, as text."""

    def __init__(self, lines, loads=None):
        self.code, labels = [], {}
        # The module each load gives, by the instruction's place; None where no one asks.
        self.loads = loads
        for line in lines:
            m = LABEL.match(line)
            if m:
                labels[m[1]] = len(self.code)
            elif line:
                op, _, rest = line.partition(" ")
                self.code.append((op, operands(rest)))
        self.memo, self.at, self.looped, self.readers = {}, {}, set(), None
        if self.code:
            self.walk(labels)

    def walk(self, labels):
        """`at[k]`: for each register, the instructions that may have filled it before `k`."""
        n = len(self.code)
        after = []
        for k, (op, args) in enumerate(self.code):
            to = [labels[x] for x in args if labels.get(x, n) < n]
            if op not in ENDS and k + 1 < n:
                to.append(k + 1)
            after.append(to)
        self.looped = in_loops(after)
        heads = {t for k in range(n) for t in after[k] if t != k + 1}
        heads |= {k + 1 for k in range(n) if after[k] != [k + 1]}
        coming, steps = {}, 0
        nowhere = frozenset([-1])
        for root in [0] + [k for k in range(n) if self.code[k][0] == "Catch"]:
            coming.setdefault(root, {})
            todo = [root]
            while todo and steps < STEPS:
                # The first one waiting: what leads to a place is mostly above it.
                k = heappop(todo)
                held = dict(coming[k])
                while True:
                    steps += 1
                    op, args = self.code[k]
                    # What it reads; a long call's arguments are not named.
                    long = op.startswith(("Call", "Construct"))
                    self.at[k] = dict(held) if long else {r: held[r] for r in args if r in held}
                    if args and REGISTER.match(args[0]) and not WRITES_NONE.match(op):
                        held[args[0]] = frozenset([k])
                    if op == "ResumeGenerator" and len(args) > 1:
                        # Whether the caller asked for a `return`, which nothing here says.
                        held[args[1]] = nowhere
                    if after[k] == [k + 1] and k + 1 not in heads:
                        k += 1
                        continue
                    for t in after[k]:
                        old = coming.get(t)
                        if old is None:
                            coming[t] = dict(held)
                            heappush(todo, t)
                            continue
                        more = [(r, x | old.get(r, nowhere)) for r, x in held.items() if old.get(r) != x]
                        more += [(r, x | nowhere) for r, x in old.items() if r not in held]
                        more = [(r, x) for r, x in more if old.get(r) != x]
                        if more:
                            old.update(more)
                            heappush(todo, t)
                    break

    def register(self, k, r, depth=DEPTH):
        """What `r` holds just before instruction `k`."""
        fills = self.at.get(k, {}).get(r)
        if not fills or -1 in fills:
            return UNKNOWN
        values = {self.value(x, depth) for x in fills}
        if len(values) == 1:
            return values.pop()
        few = depth == DEPTH and len(values) <= 4 and UNKNOWN not in values
        return Either(values) if few else UNKNOWN

    def key_at(self, k, r, slot):
        """The key an object literal in `r` has at `slot` (`NewObjectWithBuffer` lists them), or None."""
        fills = self.at.get(k, {}).get(r, ())
        if len(fills) != 1 or -1 in fills:
            return None
        (x,) = fills
        op, a = self.code[x]
        if op in ("Mov", "MovLong"):
            return self.key_at(x, a[1], slot)
        if not op.startswith("NewObjectWithBuffer"):
            return None
        keys = [y.partition(" ; ")[2] or y for y in a if y.endswith('"')]
        return keys[slot] if slot < len(keys) else None

    def goes_on(self, k):
        """Whether what instruction `k` makes gets past moves and sums no one reads."""
        if self.readers is None:
            self.readers = defaultdict(list)
            highest = max((int(x[1:]) for _, a in self.code for x in a if REGISTER.match(x)), default=0)
            for j, (op, a) in enumerate(self.code):
                held = self.at.get(j)
                if not held:
                    continue
                read = a if WRITES_NONE.match(op) else a[1:]
                if PASSES_THE_LAST.match(op):
                    read = [*read, *(f"r{highest - i}" for i in range(int(a[-1])))]
                for x in {x for r in read for x in held.get(r, ())}:
                    self.readers[x].append(j)
        if any(op.startswith("CreateGenerator") for op, _ in self.code):
            # It hands a generator its parameters, which the generator itself can read as well.
            return False
        seen, todo = {k}, [k]
        while todo:
            for j in self.readers[todo.pop()]:
                if not IDLE.match(self.code[j][0]):
                    return True
                if j not in seen:
                    seen.add(j)
                    todo.append(j)
        return False

    def typed(self, k, r):
        """What `r` is the `typeof` of, or None."""
        fills = self.at.get(k, {}).get(r, ())
        if len(fills) != 1 or -1 in fills:
            return None
        (x,) = fills
        op, a = self.code[x]
        if op in ("Mov", "MovLong"):
            return self.typed(x, a[1])
        return self.register(x, a[1]) if op == "TypeOf" else None

    def value(self, k, depth):
        if depth < 0:
            return UNKNOWN
        if (k, depth) not in self.memo:
            self.memo[k, depth] = UNKNOWN  # a loop's own value
            v = self.made(k, depth)
            opaque = v.startswith("__") or v in ("{}", "require")
            self.memo[k, depth] = UNKNOWN if opaque else v
        return self.memo[k, depth]

    def made(self, k, depth):
        op, a = self.code[k]
        if self.loads and k in self.loads:
            return f"mod${self.loads[k]}"

        def of(i):
            return self.register(k, a[i], depth - 1)

        if op in ("Mov", "MovLong", "ToNumeric", "ToNumber"):
            return self.register(k, a[1], depth)
        if op == "SelectObject":
            return self.register(k, a[2], depth)
        if op.startswith("LoadConst"):
            v = CONSTANTS.get(op.removeprefix("LoadConst")) or (a[1] if len(a) > 1 else UNKNOWN)
            return re.sub(r"^(-?\d+)\.0$", r"\1", v)
        if op.startswith("LoadParam"):
            return "this" if a[1] == "0" else f"arg{int(a[1]) - 1}"
        if op.startswith("LoadThis") or op == "CoerceThisNS":
            return "this"
        if op == "GetGlobalObject":
            return "global"
        if op.startswith("TryGetById"):
            name = a[-1].strip('"')
            # A variable our text could not declare, or one a wrapped module leaves free.
            return UNKNOWN if name.startswith("closure_") else "global" if name == "globalThis" else name
        if op.startswith("GetById"):
            name = a[-1].strip('"')
            return name if of(1) == "global" else f"{of(1)}.{name}"
        if op == "GetByIndex":
            return f"{of(1)}[{a[2]}]"
        if op.startswith("GetByVal"):
            i = of(2)
            return f"{of(1)}." + i.strip('"') if re.fullmatch(r'"[\w$]+"', i) else f"{of(1)}[{i}]"
        if op in ("Inc", "Dec"):
            return f"({of(1)}{'+' if op == 'Inc' else '-'}1)"
        if op in OPS:
            x, y = of(1), of(2)
            if OPS[op] in EITHER_WAY:
                x, y = sorted((x, y))
            return ("!" if op in ("Neq", "StrictNeq") else "") + f"({x}{OPS[op]}{y})"
        if op in ("Not", "Negate", "BitNot"):
            x = of(1)
            if op == "Not" and x.startswith("!("):
                return x[1:]
            return {"Not": "!", "Negate": "-", "BitNot": "~"}[op] + x
        if op == "TypeOf":
            return "typeof"
        if re.match(r"Call\d|Call$|CallL", op):
            f = plain(of(1))
            if f == "fn" or (f.endswith(".concat") and "Hermes" in f):
                return UNKNOWN
            if f.rsplit(".", 1)[-1] in ELEMENT:
                return "jsx()"
            if f.endswith(".default") and len(a) == 4 and self.register(k, a[3], depth - 1) == "fn":
                # Babel's `_asyncToGenerator(function* …)`: an `async` function in our text.
                return "fn"
            return UNKNOWN if f == "Object.create" else f + "()"
        if op.startswith(("Construct", "CallWithNew")):
            return "new " + of(1)
        if op.startswith("NewArray"):
            return "[]"
        if op.startswith(("CreateClosure", "CreateGenerator", "CreateAsync")):
            return "fn"
        return "re" if op == "CreateRegExp" else UNKNOWN


def in_loops(after):
    """The instructions that can run again: those on a cycle of the function's graph (Tarjan's)."""
    if all(t > k for k, to in enumerate(after) for t in to):
        return set()
    order, low, path, on, out = {}, {}, [], set(), set()
    for root in range(len(after)):
        if root in order:
            continue
        todo = [(root, 0)]
        while todo:
            k, i = todo.pop()
            if i == 0:
                order[k] = low[k] = len(order)
                path.append(k)
                on.add(k)
            else:
                low[k] = min(low[k], low[after[k][i - 1]])
            while i < len(after[k]):
                t = after[k][i]
                i += 1
                if t not in order:
                    todo += [(k, i), (t, 0)]
                    break
                if t in on:
                    low[k] = min(low[k], order[t])
            else:
                if low[k] == order[k]:
                    again = path[-1] != k or k in after[k]
                    last = None
                    while last != k:
                        last = path.pop()
                        on.discard(last)
                        if again:
                            out.add(last)
    return out


class Done(dict):
    """What a function does, with its inputs and how often, and the same by name in and out of loops."""

    def __init__(self, facts, inside, outside, apart, on_it, loose):
        super().__init__(facts)
        self.inside, self.outside = inside, outside
        # The methods called without their object, and on it; and the first with imports.
        self.apart, self.on_it, self.loose = apart, on_it, loose

    def __reduce__(self):
        return Done, (dict(self), self.inside, self.outside, self.apart, self.on_it, self.loose)


def by_name(op, a, values, k):
    """What an instruction does, by name alone, or None."""
    if op.startswith("GetById"):
        return "read ." + a[-1].strip('"')
    if op == "GetByIndex" or op.startswith("GetByVal"):
        return "read []"
    if op in OPS:
        return OPS[op]
    if op in ("Inc", "Dec"):
        return "+" if op == "Inc" else "-"
    if re.match(r"Call\d$|Call$|CallLong$", op):
        name = plain(values.register(k, a[1])).rsplit(".", 1)[-1]
        return "call ." + name if re.fullmatch(r"[\w$]+", name) and name not in OTHER_FORM else None
    return None


def filled(values, k, r):
    """The instructions that fill `r` before `k`, past the moves; -1 for one that is not known."""
    out, seen, todo = set(), set(), [(k, r)]
    while todo:
        k, r = todo.pop()
        for x in values.at.get(k, {}).get(r) or (-1,):
            if x in seen:
                continue
            seen.add(x)
            if x >= 0 and values.code[x][0] in ("Mov", "MovLong"):
                todo.append((x, values.code[x][1][1]))
            else:
                out.add(x)
    return out


def of_a_module(values, k, r, depth=6):
    """Whether `r` may hold a module or something in one: what an environment holds mostly does."""

    def loads(k, depth):
        """`require(1204)`, `require(dependencyMap[3])`, or a helper's call around one."""
        op, a = values.code[k]
        if not re.match(r"Call\d$", op) or not depth:
            return False
        for x in (x for r in a[3:] for x in filled(values, k, r)):
            op, a = values.code[x] if x >= 0 else ("", ())
            if op == "GetByIndex" or op.startswith(("LoadConst", "GetByVal")) and (
                values.value(x, 1).isdigit() or re.search(r"\[\d+\]$", values.value(x, 2))
            ):
                return True
            if op.startswith("Call") and loads(x, depth - 1):
                return True
        return False

    for x in filled(values, k, r):
        op, a = values.code[x] if x >= 0 else ("", ())
        if op.startswith(("LoadParam", "LoadThis", "CoerceThis", "NewArray", "NewObject", "Construct")):
            continue
        if op == "GetByIndex" or op.startswith("GetByVal"):
            continue
        if op.startswith("GetById") and depth and not of_a_module(values, x, a[1], depth - 1):
            continue
        if op.startswith("Call") and not loads(x, 3):
            continue
        return True
    return False


def taken_off(values, k, f, this):
    """The name of a method read off an object and called at `k`, and whether the call passes no
    `this`, and whether it is an import's; or None."""
    names, apart, a_module = set(), set(), False
    for x in filled(values, k, f):
        op, a = values.code[x] if x >= 0 else ("", ())
        by_key = op == "GetByIndex" or op.startswith("GetByVal")
        if not by_key and not op.startswith("GetById"):
            return None
        a_module |= not by_key and of_a_module(values, x, a[1])
        names.add("[]" if by_key else "." + a[-1].strip('"'))
    for x in filled(values, k, this):
        apart.add(x >= 0 and values.code[x][0] == "LoadConstUndefined")
    return (names.pop(), apart.pop(), a_module) if len(names) == len(apart) == 1 else None


def plain(f):
    """`f.call(…)` does what `f(…)` does."""
    while f.endswith(".call"):
        f = f[:-5]
    return f


def types(mask):
    """The types a `TypeOfIs` asks for, the same for a test and for its opposite."""
    mask = min(mask, 511 ^ mask, key=lambda m: (m.bit_count(), m))
    return "|".join(t for i, t in enumerate(TYPES) if mask >> i & 1).replace("object|null", "object")


def called(f, this, args):
    """The fact of a call, or None for one that says nothing or prints another way."""
    while f.endswith(".call") and args and this == f[:-5]:
        f, this, args = f[:-5], args[0], args[1:]
    if f.rsplit(".", 1)[-1] in ELEMENT and args:
        return None if args[0] in SMALL else ("jsx", args[0])
    if f.endswith(".default") and args == ["fn"]:
        return None
    receiver = re.sub(r"(\.[\w$]+|\[[^\[\]]*\])$", "", f)
    if this in ("undefined", "0", "null", "global", UNKNOWN) or same(receiver, this):
        this = "-"
    if f in (UNKNOWN, "require") and len(args) == 1 and A_MODULE.match(args[0]):
        return None
    if len(args) == 3 and args[1] == "?.paths":
        args = args[:2]
    if f.endswith(".apply") and len(args) == 2:
        return ("apply", f, this, *args)
    if f.rsplit(".", 1)[-1] in OTHER_FORM:
        return None
    return ("call", f, this, *args)


def operations(lines, loads=None):
    """What one function does, each with its inputs, in the order it is written, and how often. With
    `loads` (module_check.py) also what it reads off a module."""
    values = Values(lines, loads)
    code = values.code
    highest = max((int(x[1:]) for _, a in code for x in a if REGISTER.match(x)), default=0)
    facts, inside, outside, apart, on_it, loose = (Counter() for _ in range(6))
    for k, (op, a) in enumerate(code):
        if k not in values.at:
            continue
        if loads is not None and op.startswith("GetById"):
            facts["of", values.register(k, a[1]), a[-1].strip('"')] += 1
        if name := by_name(op, a, values, k):
            (inside if k in values.looped else outside)[name] += 1
        if re.match(r"Call\d$|Call$|CallLong$", op):
            this = a[2] if op[4:].isdigit() else f"r{highest}"
            if off := taken_off(values, k, a[1], this):
                name, free, a_module = off
                loose["call " + name] += free
                if not a_module:
                    (apart if free else on_it)["call " + name] += 1
        if also := simple(op, a, values, k):
            if not SAYS_NOTHING.fullmatch(also[-1]):
                facts[also] += 1
            elif also[0].startswith(("own.", "put[")):
                # The key is filled, with what is not known here.
                facts[also[0], UNKNOWN] += 1
        short = op.removesuffix("Long")
        jump = short if short in JUMPS else short.removesuffix("N")
        if re.match(r"Call\d$", op):
            f, this, *args = (values.register(k, r) for r in a[1:])
            facts[called(f, this, args)] += 1
        elif op in ("Call", "CallLong") or op.startswith("Construct"):
            # The arguments are the highest registers, the receiver on top.
            args = [values.register(k, f"r{highest - i}") for i in range(int(a[2]))]
            f = values.register(k, a[1])
            facts[called(f, args[0], args[1:]) if op.startswith("Call") else ("new", f, *args[1:])] += 1
        elif short in ("TypeOfIs", "JmpTypeOfIs"):
            facts[asked(values.register(k, a[1]), types(int(a[2])))] += 1
        elif op.startswith(("PutById", "TryPutById")):
            of = values.register(k, a[0])
            if of not in ("global", "[]") and not of.startswith("new"):
                facts["put." + a[-1].strip('"'), of, values.register(k, a[1])] += 1
        else:
            if jump in JUMPS:
                what, x, y = JUMPS[jump], values.register(k, a[1]), values.register(k, a[2])
            elif op in OPS:
                what, x, y = OPS[op], values.register(k, a[1]), values.register(k, a[2])
            elif op in ("Inc", "Dec"):
                what, x, y = "+" if op == "Inc" else "-", values.register(k, a[1]), "1"
            else:
                continue
            if "typeof" in (x, y):
                # `typeof x === "string"` before v98, and after it where one `typeof` has many tests.
                r, name = (a[1], y) if x == "typeof" else (a[2], x)
                if name.strip('"') in TYPES and (on := values.typed(k, r)) is not None:
                    facts[asked(on, name.strip('"'))] += 1
                continue
            if {x, y} <= SMALL:
                continue
            if what in (">", ">="):
                what, x, y = "<" + what[1:], y, x
            if what in EITHER_WAY:
                x, y = sorted((x, y))
            facts[what, x, y] += 1
    facts.pop(None, None)
    return Done(facts, inside, outside, apart, on_it, loose)


def simple(op, a, values, k):
    """What an instruction that compares and calls nothing says: the parameter it reads, the value it
    tests, returns, throws, or gives a key of a new object. An expression there says no more: its parts
    are facts already."""
    short = op.removesuffix("Long")
    if short == "LoadParam" and a[1] != "0":
        return ("param", f"arg{int(a[1]) - 1}") if values.goes_on(k) else None
    if short in ("JmpTrue", "JmpFalse", "JmpUndefined"):
        x = values.register(k, a[1]).lstrip("!")
        return None if WEAK_TEST.fullmatch(x) else ("test", x)
    if op in ("Ret", "Throw"):
        return ("return" if op == "Ret" else "throw", values.register(k, a[0]))
    if op.startswith("PutOwnBySlotIdx"):
        key = values.key_at(k, a[0], int(a[2]))
        if key is None:
            return None
    elif op.startswith(("PutNewOwnById", "PutOwnById", "DefineOwnById", "PutNewOwnNEById")):
        key = a[-1]
    elif op.startswith(("PutByVal", "PutOwnByVal", "DefineOwnByVal")):
        value, key = (a[1], a[2]) if "Own" in op else (a[2], a[1])
        key = values.register(k, key)
        if key.isdigit():
            return (f"put[{key}]", values.register(k, value))
        if not re.fullmatch(r'"[^"]*"', key):
            return ("put", key, values.register(k, value))
        a = [a[0], value]
    else:
        return None
    # recompile_wrap.mjs writes an element's children and key its own way.
    key = key.strip('"')
    return None if key in ("children", "key") else ("own." + key, values.register(k, a[1]))


def asked(x, kinds):
    """The fact of a `typeof` test."""
    if x == UNKNOWN:
        return None
    return ("typeof", x, kinds)


def totals(facts):
    """How often a function does each sort of thing, a call by the name called."""
    out = Counter()
    for f, times in facts.items():
        out[sort(f)] += times
    return out


def sort(f):
    return (f[0], len(f), f[1].rsplit(".", 1)[-1] if f[0] in ("call", "new") else "")


def near(x, facts):
    """Those of `facts` that are `x` with one input changed."""
    out = []
    for y in facts:
        if y[0] == x[0] and len(x) == len(y):
            both = list(zip(x[1:], y[1:], strict=True))
            other = [z for z in both if not same(*z)]
            if len(other) != 1:
                continue
            # hermesc passes `undefined` for an argument the function called does not read, and our
            # text has a plain `async` function where the app wraps a generator.
            odd = {"undefined", "fn"} & set(other[0])
            # What stays the same must say something: `?` is the same as anything.
            told = x[0] == "typeof" or any(
                p == q and p not in ("-", UNKNOWN) and not isinstance(p, Either) for p, q in both
            )
            if told and not odd:
                out.append(y)
    return out


def doubled(a, ours, new, gone):
    """Where one side does an operation twice and the other changes an input of one, both doing as
    many of the sort: `(the app's or None, ours or None, those it is near to)`."""
    counts = None

    def as_many(x):
        nonlocal counts
        counts = counts or [totals(o) for o in (a, *ours)]
        return len({c[sort(x)] for c in counts}) == 1

    for y in new:
        if "undefined()" in y or any(x[0] == y[0] and len(x) == len(y) for x in gone):
            continue
        like = near(y, a)
        if like and as_many(y):
            yield None, y, like
    for x in gone:
        if any(y[0] == x[0] for y in new):
            continue
        like = [y for y in near(x, ours[0]) if all(o.get(y, 0) > a.get(y, 0) for o in ours)]
        if like and as_many(x):
            yield x, None, like


def functions(lines, module_of, loads=None):
    """`{module: {function id: operations}}` for the functions `module_of` knows; None for a long one."""
    out, body, f = defaultdict(dict), [], None

    def close():
        if f in module_of:
            out[module_of[f]][f] = operations(body, loads if loads is None else loads.get(f, {})) if len(body) <= MOST else None

    for line in lines:
        if line.startswith("function "):
            close()
            f, body = int(wc.HEAD.match(line)[1]), []
        elif f in module_of and not (line := line.strip()).startswith(";"):
            body.append(line)
    close()
    return dict(out)


def name_imports(side, deps):
    """Put the module an `import("./x")` loads in place of where the module's list of dependencies has
    it: `asyncRequire(?[8], ?.paths)` is of `?[12600]`. `deps` is the app's lists, or for our text
    those recompile_wrap.mjs made. A call of ours not printed as an import has the id itself."""
    for m, fs in side.items():
        for facts in fs.values():
            for x in [x for x in facts or () if "?.paths" in x[1:]]:
                at = x.index("?.paths") - 1
                i, known = AN_INDEX.fullmatch(x[at]), deps.get(m) or ()
                of = x[at] if x[at].isdigit() else known[int(i[1])] if i and int(i[1]) < len(known) else None
                if x[0] == "call" and of is not None:
                    y = (*x[:at], f"?[{of}]", *x[at + 1 :])
                    facts[y] = facts.get(y, 0) + facts.pop(x)


def app_pieces(dis, count):
    """The disassembly in `count` byte ranges, each starting at a function."""
    size, starts = os.path.getsize(dis), [0]
    with open(dis, "rb") as f:
        for i in range(1, count):
            f.seek(size * i // count)
            f.readline()
            while (line := f.readline()) and not line.startswith(b"function "):
                pass
            starts.append(f.tell() - len(line))
    return [(dis, a, b) for a, b in zip(starts, [*starts[1:], size], strict=True) if a < b]


def app_functions(piece, module_of, loads=None):
    dis, start, end = piece
    with open(dis, "rb") as f:
        f.seek(start)
        lines = f.read(end - start).decode("utf-8", "replace").split("\n")
    return functions(lines, module_of, loads)


def modules_of(found):
    """Function id to module, from what work_check.functions returns, without the module bodies."""
    return {f: m for m, fs in found.items() for f, name, _ in fs if name != "<module>"}


@lru_cache(1 << 16)
def same(p, q):
    """Whether two values may be one: `?` is anything, also inside another."""
    if isinstance(p, Either) or isinstance(q, Either):
        if not (isinstance(p, Either) and isinstance(q, Either)):
            return True

        def telling(ways):
            return [x for x in ways if x not in SAYS_LITTLE and "()" not in x and UNKNOWN not in x]

        return all(any(same(x, y) for y in q.ways) for x in telling(p.ways)) or all(
            any(same(x, y) for y in p.ways) for x in telling(q.ways)
        )
    # A global read through a variable that holds the global object is `?.X`.
    if p == q or UNKNOWN in (p, q) or p == "?." + q or q == "?." + p:
        return True

    if UNKNOWN in p and UNKNOWN in q and p.split(UNKNOWN)[-1][-8:] == q.split(UNKNOWN)[-1][-8:]:
        return True
    return (UNKNOWN in p and fits(p, q)) or (UNKNOWN in q and fits(q, p))


def fits(pattern, text):
    """Whether `text` is `pattern` with something, or nothing, for each `?`."""
    first, *middle, last = pattern.split(UNKNOWN)
    at, end = len(first), len(text) - len(last)
    if at > end or not text.startswith(first) or not text.endswith(last):
        return False
    for part in middle:
        at = text.find(part, at, end)
        if at < 0:
            return False
        at += len(part)
    return True


def match(p, q):
    if p[0] != q[0] or len(p) != len(q):
        return False
    if all(map(same, p[1:], q[1:])):
        return True
    return p[0] in EITHER_WAY and same(p[1], q[2]) and same(p[2], q[1])


def without(facts, others):
    """The facts no other one matches."""
    known, by_kind = set(others), defaultdict(list)
    for g in others:
        by_kind[g[0], len(g)].append(g)
    return [f for f in facts if f not in known and not any(match(f, g) for g in by_kind[f[0], len(f)])]


def pairs(app, ours, app_inputs, our_inputs):
    """Our function for each of the app's: work_check.pair's, and among those that count the same,
    the one whose inputs are closest."""
    once = [Counter(f[1] for f in side) for side in (app, ours)]
    named = {f[1]: f for f in ours if f[1] and once[0][f[1]] == once[1][f[1]] == 1}
    pool = defaultdict(list)
    for f in ours:
        if f[1] not in named:
            pool[frozenset(f[2].items())].append(f)
    out, left = {}, []

    def apart(f, g):
        a, b = app_inputs.get(f[0]), our_inputs.get(g[0])
        return 99 if a is None or b is None else len(without(a, b)) + len(without(b, a))

    for f in app:
        if f[1] in named:
            out[f[0]] = named[f[1]][0]
            continue
        alike = pool[frozenset(f[2].items())]
        if alike:
            best = min(range(min(len(alike), 12)), key=lambda i: apart(f, alike[i])) if len(alike) > 1 else 0
            out[f[0]] = alike.pop(best)[0]
        else:
            left.append(f)
    rest = [f for fs in pool.values() for f in fs]
    if left and rest:
        out.update((a[0], b[0]) for a, b in wc.pair(left, rest)[1])
    return out


def paired_again(bad, app, inputs, found):
    """Those of the functions `bad` that no other function of ours, with no partner of its own, does
    exactly as: of many like ones (`(x) => x.a`), the counts alone often pair the wrong two. The one
    it was paired with must do what some function of the app's does, or that one is the fault."""

    def like(a, b):
        as_often = all(getattr(a, x) == getattr(b, x) for x in ("inside", "outside", "apart", "on_it"))
        return as_often and not without(a, b) and not without(b, a)

    for side, to in zip(inputs[1:], found, strict=True):
        taken = {to[f] for f, *_ in app if f in to and f not in bad}
        pool = defaultdict(list)
        for g, facts in side.items():
            if facts is not None and g not in taken:
                pool[frozenset(Counter(x[0] for x in facts).items())].append(g)
        for f in sorted(bad):
            a = inputs[0][f]
            was = side.get(to.get(f))
            if was is None or not any(x is not None and like(x, was) for x in inputs[0].values()):
                continue
            alike = pool[frozenset(Counter(x[0] for x in a).items())]
            for i, g in enumerate(alike[:SPARE]):
                if g != to[f] and like(a, side[g]):
                    del alike[i]
                    bad = bad - {f}
                    break
    return bad


def compare(modules):
    """The rows of some modules, each `(id, (app, ours, ours without inlining), their operations)`."""
    rows, n = [], Counter()
    for m, sides, inputs in modules:
        app, *prints = sides
        found = [pairs(app, p, inputs[0], x) for p, x in zip(prints, inputs[1:], strict=True)]
        before = len(rows)
        for f, name, _ in app:
            a = inputs[0].get(f)
            ours = [x[to[f]] for to, x in zip(found, inputs[1:], strict=True) if x.get(to.get(f)) is not None]
            if a is None or not ours:
                n["not compared"] += name != "<module>"
                continue
            n["compared"] += 1
            for x, times in a.inside.items():
                if all(o.inside[x] < times and o.outside[x] > a.outside[x] for o in ours):
                    note = f"{name}: {times} in the app, {max(o.inside[x] for o in ours)} in ours"
                    rows.append((m, f, "IN A LOOP " + x, 1, note))
            for x, times in a.apart.items():
                if all(o.loose[x] < times and o.on_it[x] > a.on_it[x] for o in ours):
                    note = f"{name}: {times} in the app, {max(o.loose[x] for o in ours)} in ours"
                    rows.append((m, f, "WITHOUT ITS OBJECT " + x, 1, note))
            # What hermesc inlines is in one of our two compiles and not in the other.
            lost = [set(without(a, o)) for o in ours]
            gone = [x for x in a if all(x in o for o in lost)]
            new = [x for x in without(ours[0], a) if len(ours) == 1 or any(match(x, y) for y in ours[1])]
            for x, y, like in doubled(a, ours, new, gone):
                note = "; ".join(" ".join(z) for z in like[:3])
                if x:
                    rows.append((m, f, " ".join(x), 1, f"{name}: ours twice {note}"))
                else:
                    rows.append((m, f, "ONLY OURS " + " ".join(y), 1, f"{name}: app {note}"))
            for x in gone:
                instead = [y for y in new if y[0] == x[0]]
                if x[-1] == UNKNOWN and len(x) == 2:
                    continue
                if x[0] == "param":
                    rows.append((m, f, " ".join(x), 1, f"{name}: ours does not read it"))
                elif instead:
                    note = "; ".join(" ".join(y) for y in instead[:3])
                    rows.append((m, f, " ".join(x), 1, f"{name}: ours {note}"))
        bad = {r[1] for r in rows[before:]}
        bad = bad and paired_again(bad, app, inputs, found)
        rows[before:] = [r for r in rows[before:] if r[1] in bad]
    return [(m, f, *(re.sub(r"\s+", " ", x)[:LONGEST] if isinstance(x, str) else x for x in r)) for m, f, *r in rows], n


def summed(rows, n):
    return f"inputs: {len(rows)} in {len({r[1] for r in rows})} functions of {n['compared']} compared"


def parts(app, ours, apart, inputs):
    """What `compare` takes, in parts for a pool."""
    both = [
        (m, (app[m], ours[m], apart.get(m, [])), tuple(x.get(m, {}) for x in inputs))
        for m in sorted(app.keys() & ours.keys())
    ]
    return [both[i : i + 100] for i in range(0, len(both), 100)]
