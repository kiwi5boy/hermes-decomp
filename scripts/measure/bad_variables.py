"""The variables a decompiled bundle prints badly, by variable and not by name.

usage: python -I bad_variables.py <pairs.tsv> <rows.tsv.vars> [<out.tsv>]

A naming change moves a broken reference from one name to another, so lists keyed
by name report old faults as new ones. Here a reference that nothing declares and
one that resolves to another variable count against the variable the bytecode
reads: `module<TAB>variable<TAB>count<TAB>printed as`, sorted.

<pairs.tsv> is undeclared.mjs's --module-dump; it decides what is undeclared.
<rows.tsv.vars> is the decompiler's own (HD_BINDCHECK_DUMP=rows.tsv, see
analysis/closure/bindings.rs); it says which variable a name stands for:
`slot F<function>:<slot>`, `param F<function>#<index>`,
`reg F<function>:<register>`, `made F<function>` (a binding a pass created).
A function the decompiler made itself is `around F<function>`, the first one it
creates: its own number changes with every other one that is made.
None of these depends on names. A reference without one (a global, text
recovered from a worklet's source) keeps its name as its key: `name <name>`.

A name nothing declares is no fault where the bytecode reads it off the global
object (`window`, `document`): the decompiler says so for each reference
(`global`), so no list of names decides it, and a lost variable called
`location` still counts. A global that a local of its name hides is a fault.
"""

import sys
from collections import defaultdict


def rows(path):
    with open(path, encoding="utf-8", newline="") as f:
        for line in f:
            line = line.rstrip("\r\n")
            if line:
                yield line.split("\t")


def bad_variables(pairs, variables):
    """{(module, variable): [count, {how it prints: count}]}"""
    out = defaultdict(lambda: [0, defaultdict(int)])
    free = defaultdict(list)

    def add(module, name, how, variable, n):
        if variable in ("global", "none"):
            variable = f"name {name}"
        row = out[module, variable]
        row[0] += n
        row[1][f"{name} ({how})"] += n

    for module, name, how, variable, n in variables:
        if how == "free":
            free[module, name].append((variable, int(n)))
        else:
            add(module, name, how, variable, int(n))
    for module, name, n in pairs:
        # The decompiler counts a function once per place it prints it for, so it
        # can hold more references than the text; what it cannot read, fewer.
        left = int(n)
        # Globals last: where the text holds fewer, they hide no lost variable.
        for variable, have in sorted(free[module, name], key=lambda v: (v[0] == "global", v)):
            take = min(left, have)
            if take and variable != "global":
                add(module, name, "undeclared", variable, take)
            left -= take
        if left:
            add(module, name, "undeclared", "none", left)
    return out


def main():
    if len(sys.argv) not in (3, 4):
        sys.exit(__doc__)
    found = bad_variables(rows(sys.argv[1]), rows(sys.argv[2]))
    text = "".join(
        f"{module}\t{variable}\t{n}\t{', '.join(sorted(names))}\n"
        for (module, variable), (n, names) in sorted(found.items())
    )
    if len(sys.argv) == 4:
        with open(sys.argv[3], "w", encoding="utf-8", newline="") as f:
            f.write(text)
    else:
        sys.stdout.reconfigure(encoding="utf-8", newline="")
        sys.stdout.write(text)


if __name__ == "__main__":
    main()
