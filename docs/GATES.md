# Checking a change: gates, names, snapshots, samples

How a change is checked in this fork, from fastest to slowest. Each step reads what
the one before it produced; none of them decompiles a bundle twice.

| Tier | Command | Time | What it says |
|---|---|---|---|
| unit + env fixtures | `cargo nextest run -p hbc-decomp` | minutes | the shape you fixed, in a 30-line program run on the real VM |
| gate | `bash scripts/build/gates.sh --nextest` | ~5 min | clippy, tests, round trip, parse check, ratchets on Equinox and CoachRX 2.1.233 |
| gate + samples | add `--sample` | +seconds | the sample modules of those bundles, against the latest snapshot |
| large ratchets | add `--bundles` | ~6.5 min in all | the other bundles too, three at once under the lock |
| compare | `bash scripts/measure/compare_snapshot.sh` | ~15 min | every bundle against the branch's latest snapshot, name by name |
| snapshot | `bash scripts/measure/snapshot.sh feat-s3` | ~15 min | the new baseline, after a merge |
| recompile | `python -I scripts/measure/recompile_check.py <bundle> <out.js> --report <tsv>` | ~1 min | our output, compiled again with the bundle's own hermesc, holds the names, strings, numbers and calls of the app's bytecode; the ratchets run it on every bundle they decompile and fail on lost text |

The large bundles cannot be sampled faster than a whole run: the analysis is
whole-program (most of Discord's run, about 6 minutes at `f35e2eb`, was 58 minutes
before the 2026-12-24 speed fixes), and
`--function N` skips it, so its output is not what the bundle run prints.

## The bad-variable ratchet

`output_ratchets.sh` fails on any variable of a module that prints badly and that
`scripts/build/bad_variables/<label>.tsv` does not list, and on any whose count of bad
references rose. Badly is one of two things: nothing declares the name it prints as
(`undeclared.mjs`), or JavaScript scoping resolves that name to another variable (below).

A row is `module, variable, count, printed as`. The variable is where the bytecode keeps it,
`slot F1258:4` (slot 4 of function 1258's scope), `param F12#1`, `reg F12:30`, so a naming
change that moves an old fault to another name is not a new row: the check only says how many
rows are "the same under another name". A total would hide a trade (ten fixed, three new ones
broken); this names each new one the run it appears. A reference with no variable (a global,
a worklet's own source) is listed by name. `scripts/measure/bad_variables.py` makes the rows.

An undeclared name is no row where the bytecode reads it off the global object (`window`, `document`,
`__DEV__`): the decompiler marks each such reference, so no list of names decides it. A lost variable
called `location` is still one, and so is a global hidden by a local of its name.

```bash
bash scripts/build/bad_variables.sh lower  <label>                       # rows went away: shrink the list
bash scripts/build/bad_variables.sh accept <label> <module> '<variable>' # deliberate (say why in the commit)
bash scripts/build/bad_variables.sh init   <label> [rows.tsv]            # rebuild a list wholesale (say why)
```

Each ratchet run keeps its rows in `target/ratchets/<label>.bad.tsv`, which `lower` and
`accept` read. A module is its Metro id; all orphan functions are module `orphan`.

What it does not say: a variable that printed undeclared (the line throws) and now prints as
another variable (it runs, and is wrong) is the same row. "printed as" shows which. A function
that makes a scope at several sites (a loop body, an inlined helper) has one row per slot for
all of them, so one site fixed and another broken by as many references cancel out.

### Pausing an app

### Comparisons of comparisons

`a !== (b === c)` printed without its parentheses compares `a !== b` with `c`: it parses, and does the same
work as often, so no other check sees it. The printer writes them on either side, and `const_assign.mjs`
counts the chains without (`chainedComparisons`; `--list` names the lines). None are allowed.

### Props left behind

`({ onPress: f() }); return <View onPress={f()} />` calls `f` twice: the props were copied into the element,
and the object stayed. `const_assign.mjs` counts the objects that nothing reads, hold a call, and are given again
in full to an element or object up to five statements later (`repeatedProps`; `--list` names the lines). None are allowed.

### Work counts

The same recompiled output, function by function: `output_ratchets.sh` also fails when a function
does a sum, a test or a named read more or less often than the app's, by more than
`scripts/build/work_counts/<label>.tsv` lists (`module, function, fact, by how much, note`). A
join printed twice shows here and nowhere else.

```bash
bash scripts/build/work_counts.sh lower  <label>                            # rows went away: shrink the list
bash scripts/build/work_counts.sh accept <label> <module> <function> <fact> # no fault (say why in the commit)
```

The lists were written from a run and few of their rows were read, so a listed row says nothing
about whether it is a fault: a block hermesc copied, a folded constant and two functions paired
wrongly are in there with sums we print twice. A store (`put .name`, `put []`) is a row only when our
function makes it fewer times than the app's and at least once: of `d[31] &= 127; d[31] |= 64` the first
was once lost. The other counts of stores, and those of calls, indexed reads and throws, are in
`work_check.py --rows` only. The `const require = globalThis.__r;` line we print over a module that keeps
a `require(…)` stands for the loader Metro passes in, and is compiled as that, not as a read of `__r`.

The fact `calls in a try` compares where the calls are, not how many: a row says that calls the app makes
outside a `try` are inside one in our function, whose `catch` then runs for their errors (`app 2, ours 3`), or
the other way round. A call one side makes more often is no row. The `try` depth comes from `disasm --tries`,
which leaves out the handlers that only close a `for...of`'s iterator.

### Inputs

A sum of the wrong two variables has the right count. `scripts/measure/input_check.py` follows each
register back to what filled it, on both sides, and `output_ratchets.sh` fails when a function does a
comparison, a sum, a `typeof` test, a call or a named store on another value than the app's function does and
`scripts/build/inputs/<label>.tsv` (`module, function, the app's operation, 1, ours`) does not list it.
Where the app does two that differ in one input and ours does one of them twice, the row says `ours twice`,
or `ONLY OURS` when it is the app that repeats itself. `f.call(…)` counts as `f(…)`.
A row `WITHOUT ITS OBJECT call .m` is a method the app calls with no `this` (`const { m } = o; m(x)`) and ours on
its object; an import's function, which prints `mod.fn(x)`, is no row.
`call ?() - ?[12600] ?.paths` is an `import(…)` of module 12600, looked up in the module's own list of dependencies.
Where nothing is compared or called, it looks at what a function tests, returns and throws (`test`, `return`,
`throw`), what it puts at a key (`own.key`, `put[3]`) and the type of an element (`jsx`). `param arg1` is a
parameter the app uses and ours does not. hermesc drops one that every caller gives the same value, and inlines
functions, so most of those rows are no fault: see whether our text uses it.
`inputs.sh` has `lower` and `accept` like the other lists.

A value it cannot follow is `?` and fits any: one from a closure variable, a module, an object literal, a
register filled two ways. So it says nothing about which closure variable is read. An operation only one
side does is no row (the work counts have those), nor are a module's own body, a function of over
15,000 instructions, and what differs only with hermesc's inlining on or off. Most listed rows are hermesc's
doing: a value read again where the app kept it, a branch folded, two functions of one shape paired wrongly.

A row whose size is `paused` keeps its limits and lists but is skipped, also with `--bundles`.
`output_ratchets.sh --only <label>` still runs it: do that before setting it back to `large`.

### Samples of large-app regressions

When a fault shows only on a large app, cut its shape down to a small bundle:
`crates/hbc-decomp/tests/fixtures/bundles/<name>.js` with its `__d(...)` modules, compiled with
`hermesc -O -emit-binary -out <name>.vNN.hbc` for v98 and v99, a `sample-<name>-vNN` row in
`output_baseline.tsv`, and a list per row in `bad_variables/` and `recompile_losses/` (empty once
fixed). Check that it fails on the build that had the fault. Every quick ratchet then runs it.

### Names that mean another variable

A name can be declared and mean another variable:
`onPress={function onPress() { onPress(); }}` calls itself, where the bytecode calls the
captured `onPress`. The decompiler checks for that itself (`analysis/closure/bindings.rs`,
on under `RUST_LOG=bindcheck=debug`; output does not change). It walks the bodies as they
printed, resolves every reference to the declaration JavaScript scoping picks (parameters,
`let`/`const`, blocks, loop heads, catch parameters, classes, a function expression's own name,
module-level names and imports) and compares the variable each one carries (`Var.slot`,
`Var.local`) with the declaration's.

The kind in "printed as" is `<declaration><-<variable>`: `self<-capture` is the case above,
`param<-param` a second parameter printed as the first, `local<-global` a local that hides
`Promise`.

To see which function and which two variables a row is, run the bundle with
`HD_BINDCHECK_DUMP=rows.tsv RUST_LOG=bindcheck=trace ... --no-cache` and read `rows.tsv.detail`
(module, name, kind, declaring function, whose value is there, reading function, whose value it
wants, count).

**Names an allocator would choose** (`closure/bindings/shadow.rs`, IDENTITY_PLAN.md A4a): the same walk under
`RUST_LOG=alloc=debug ... --no-cache` counts variables whose name would differ, by class; `HD_ALLOC_DUMP=rows.tsv`
writes them (`module, class, function, variable, today, chosen`). Log only: the output does not change.

Two variables may share a name and a declaration where that reads the same: one's last read
comes before the other's first write (`bindings/flow.rs`), or a rule in `ir/merges.rs` shows
they hold one value (a parameter and the slot it is stored into, two copies of `this`). Each
rule says why it is sound; a merge none of them covers is reported. A body several functions
create is stamped with one creator's slots; at each site they are read as the slots of the
creator printing it (`CreationSites`).

What it cannot see:

- a reference or a declaration with no identity. The ratchet prints the coverage: references
  compared, of those that resolve, then references with no identity and references to a
  declaration that has none;
- a statement that runs twice or in the wrong order, or a read that now comes before its write;
- a wrong identity: it trusts the stamps, so a pass that puts another variable's on a reference
  misleads it;
- which copy a shared body reads where one function creates it on several scopes: any of them
  is accepted;
- functions printed from recovered worklet source ("functions unread").

## Used before declared

A name can be declared and still throw: `const get = ArrayBuffer.prototype…` above `export const
ArrayBuffer`. `scripts/measure/tdz.mjs <out.js> [<rows.tsv>]` counts uses of a `let`, `const` or
`class` above its declaration in the same function, and a column of `output_baseline.tsv`
is its ceiling. A use in a nested function is not counted there, as it may run later;
`scripts/measure/early_calls.mjs`, in the same column, counts those a call above the declaration
reaches (by name, where it stands, or through `map`, `reduce` and the like). The rows of the last
gate run are in `target/ratchets/<label>.early.tsv` and `<label>.early_calls.tsv`.

`scripts/measure/early_exports.mjs`, in that column too, counts `exports.X` used by code that runs
while the module loads, above the `export` of X (`<label>.early_exports.tsv`).

## Shared by every round of a loop

`scripts/measure/loop_captures.mjs <out.js> [<rows.tsv>]` counts variables declared above a loop that
each round sets anew and a function made in the round reads. It is no gate: Hermes itself gives a
`const` of a loop one variable a call, so a row is wrong only where the bytecode builds an environment
in the loop. Read the `kept` rows; a function used up in its round does no harm.

## Never set, hidden, and out of order

Two more columns of `output_baseline.tsv`, and a list:

- **Never set:** `scripts/measure/never.mjs <out.js> [<rows.tsv>]` counts a `let` that is read but
  never given a value. The declaration check passes it, and every read is `undefined`. The gate
  counts the `called` and `property` rows, which throw if they run. `tested` rows are mostly the
  app's own optional arguments, and `unused` ones are leftover copies.
- **Out of order:** `recompile_check.py --order <rows.tsv>` lists straight-line stretches of code
  that hold the same calls and stores as the app's in another order (`effect`; `read` rows, where
  only a property read moved, are listed but not gated). About 40-46% of the stretches can be
  compared; the rest differ in content. A called function keeps the name it was read by past an `if`, where every
  way there gives the same one. Two functions both sides have by name are not compared with each other
  (`renderIOS` with `renderAndroid`); `scripts/measure/order_test.py` holds what must be found. A slot filled with `undefined` is not counted as a store. Placement hermesc is free to choose shows too, so a row is a
  place to read and not a bug by itself. The gate fails on a row that `scripts/build/out_of_order/<label>.tsv`
  does not list (`module, function, the app's order, 1, our order`; `F123` is a function without a name). It was
  a ceiling until 2026-12-30, and a new row could take the place of a fixed one unseen. `out_of_order.sh`
  has `lower` and `accept` like the other lists.
- **Hidden:** `scripts/measure/hidden.mjs <out.js> [<rows.tsv>]` counts variables read before anything
  can have set them. `hidden` rows have the name of an outer variable, which the code may have meant (a
  module's cache behind a `let` of the function's own). `throws` rows are `X.y` or `X()` above the
  write that gives `X` its value. `looped` rows are read in a loop before the write further down it, with
  no value in the first round. `lost` rows are given a parameter and never read: a setter's store into an
  outer variable that became a local. `value` rows are variables named `NaN` or `Infinity`. Temporaries
  (`tmp5`) are left out. The rows left are the app's own `undefined`. A store of anything but a parameter
  is not checked: about 1,000 to 7,000 values an app are named and never read, and none can be told from a
  lost one by its text.

- **Unmatched cleanups:** a v98 or v99 generator can be rebuilt in several ways, and the one is taken whose
  cleanups run where the app's do. Where none was seen to, the best guess is printed, which may skip one. The
  gate fails on such a function that `scripts/build/unfit_machines/<label>.tsv` does not list; no list means
  none. Read it beside its bytecode before `unfit_machines.sh accept`: the ten listed were, and are right. A v96
  generator is listed where stopping it early would do something no `finally` of it does, or where a `finally` that
  runs then is printed as a `catch`.

- **Module loaders:** Metro gives a module three loaders: `require` returns all a module exports, `importDefault` its default export,
  `importAll` a namespace object. `import X` stands for `importDefault`, `import * as X` for the other two. `loader_check.py` reads from the bytecode
  which one each module calls for each dependency, and fails on a call printed with another, on an import of another form, or on one import standing for
  two loaders' values. None is allowed. A module that loads an id kept in a variable is not judged (14 in six of the apps). `scripts/measure/loader_test.py`
  holds what must be found.

- **Another module:** `module_check.py` compares what each function does with each module it uses. The app loads a module where it uses it, and our text imports it at the top;
  the check gives both the module's id, compiles our text and pairs the functions as the input comparison does. It fails where ours does the app's thing with another
  module: `of mod$1212 intl: ours of mod$1213 intl`. None is allowed. It does not see a module's own body, a module the app keeps where it can't be followed, or two functions
  swapped that are alike but for the module. A worklet's import is left out. `scripts/measure/module_test.py` holds what must be found.

The rows of the last run are in `target/ratchets/<label>.never.tsv`, `<label>.order.tsv`
and `<label>.hidden.tsv`.

## The lost-text ratchet

The two above see a name that is wrong, not code that is missing. `output_ratchets.sh` also
compiles each output again and fails on any text (a name, a string, a regular expression) that
the app's module uses and ours holds nowhere, and on any module hermesc refuses, unless
`scripts/build/recompile_losses/<label>.tsv` lists it (`module, kind, text, 1`).

```bash
bash scripts/build/recompile_losses.sh lower  <label>                        # rows went away: shrink the list
bash scripts/build/recompile_losses.sh accept <label> <module> <kind> <text> # no loss (say why in the commit)
```

Most listed rows are no defect: a property read nothing uses, a comparison the compiler
folded, a require path, an object nothing reads. It needs the hermesc of the bundle's bytecode
version (`HERMESC_V<version>`, or `C:/src/hermes-v<version>`); without one it says it did not
check. A lost value whose text is elsewhere in the module does not show: the full report
(`recompile.tsv` in a kept run) lists those as `lost` without `gone`.

## Snapshots

After each merge to `feat/s3` that changes decompiler code (not docs or scripts), run
`bash scripts/measure/snapshot.sh feat-s3` on the merged tree. It takes about 15 minutes
(843 s at `2604dd7`, lock waits included), so when several branches merge together, take one
snapshot after the last of them. On a branch,
use the env fixtures and the normal gate with `--sample` (about 5 minutes), and run the large
bundles (`--bundles` or `compare_snapshot.sh`) once per batch of fixes, not per commit. It keeps, per bundle, the output, the bad variables, the B2 copy
census (copies called in all and per original) and the ratchet line, under
`$HD_SNAPSHOT_ROOT/<commit>/` (default `hd-snapshots` beside the main checkout,
`../hd-snapshots` here), and points `feat-s3.latest` at it.

A branch then compares against that one baseline, never against an older output
lying around:

```bash
bash scripts/measure/compare_snapshot.sh                 # build, decompile, compare (all bundles the snapshot has)
bash scripts/measure/compare_snapshot.sh --only coachrx-2.1.233
bash scripts/measure/compare_snapshot.sh --dirs <base dir> <new dir>   # two kept runs, no decompile
```

Read `NEW`/`MORE` first, then any original that lost copies, then the ratchet lines,
then the sample diffs.

## Sample modules

`scripts/build/sample_modules.tsv` lists the modules recent fixes aimed at
(dispatchSocketMessage, handleUpload, jQuery's mightThrow, …). Whenever a bundle is
decompiled by the gate with `--sample` or by `compare_snapshot.sh`, each listed
module is shown as `same` or `+a -b lines` against the snapshot, with its undeclared
names; the diffs land in `<gate log dir>/samples/<label>/`. Add the module a fix
targets when the fix lands. On its own:

```bash
bash scripts/measure/sample_check.sh <label> <out.js> [<ref.js>] [--save <dir>]
```

## Where the time goes

`--log timing=debug` gives each pass's time and its share of the run (docs/USAGE.md). On
CoachRX 233 (`b302114`) three passes take two thirds of the run, and each one repeats a walk
over the whole program once per item. That is why Discord, with 3.3 times the functions and
5.8 times the bytecode, takes far more than 5.8 times as long. Details are in the commit that
added the timers.

## The large-run lock

A run over the bundles fills the machine, so two at once starve each other.
Every script that decompiles a large bundle takes `large.lock` in the snapshot root
first (`scripts/measure/large_lock.sh`; `HD_LARGE_LOCK` moves it). Its `owner` file
says who holds it. A hand-run that holds the lock by some other means sets
`HD_LARGE_LOCK_HELD=1` so the scripts it calls do not wait on it.
