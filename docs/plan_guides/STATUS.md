# Status: what is open, and where its numbers come from

One page for every open item, with its latest number and the commit it was measured on. The plan docs
hold the design; finished ones are in the `done/` folders. When an item changes, update its row here.
Open work comes first. A finished item leaves its table and becomes one line under Done, at the bottom;
what was read and needs no fix is under Settled, just above it.

Last updated 2026-12-30.

## In flight

| Branch | What |
|---|---|
| – | Nothing |

## Order of work

Closure naming is one subsystem, so its branches run one after another. Generators, output defects and
tooling may run beside them. Checks and small samples come before more naming work.

Nothing is lined up: pick from the open rows below.

## Gate state

- **Last full gate:** `wip/separate-speed` (`f756c96`), with `--bundles`, 2026-12-31: none of the nine apps skipped, every step passed, no new rows, 9:36 in all. `round-trip` can fail on a busy machine: its node runs stop after 5 s.
- **Snapshot:** `feat-s3.latest` in `../hd-snapshots` names it; taken after each merge that changes output.
- **Run time:** Discord about 62 s, CoachRX 233 about 12 s, Status about 100 s, a full gate about 12 min with nine apps. Per pass: `--log timing=debug` (docs/USAGE.md).
- **The per-app check alone** (`output_ratchets.sh`) skips the large apps, Discord among them, without `--bundles`.
- **Limits** are `scripts/build/output_baseline.tsv` and the lists beside it: `bad_variables/`, `recompile_losses/`, `work_counts/`, `inputs/`.

| Bundle | Consts written | Lost blocks | Unrecovered for-in | Bad-variable rows (references) | Never set, throws | Out of order | Hidden |
|---|---|---|---|---|---|---|---|
| Equinox 11.48.0 | 1 | 0 | 0 | 1 (9) | 0 | 65 | 1 |
| CoachRX 2.1.233 | 0 | 0 | 0 | 2 (20) | 3 | 27 | 2 |
| CoachRX 2.1.230 | 0 | 0 | 0 | 3 (21) | 0 | 25 | 0 |
| Mattermost 2.47.1 | 0 | 0 | 0 | 1 (9) | 0 | 79 | 2 |
| Status 2.34.4 | 0 | 0 | 0 | 1 (12) | 0 | 25 | 0 |
| Expensify 9.5.14-3 | 0 | 0 | 0 | 2 (17) | 4 | 93 | 5 |
| BlueWallet 8.0.5 | 0 | 0 | 0 | 1 (9) | 2 | 71 | 5 |
| Rocket.Chat 4.80.0 | 0 | 0 | 0 | 2 (17) | 2 | 37 | 1 |
| Discord 350.8 | 0 | 0 | 0 | 6 (37) | 2 | 160 | 2 |

Unparsable modules, raw generator machines and variables used before their declaration are 0 on all
nine, but for BlueWallet's 18 used before declared, which are bignumber.js's own order. Equinox, CoachRX 2.1.230,
Mattermost and Status are v96. The work-count lists of CoachRX 230, Mattermost and Status are as measured, not read. Hidden
(docs/GATES.md): each row left was read, and is the app's own `undefined`. The first three number columns are limits. The bad-variable rows are the lists, 19 in all; of those read (IDENTITY_PLAN.md A4), none prints wrong code.

## Open items

States: **open** (planned, nobody on it), **parked** (tried, with the reason recorded),
**research** (needs a design before code), **blocked**.

### Wrong output

This code parses and does something else, or may. Small ones that need no other work first come first.

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| `x++` whose value is not known to be a number, nor a BigInt, and that has no `++` form prints `+x + 1`: a BigInt throws there | `codegen/expr_gen.rs`, `transforms/numeric.rs` | open, no case known | of the modules that name BigInt in Equinox, CoachRX 233, BlueWallet and Rocket.Chat, all 40 or so sites count places |
| Parameter defaults still in the body: one built with branches of its own, one below a destructured parameter (`f({ a }, t = Date.now())`), one that is no literal below other code, and a class constructor's in a native class | `pipeline/context/param_defaults.rs`, `default_steps.rs` | open, minor | functions whose header says a default follows and that print none: under 40 (47 before `wip/rest-generators`: Discord 21, BlueWallet 13, Expensify 9, CoachRX 233 4). Such a function's `length` is one too high. The other tests of a parameter against `undefined` are the apps' own. Babel's `arguments[N] === undefined` left: Equinox 48, Rocket.Chat 27, Expensify 1 |
| `for (const x of …)` over a slot of the function's own prints one variable a round, where the bytecode has one for the loop; seen only through a closure kept past the round | none yet | open, minor: the source most likely had `const` | v96, v98 and v99, in a snippet |
| An object rest's pattern reads the omitted keys once more (seen only through a getter or proxy) | [04_transforms/RISKS.md](04_transforms/RISKS.md) | open, minor | patterns: CoachRX 233 208, Expensify 112, Discord 905 |
| `nested_destr` on v59, v60, v62, v71 | 04_transforms/RISKS.md | skipped unless those versions matter | 4 known round-trip rows |
| Names that print as another variable, or that nothing declares. Some rows were accepted by the user | the lists; docs/GATES.md | open; of the rows read, none prints wrong code | table above |
| Work a function does more or less often than the app's | `scripts/build/work_counts/`; docs/GATES.md | open, sampled 2026-12-29. Of 1,122 rows where ours does more, 582 are one block written out on several branches (computed for each row), the rest helpers done another way and repeated property reads (no repeated effect found). The extra comparisons and the rows not matched to our text were sorted on 2026-12-30: copied blocks, `typeof` and jump tables that are one instruction, array patterns and spreads; about 20 functions read in full, the rest by kind only. No wrong code found | rows: Discord 15,256, Expensify 13,133, Equinox 8,149, CoachRX 233 6,438, BlueWallet 4,689, Rocket.Chat 4,356; CoachRX 230 (paused) keeps its list from the old pairing, to be written again when it is unpaused |

### Closure model and naming (one branch at a time)

Plan docs are in [03_analysis/closure_model/](03_analysis/closure_model/README.md).

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| Declarations decided by identity, which would retire the older declaration passes and the placeholder parsers | [IDENTITY_PLAN.md](03_analysis/closure_model/IDENTITY_PLAN.md) A4e | parked: large, no known output fault needs it | 31 passes measured, 28 still change output |
| `closure_N` slot pairs merged at render | the same | open | Equinox 1, CoachRX 6, Expensify 15, Discord 19 |
| Captures with no known variable, and `closure_unknown_N` | [INLINED_HELPERS_PLAN.md](03_analysis/closure_model/INLINED_HELPERS_PLAN.md); IDENTITY_PLAN.md A3 5c | open; count the causes again first | `closure_unknown_N` printed: 0 in Expensify and Discord |
| Passes that still rename by spelling, and the A3 exit | IDENTITY_PLAN.md A3 | open | renames with no identity after W6: 0 in Equinox, CoachRX 230 and CoachRX 233 (were 397 and 129 on Equinox and 233); at codegen: Equinox 2,311, CoachRX 230 1,854, CoachRX 233 81, at `b78aee5`; after W6 Expensify 9, Discord 5, at codegen 96 and 28, at `0f68365` |
| `separate_copy_names` (one creator holding several live copies) | IDENTITY_PLAN.md A3 5b | open | – |
| Accesses the scope graph doesn't place | IDENTITY_PLAN.md A2c3 | open | CoachRX 233: unresolved closures 1,932, off the chain 201, other 7; Equinox and CoachRX 230: none unresolved; at `b78aee5`. At `0f68365`: Expensify 2,615, 495 and 14; Discord 2,924, 3,980 and 9 |
| Guarded copies of a named original (`callbackWrapper`) not called | INLINED_HELPERS_PLAN.md B2 | open | 0 of 18 and 0 of 21 copies, as of `c201cdc` |
| `new X()` with X's constructor inlined by hermesc still prints as `Reflect.construct(Object.getPrototypeOf(X), […], X)` where part of the constructor was computed ahead, returns early, or was given a function | `class_patterns/inlined_derived.rs` | open, readability | Discord 111 lines, CoachRX 233 3 |
| Factories for unnamed functions print as `fn31451_of` | INLINED_HELPERS_PLAN.md B3b | open, readability | names: CoachRX 233 29, Expensify 39, at `fb40c22` |
| Factories over level-2 slots (`inlined_self_node`, `inlined_mutual_pair`) | INLINED_HELPERS_PLAN.md B3a | parked: no read in the five apps has their shape | 4 rows on `KNOWN` |
| Sibling blocks at a function's top level share one namespace | INLINED_HELPERS_PLAN.md B3a | parked, `wip/flat-block-names` (`26f8a16`) | needs measuring again |
| d3-interpolate `hue`: `let diff1` declared in both branches | [done/INLINED_HELPERS_PLAN.md](03_analysis/closure_model/done/INLINED_HELPERS_PLAN.md) B2 | open; not on the lists now, so check it is still there | CoachRX, 1 name |
| C10: the declaration pass refuses `closure_N$K` | [PLAN.md](03_analysis/closure_model/PLAN.md) C10 | open | as of 2026-12-21 |
| SC2b: self-creating families read on several scopes | [SELF_CREATING_SHARED_PLAN.md](03_analysis/closure_model/SELF_CREATING_SHARED_PLAN.md) | research | – |
| SC1: the parent for plain recursion through a helper | SELF_CREATING_SHARED_PLAN.md | blocked: every case also reads level 1 | as of 2026-12-19 |

### Harder to read but right

The plan for generators is [GENERATOR_LIFT_PLAN.md](04_transforms/GENERATOR_LIFT_PLAN.md).

| Item | State | Latest numbers |
|---|---|---|
| A `finally` left through a labelled block around the `try` prints as a catch with copies and a flag | open, minor | CoachRX 233 1805 |
| `decompile --function` doesn't see who awaits a machine, so one lifted for that stays raw | open, minor | CoachRX 233 F46701 |
| A Babel class's async method on v96 stays an entry of `_createClass` | open, minor | the function it is made in is not written out there, so its value is a call: Equinox 128 entries. They are defined after the class body's methods, so the order of the names changes |
| A Babel class made inside an `if` stays a function and a method list | open, minor | `rebuild_babel_classes` reads a function's own list only; Rocket.Chat 1 (module 1705) |
| A native `for await` (v98, v99) prints as the iterator calls it stands for; with a `yield` inside one, an async generator stays raw | open | 0 in the five apps |
| v96: an array pattern with a rest element that sets members prints step by step (04_transforms/RISKS.md) | open | not counted |
| A literal stays open where a value would pass a call or a property read it may not (`o = { a: f(), b: null }; t = p.x; if (t) …; o.b = t`), or a method is read off its object first (`t = o.t; obj.b = t.call(o, …)`) | `transforms/objects/sink.rs`, `slot_fills.rs`, `inner.rs` | open, minor; most of what is left was not read | stores with a block between: Equinox 6, CoachRX 233 1,112, BlueWallet 869, Rocket.Chat 677 (were 17, 1,938, 1,319, 1,115) |
| G5: one generator lifter in place of two | open, cleanup | – |
| G6: temporaries and loader calls left in lifted bodies | open; count first | – |

### Structure

| Item | Where | State | Latest numbers |
|---|---|---|---|
| Function bodies kept as data until the module prints, each printed once, children first: checks then see variables, not words. Steps 1 (parameter defaults), 2 (getters, `export *`, private names), 3 (methods, `FunctionText`), 4 (loop and `catch` variables) and 5 (printed once, `rendering/in_order.rs`) are done. Left until something needs it: 6, the cache stores the bodies, and with it import renames on variables, still on text since the nested functions are text by then | `rendering.rs` (`prepared`, `inline_bodies`), `codegen/` (`rename_everywhere`) | parked | peak memory with the data kept: Discord 4,571 MB against 4,242, Equinox 1,577 against 1,559. Cache, Discord: 561 MB, bodies 242 MB where the text is 121. The import rename touched 2 places in the six apps, both right |

### Speed

May resume, though queueing for the large-bundle lock costs more than any remaining pass.

| Item | Latest numbers (`--log timing=debug`) |
|---|---|
| The largest, Discord, quick build, `d0b0562` (75 s in all) | IR generation 9.4 s, codegen 9.2 s: both use every core. W17 5.2 s, W16b 4.0 s, W1 3.5 s, W10 3.0 s, W16g 2.9 s |
| Still on one core for most of their time | W1's ordered analysis, W10 and W11 naming, W16b, W16g's plan, SC2c, W16h; none is over 2 s by itself |
| Status, 80 s: function 273, the body of module 15, runs on one core | IR generation 21 s (5 s of it "to statements"), W1 13 s |
| Per-function work: F18, structure recovery, SSA inside IR generation | – |
| The import map is built once per module; W17's `with_shared_imports` could cover it | CPU time only |

### Read and write path

Each plan's own status line holds its state (see [README.md](README.md) § The lineage).

| Item | Plan doc | State |
|---|---|---|
| String packing P3, P4 | [06_write/string_packing/PLAN.md](06_write/string_packing/PLAN.md) | open |
| Relocation P3 | [06_write/relocation/PLAN.md](06_write/relocation/PLAN.md) | waits on a named trigger |
| Unmodeled regions P1b, P4, P6 | [01_read/unmodeled_regions/PLAN.md](01_read/unmodeled_regions/PLAN.md) | open; P1b waits on the closure model |

## Process rules

- **One branch at a time per subsystem.** Closure naming is one: the closure context,
  `call_originals`, `shared_bodies` / `shared_body_variants`, `inlined_slices`, `creation_factory`,
  the naming passes W6–W12 and the declaration pass. Fixes there interact even when their merges
  are clean.
- **Trace the cause before a fix, one fix per commit.** A regression on a large app gets a small
  sample in `tests/fixtures/bundles/`, listed at the end of `output_baseline.tsv`.
- **Compare with the latest `feat/s3` snapshot,** and name the commit of every number. A number from
  an older build isn't used to attribute a change.
- **A new bad name counts, even when the total falls.** Fix the trade or stop and report; don't
  `accept` it to get a merge through.
- **Tools** are described in [docs/GATES.md](../GATES.md). Large runs go through
  `scripts/measure/large_lock.sh`. Speed fixes are checked byte for byte against the snapshot's `out.js`.

## Closed plans

Finished plans, and the finished stages of open ones, are in
[03_analysis/closure_model/done/](03_analysis/closure_model/done/) and [04_transforms/done/](04_transforms/done/).

## Settled: read, nothing to fix

- **A `let` read as `x()` or `x.y` that nothing sets:** the 13 left are right. lodash's `createHybrid` (10, two an app), URI.js and
  RTK's `removeAll` were inlined with an argument the app leaves out, and each read is behind a check of it.
- **Calls and stores in another order than the app's:** read on 2026-12-29 (Done, statement order). What is left is by design, or two
  like functions compared. The limits are in the table above.
- **The `lost` lists:** read for all seven apps, the rows whose text is elsewhere in the module by group and sample. What is left is
  harmless: enum tables printed as one object, pieces of a joined string, `fn.call(obj, …)`, places in a module's import list, and
  code the app cannot reach.
- **A4e, cleanup:** closed 2026-12-29. Two passes were removed, the rest still do work and stay (IDENTITY_PLAN.md A4e).

## Done, most recent first

One line each. Details are in the merge on `feat/s3` and in the plans under `done/`.

**2026-12-31**

- **Printing a very large module** (`wip/print-speed`), output byte-identical in the nine apps: Status's module 15, 18 MB of text, searched each
  line for every name still undeclared, and the whole text for every name it owns. Status's codegen 25 s to 5.6 s, 99 s to 80 s in all.
- **Nested loops no longer double the work** (`wip/separate-speed`), output byte-identical in the nine apps: `merged_locals.rs`, new in
  `wip/names-apart-early`, walked each loop's body twice, 2^d for loops d deep. BlueWallet 195 s to 15 s; alone, Expensify takes 54 s, Discord
  80 s and Status 99 s. Compare the decompile times in `<label>.times.tsv` before a merge: this one was missed.
- **A faster full gate** (`wip/check-speed`), every row file unchanged: the nine apps' step takes 581 s instead of 878 s. The recompile step
  listed the modules by decompiling the whole app again; `modules --ids` reads them from the entry function. The input comparison takes a
  function's differences once, not once per operation. Recompile step: Expensify 385 s to 78 s, Discord 306 s to 107 s.
- **Locals named like an outer variable are apart before inlining** (`wip/names-apart-early`): inlining took the two for one and dropped a store.
  CoachRX 230's d3 scales (4622, 4624), Expensify's (6384) and its suggestion text in 11 languages, and flags or `null` checks in Discord 7444,
  8806 and 10566 are right again. A local keeps the outer name only where one variable prints the same (`merged_locals.rs`). 8 new rows accepted:
  3 count the tests of an array pattern, 2 are the same `getEnumType` calls inside a list, 3 are a repeated `self = this` no longer printed.
  17 rows went. Left: Expensify 911's default parameter prints in the body.
- **A call in JSX props ran twice** (`wip/jsx-props-left`): `({ children: useMemo(f) }); return <View>{useMemo(f)}</View>`. The props object goes once
  nothing else reads it, and reads were counted by name, so a captured `obj` nearby kept a local `obj`. 6 calls in Mattermost, Expensify and
  Discord, about 32 objects left behind in all. The gate now allows none that repeats a call (docs/GATES.md, "Props left behind"). Found by looking for
  calls made more often on one path than in the app; the most suspicious of those rows were read, not all.
- **The full check compares what each operation works on** (`wip/input-check`): `scripts/measure/input_check.py`, from the compile the recompile
  check does anyway; lists in `scripts/build/inputs/` (`inputs.sh`), tests in `input_test.py`. Of 60 wrong variables planted in CoachRX 233's output it
  finds 51, the work counts none. The lists start at 15,705 rows, sorted by kind before, few read one by one. The recompile step got faster with it:
  functions that cannot match are not scored, and the two compiles of a batch overlap (one Status module prints as 18 MB, 56 s a compile).
- **A module the app loads only behind a branch is loaded there** (`wip/conditional-require`), not by an import, which always loads: React's
  production and development files, polyfills, the file of the other platform. Some of these were plain imports that Metro moved to their use; the
  bytecode does not say which. `module_hoist/optional.rs`, fixture `conditional_modules`.
  A kept `require("react-native" /* 5054 */)` has the module's id where another module has the name too.
- **The work counts take our `const require = globalThis.__r;` line as the module's loader** (`wip/own-require-line`), not as a read of `__r`
  that the app lacks: `scripts/measure/recompile_wrap.mjs`, a test in `order_test.py`.

**2026-12-30**

- **An inlined subclass constructor is `new X()` again** (`wip/inlined-new`, HBC 98 and later): 278 calls in Discord and 13 in CoachRX 233 printed as
  `Reflect.construct(Object.getPrototypeOf(X), […], X)` and a copy of the constructor's body. All of the constructor must be there, or the call stays:
  `class_patterns/inlined_derived.rs`. Fixture `inlined_derived_new`.
- **An optional module's load left its `try`** (`wip/try-require`): `try { x = require(N) } catch {}` became a top-level import, outside the `catch`.
  A module that a factory's own body loads only inside a `try` is now loaded there (`module_hoist/optional.rs`). In functions it is still an import:
  Metro's inline requires put ordinary imports there. Fixture `bundles/optional_modules`. Found by comparing the module bodies, below.
- **The rest of the input comparison was read**, all nine apps, no other fault: 2,531 generators by script, the unexplained ones by eye; about 640
  functions where only one side has a comparison or a sum, some 40 closely and the rest skimmed; about 63,000 module bodies and very long functions,
  leftovers by example. Not compared: Status functions 273 and 635 (602,000 and 794,000 instructions), and functions the script could not pair.
- **`eval(code)` printed as `eval()`** (`wip/direct-eval`): the code sat where `this` goes. 19 places in eight apps, among them Reanimated's
  worklet loader and Expensify's bundle loader. From HBC 97 the test whether `eval` is still the builtin is gone too: `builder/direct_eval.rs`.
  `CallRequire` had the same mistake; none of the nine apps has one, so that half is untested. Fixture `direct_eval`. Found by reading the calls,
  `new`s and property stores that only one side has, in all nine apps: the only fault there (repeated shapes read by example).
- **A `new` hermesc knows only by its result was lost** (`wip/new-without-pick`, HBC 98 and later): `CreateThisForNew` + `Construct` or `Call` with no
  `SelectObject` printed an empty object with the real one thrown away, or a call without its `new`. In rrule, chroma and mux (Discord), RxJS
  `SafeSubscriber`, web streams, `UAParser`, jQuery `Deferred` and Redux Toolkit. Fixture `new_without_pick`. Found by searching for objects made
  and thrown away. The input comparison now runs over whole apps too: 454,936 functions, 9,381 with the same operation on other inputs, 466 of them
  still so when compiled alone; no fault among those, read mostly as one line each. What this
  round left out was read later (above). Not in the gate.
- **A new object first used past a branch was lost** (`wip/late-new`, HBC 98 and later): `n = new C(a); if (b) ...; use(n)` used the register's older value,
  such as `C.prototype`. 8 functions, all in BlueWallet's two copies of bignumber.js (power, `integerValue`, fractions, random). Fixture
  `known_new_after_branch`. No count showed it. Found by comparing what each operation works on with the app's, over 2,067 functions printed and
  compiled alone; no other fault was found there. That comparison leaves out generators, classes and module bodies, and is not in the gate.
- **A comparison compared again lost its parentheses** (`wip/comparison-parens`): `!(a === (b === c))` printed as `a !== b === c`. 31 places in six apps,
  among them BlueWallet's `loadPublicKey` and React Compiler's memo checks. The gate now allows no chain of comparisons (docs/GATES.md). No count
  showed it, as the number of comparisons was right. Fixture `comparison_of_comparison`. Found while looking for lost calls: no more were found.
- **A call replaced in a list was lost** (`wip/overwritten-element`): `a = [f(), g()]; a[1] = 0` printed as `[f(), 0]`, so `g` never ran. The object fold kept
  such a store, the array fold did not check. Wrong before: `parse_ClrtClient` and `parse_Palette` in Expensify's spreadsheet reader, whose position
  was a byte short after each colour. Fixture `element_overwritten`. Found by going through the 8,955 "ours does less" rows; no other loss was found.
- **An update before a second one was lost** (`wip/dropped-updates`): of two stores in a row to one element or property, a cleanup step dropped the first,
  also when the second reads it (`d[31] &= 127; d[31] |= 64`). Wrong before: ed25519's `sign` and Google's 64-bit `Long` multiply (Status), the
  duration helpers, the stemmers' cursor and `x = x || 0` before a sum (Discord), `l += 2` in a spreadsheet writer (Expensify). Fixture
  `element_updated_twice`. The gate missed it, since the work counts left stores out, and 48 rows it did list as harmless were this bug: a listed
  row is no proof. A store made fewer times than the app's is a row now (194, read: literals, `finally` copies, one `?:` for two branches).
- **No app loses a block** (`wip/status-faults`): a `break` out of a search loop and the loop's own end can meet at one block after it. The labelled
  block for that ending started inside the loop, at the test that decides both, so the end's way printed as nothing. It starts at the loop where code is lost
  otherwise. Wrong before: React's search for a Suspense boundary (Status, two copies) and, parked until now as harmless, zlib's `inflate_fast` in
  Expensify, which did not write back its position and bits at the end of a compressed block. The other seven apps are byte-identical.
  Fixture `loop_search_then_else`. Status's `hResult` was the `delete` fault below.
- **Status joins the gate** (`wip/module-return`): all 3,597 modules parse; its first results are its limits. Its four never-set variables are the
  libraries' own unpassed `undefined` and an optional argument. The wrong-variable check walked a function once per merged pair and had not
  finished Status in six minutes; it walks once now, with the same verdicts.
- **Loops that test `undefined`** (same branch): a loop whose header begins with statements and tests `undefined` had those statements printed
  once, before the loop, so it tested the first value forever (BlueWallet's bech32 decoder; also both CoachRX, Mattermost and Rocket.Chat). Only
  headers that step an iterator are taken out now. Fixture `loop_header_tests_undefined`.
- **A module's early `return`** (same branch) leaves a labelled block: ES modules may not `return`. The parse check allowed it, which hid seven modules that did not
  parse (Equinox 102, 130, 291, 362; BlueWallet 1605, 1762; Expensify 2719) beside Status's three. It counts them now. What such a
  module loads after the `return` goes ahead of the block, so every path still loads it. Fixture `module_returns_early`.
- **Mattermost 3382's two undeclared names** (same branch): `let id` in both arms of an `if`, read only by a `delete`, and a pattern that dropped the
  variable its own target reads. The rows of 570 and `obj` in 3382 are the app's own test of a variable's first `undefined`. Fixture `names_read_by_targets`.
- **Status finishes** (`wip/giant-function`): 98 s and 4.6 GB, where it was stopped at 10 minutes and 30 GB. Its main function has 601,644
  instructions, 7,368 registers and about 18,500 constants, and some twelve steps walked the function, or copied a table of its names, once
  per name, branch or nested function. They now do it once. The output of the eight apps of the gate is byte-identical. New log:
  `--log stages=trace` prints a slow function's stages as they start.
- **More literals close** (`wip/open-literals`): a block that cannot leave the list no longer keeps one open, nor a function made in between when
  nothing runs before the last value, and an object read only for its method goes into the call (`title: LANGUAGES.default.t("Chats")`). Open
  literals 4,275 to 3,155 in CoachRX 233, BlueWallet and Rocket.Chat. Fixture `open_literals`. The 7 new order rows and 2 work rows were
  read: a call past an `if` that calls nothing joins the next stretch, which then looks like another one of the module.
- **Mattermost joins the gate, CoachRX 230 is back**: three v96 apps in place of one.
- **Patterns declared in place** (`wip/patterns-from-code`): `let a; tmp = { a: 1 }; ({ a } = tmp);` is `const { a } = tmp;`. Whether a
  name is used in between was a search of the text, which took a property or a string for the variable; the code is asked too. So is it for a
  module's own `let x;` and `const require`: some were for a name bound over several lines, or in a string.
- **A module's statements as data, step 2** (`wip/module-lines`): a line carries the names its statement declares, and as what; four
  steps ask it instead of parsing the text.
- **A module's statements as data, step 1** (`wip/module-lines`): three steps that edited its text, and one rename, changed nothing in
  seven apps and 704 samples and are gone. Left: what a line declares, the names it reads and writes, `const { a } = x`, two renames.
- **Code out of order is a list, not a ceiling** (`wip/order-list`, `scripts/build/out_of_order/`): each row has its module, function and
  the app's order, so a new one no longer passes in the place of a fixed one. The same rows as the counts had, 473 in seven apps; few read.
- **`--assembly` prints the same code as without it** (`wip/assembly-offsets`), by the offsets of `--show-offsets`, counted in the
  file. Its margin was full and its code wrong; now 18 to 30% of statements have an offset. `disasm` shows them all.
- **`--show-offsets` prints the same code as without it** (`wip/show-offsets`, `transforms/codegen/offsets.rs`): the offsets were
  comments among the statements, and about 210 of 667 samples ran wrong. Now a statement gets its offset when it is printed, from a
  name, string or function its function's bytecode has at one instruction; 18 to 30% of statements have one. A test compares every sample.
- **An `async` function with a rest parameter threw** (`wip/rest-generators`, `generator_wrapper.rs`): on v98 and v99 it printed as a
  function that calls `.next()` on a promise, a generator as one inside another. 5 `async` functions in CoachRX 233; 11 generators in
  BlueWallet. Samples `async_rest`. And **the defaults left in bodies are counted**: 47 real ones in six apps, two kinds of them placed
  (`b = Buffer.from([2])`, and one nothing reads, `b = o.x`). Sample `placed_defaults`.
- **Babel classes with async methods print as classes** (`wip/async-class-methods`, `class_patterns/babel.rs`): an entry that gets its
  function later is read whole, a class stored straight into the exports is found, and so is one named `_X`. Rebuilt: BlueWallet 583 to 884,
  Rocket.Chat 439 to 574, Equinox 647 to 662. Samples `babel_async_methods`, and `async_class_methods` (a bundle).
- **A literal made for one value of another goes where it is read** (`wip/inner-literals`, `objects/inner.rs`): `{ title: t("a"), prompt: t("b", { count: n }) }`,
  not two literals and a store. Stores left waiting on a later literal: Equinox 24 to 1, CoachRX 233 610 to 295, BlueWallet 368 to 137,
  Rocket.Chat 377 to 79. A `{ key, value }` stays, since a Babel class is read by its entries. Sample `inner_literals`.
- **The three small known faults** (`wip/small-faults`). A v96 generator's `finally` left by `break` or `continue` prints as one
  (`gen_finally_jumps`, off the `KNOWN` list; `gen_catch_jumps`). `--show-offsets` finds a v96 generator's yields; the flag turned
  out to break far more than that (Open items). `return __d(fn, id)` was already found, since `ff73b86`.
- **Each nested function prints once, after those it makes** (`wip/print-once`, `rendering/in_order.rs`), those built from
  bytecode included; before, all printed with holes and then again until nothing changed. Same output in all six apps.
- **Methods are put together from a printed function's parts, not its text** (`wip/methods-as-data`, `codegen/function_text.rs`):
  90 more async and generator functions print as methods, and a default that is a function loses its parentheses. Loop and
  `catch` variables are renamed in the statements.
- **Checks on nested functions read their bodies, not their text** (`wip/bodies-as-data`, `free_names.rs`, `codegen/nested_facts.rs`):
  a parameter's default no longer stays in the body because a property or an inner variable has the same name; getters,
  `export *` loops and private names print the same as before.
- **A function `new` may be called on is not printed as a method** (`wip/method-or-function`, `rendering/constructed.rs`):
  `{ P: function (t) { … } }` came out as `{ P(t) { … } }`, on which `new` throws. BlueWallet's BSON classes and Equinox's
  CSS syntax errors were. Fixture `constructed_in_literal`.
- **More parameter defaults in the header** (`wip/late-defaults`, `default_steps.rs`): made in several steps, read off
  `this`, or below other code. About 380 headers in six apps. Fixture `late_param_defaults`.
- **Imports and exports are data until the module prints** (`wip/esm-as-data`, `codegen/esm_lines.rs`, `esm_clashes.rs`, `esm_scan.rs`):
  no step takes a printed line apart again; about 1,600 lines fewer. Output the same but for one Expensify line
  (`export { default as default }` is now `export { default }`).
- **Modules of one name with ids over 32 bits** (`wip/esm-fixes`) were taken for one module, so a name read the wrong one: 93 names in
  Expensify, 35 in Rocket.Chat. An unused import beside `export *` from the same module is gone (359 in CoachRX 233).

**2026-12-29**

- **One rule for a value written at several reads** (`wip/one-fold-rule`, `inline/inline_named/`): a name, a constant or a test of those may be
  repeated; a property read or a call was made once and stays in its variable. A name read once past an `if` is read by its own name
  (`wip/single-read-names`). A props object that reads a captured namesake is no longer left beside its element (six in Discord).
- **Whose method reads `super`** (`wip/method-home`) is worked out once from the bodies (`codegen/method_homes.rs`); codegen no longer looks
  for `Object.getPrototypeOf(…)` in printed text. One-line methods made from arrows are indented as the others are.
- **Props an element lost** (`wip/jsx-written-props`): `Object.assign(obj, props); jsx(Tag, obj)` printed the literal `obj` started
  as (`<Tag a={1} />`), and a call moved above the filling of the object it reads (`<View>{null}</View>`, `flatten(items)` before
  `items` was filled). Only the accepted work-count rows showed any of it (204 gone).
- **The order check** (`wip/order-check-names`) keeps names past an `if`, knows `new`, and no longer compares two different
  functions. Out of order on the same output: 577 → 450 in the six apps, limits lowered to match.
- **Lines nothing uses** (`wip/leftover-lines`): `Object.create(C.prototype);` before `new C()` (885 lines, one left) and an unused `const prototypeOf = …` in methods
  that read `super` (491, none left). A class made for one instance, `new (_createClass(C, …))()`, prints with its methods.
- **Three tests and sources that printed wrong** (`wip/work-count-read`), found by reading work-count rows. *A test for `NaN` stays:* `x !== x` printed as
  `false` since the first release (lodash's `defaultTo`, `isMatchWith`; all six apps). *A test of `this` stays:* `if (!this)` was taken as always true
  (axios's `this || defaults`, lodash's `createBind`). *A worklet prints its own source,* looked up by module and name: 42 of the 276 checked in Equinox
  printed another file's. Fixtures `env/{nan_tests,this_tested}`. The work check now pairs functions of one name first; the six lists were written
  again, 9,521 rows new and 1,085 gone. The new rows where ours does less were gone through, a lone `<` by its pattern (default arguments): no lost code.
- **The named inliner in steps** (`wip/inline-named-split`): the 330-line main function of `inline_named.rs` is a struct per block with one record per
  folded definition, in six files under `inline/inline_named/`. All seven apps print the same, byte for byte.
- **The full gate in half the time** (`wip/gate-speed`): 12.5 min to 5 (6.5 when the decompiler has to be built). The bundles run side by side, a bundle's
  checks together, and one compile of the output feeds the lost text and the work counts. Every result file is the same. Cores are the limit now, not memory
  (15 GB at the peak); each step's seconds are in `target/ratchets/<label>.times.tsv`.
- **One rule for when code may move, the rest** (`wip/move-rule-rest`). Literals moved down, the property fold before JSX and the fills ask the
  shared rule, told which captured variables a call may change; a temporary and a captured variable share a name only while both hold the
  same value (`closure/apart/together.rs`). *Real cases fixed:* React Native's image `srcset` reader (five apps), React's scheduler comparing
  after a call. A property the app reads once is no longer read again when it is written out late (`inline_named/block.rs`): 253 work-count rows
  gone. Fixtures `env/{moves_literals_down,copy_then_change,moves_put_back,read_once}`. *Left:* one literal inside another between two calls
  prints right but stays open ([MOVES.md](04_transforms/MOVES.md)).
- **Work done once is printed once** (2026-12-29): a sum, a join or a looked-up key read in several places stays in its variable
  (`inline_named/`, `concat_propagate.rs`; fixture `env/work_once`), where each read used to do it again. The full gate now compares
  how often each function does its work (`work_check.py`, `work_counts.sh`).
- **One rule for when code may move, first part** (`wip/move-rule`). String joins, folds into a literal and the property fold before JSX ask
  the inliners' rule (`inline/eval_order.rs`; [MOVES.md](04_transforms/MOVES.md) lists every pass that moves code). *Real cases fixed:* a join
  added twice in BlueWallet 2634 (`</svg>`), Equinox 649 and Discord 1714 and 1457. *Left:* a property read beside a spread whose own
  iterator changes it (`env/moves_keep_values`, on the known list; no app case). *Next:* done below.
- **Statement order, self-inlined helpers, `finally`s that leave** (`wip/merge-finally-order`). *Order:* an export the module uses
  while it loads is set where the app sets it (74 uses in five apps read it too early: Discord's pako and chrono, Expensify's
  Reanimated flags), counted by `early_exports.mjs` in the gate; an object literal's calls keep their order (Equinox 5900 ran a
  filter before the `map` above it). The 590 rows of six apps: all 16 with calls in another order and all 25 with property stores
  were read. Of 150 slot stores, those that cross a call of the app's were read or checked for touching the slot, the 81 that cross only library calls or
  module loads were sampled. Of 399 module loads, every row where a call that is not a load could have moved was read (38), five could not be matched to our side, and the rest were settled
  by script: only the loads moved. *Self-inlined:* a helper inlined into itself through a callback is
  called again (`mergeInternals`; Rocket.Chat's nested lists, CoachRX 233's photo upload retry and Discord's Spotify and image
  retries kept the first attempt's values). *`finally`:* `finally { return }` in a generator, and a `return` lost past a `catch` (BlueWallet).
- **Reads nothing sets, and `x++` on a BigInt** (`wip/never-set`): an import named like a function of the module is numbered
  (`downloadAsync2`), where it stayed `closure_3` and a method read nothing (CoachRX 233's asset download, Sentry's
  `captureEnvelope`); a BigInt counts by `1n` (BlueWallet's descriptor checksum and curve code threw); `x--` prints `x - 1`.
- **v96 `async` functions** (`wip/v96-async-helper`): `helper(function* () {…})` with Babel's `_asyncToGenerator`, recognised by what
  the helper does, prints as a plain `async` function (Equinox 854 calls, CoachRX 230 901). Only a generator such a helper or
  `spawnAsync` is given prints as `async`: Babel's async generators and TypeScript's `__awaiter` keep their helper and their `yield`s.
  A v96 function that sets up shared variables and returns the generator it makes is a plain function again, so the generator runs.
- **A4e closed** (`wip/known-inline-gap`): two passes that changed nothing are gone; a v96 fixture for a redeclared `async` parameter;
  RxJS's `mergeInternals` inlined into itself is on the `KNOWN` list.
- **Two new apps, the rest** (`wip/two-apps-never`): a function that returns nothing is called again, or built again, from its
  inlined copies (RxJS's `retry`, `mergeInternals`, `combineLatest`, `timeout`; React's scheduler); a module read is not hidden by
  a local of the same name; a local does not take the name of a global the function reads (`self = self || globalThis.self` was
  dropped from 21 UMD headers in Equinox); a function made at several places finds its module through each creator. Both apps are
  in the full gate, with every row left read (`wip/two-apps-gate`).

**2026-12-28**

- **Two new apps, `tick` and three more** (`wip/two-apps-tick`): a self-creating function inlined into both arms of an `if`
  gets its factory; a slot named after a reserved word is told from a local of that name (`_else`); two variables of one name,
  one of them captured under an `if`, are told apart; a rebuilt helper is given the object it only stores into (React's hook
  caches, Sentry's `setCause`).
- **Two new apps, variables** (`wip/two-apps-vars`): what a shared function makes is declared above every creator; a scope and
  the slot it was saved in are one where two paths meet; a parameter is told apart from what a shared callback two levels down
  reads; a slot or local used as a JSX tag is named as a component; `Object.keys(module)` is not named after the module (the
  default export was overwritten); a slot is not named after a loop's variable stored in it later (valibot).
- **Two new apps, names** (`wip/two-apps-names`): a shared helper is declared in the module that makes its users, not in the
  global function; a module loaded again keeps its import's name (no `X_mod` and late local `X`).
- **Two new apps, first part** (`wip/two-apps`): modules registered without a dependency list are found (about 1,600 in the
  two), machines that test the resumed value early lift, `__awaiter` gets a generator, an export written twice compiles,
  classes that share a constructor print apart, and nothing falls into a handler behind a call that always throws.
- **A parameter that clashes** (`wip/param-names`) prints its name with a number (`event2`), not `arg0`.
- **The recount** (`wip/recount`, `--log slots=debug`) builds its lookups once: CoachRX 230 276 s to 28 s. A4b closed,
  A4d merged into A4e.
- **From another fork's fixes** (`wip/other-forks`): `x++` converts to a number as Hermes does, `[a, ...b]` with `b` made
  after the literal, `"s" + (n + 1)` keeps its sum, module ids too large for an integer, and `Cargo.lock` counts in the
  cache's fingerprint. Largest functions first was tried: same output, no faster, dropped.
- **A `finally` around a labelled block** (Discord 17107): a `catch` that leaves past the code behind its `try` folds.
- **Five small items** (`wip/small-items`): Babel classes the rebuild missed (`Reflect.construct`, wrapped natives), member
  array patterns, generator defaults that act run at the call, a resume register shared by several entries, setters that
  stored into a throwaway local (react-query's `notifyManager`), `try` ranges and `catch` exits (lodash's
  `defineProperty`, prop-types, React's scheduler), and two more kinds in the hidden-variable check, lost writes and reads
  in a loop before the write.
- **Variables read before they are set** (`wip/hidden-check`): `scripts/measure/hidden.mjs` counts them, and the gate
  has a limit on it. It found 41 modules that threw as they loaded (`let Icon; Icon.x; … Icon = Icon_mod;`,
  Equinox 22, Discord 16, Expensify 3), and caches hidden behind a `let` of the function that reads them
  (Discord 15424's bundled modules ran again on each call, Expensify 2362, htmlparser's text buffer, Discord 2015's
  callback). Two copies of a helper could take one name for their slots. Fixtures `helper_own_cache`, `lazy_modules`.
- **A loop's item and a slot holding `NaN`** (`wip/loop-item-nan`): `for (x of xs)` whose body stores `x` again
  printed a second `let x` in the body on v98 and v99, so the body read `undefined` (Expensify 7 loops, Discord 3).
  A captured variable set to `NaN` or `Infinity` took that as its name (`closestIndexTo`). Both were
  found by reading the `lost` lists. Fixtures `loop_item_reassigned`, `slot_holds_nan`.
- **Small gaps from the lost-text lists** (`wip/small-gaps`): an export that is only ever `undefined` prints
  (`export const X = undefined;`), and a test whose outcomes are equal stays where it reads a property. The recompile
  check leaves out the path Metro passes `require` where the bytecode uses it for nothing else. All 188 rows of
  Expensify and Discord were read first: none was wrong code.
- **A property read whose value nothing uses is kept** (`wip/unused-reads`): `arg0.type;`, or in its pattern. It runs a getter,
  and throws on a missing object. Reads of a literal, `arguments` and a global are still dropped. About 60 to 130
  lines an app, and 82 rows fewer in the lost-text lists.
- **A constructor is a class only when a call without `new` fails** (`wip/called-parents`): the bytecode's mark on a native
  class, or Babel's check. React's `Component`, lodash's `Hash` and TypeScript's ES5 classes print as functions, so a subclass
  can run them. Classes: Equinox 823 to 671, CoachRX 233 625 to 580, CoachRX 230 631 to 589, Expensify 851 to 735, Discord
  2,025 to 1,899; those with `extends` are as many as before. TypeScript's subclasses stay functions.
- **Defaults print in the object pattern** (`wip/param-pattern-defaults`, `4806a6e`): `const { a = 1, b } = props`, in the
  body, not yet in the parameter list. Tests written out went from 2,158 to 774 in CoachRX 233, 3,490 to 1,192 in Discord.
- **A pattern inside an array pattern** (`wip/nested-patterns`, `bfb8ad7`) prints inside it.
- **Older Babel subclasses are classes** (`wip/older-babel-classes`, `c3572d6`): 14 more in Equinox, 13 in CoachRX 230. The
  unread `const self = this;` and `const prototype = …` beside `new X(…)` go: 24,000 lines in three apps.
- **A `var` a closure reads before it is set** (`wip/early-var`, `02eb618`) is declared above the call. Only what the called
  function reads itself counts, and calls known to defer are skipped.
- **A loop's variables stay in the loop** (`wip/loop-scope-names`, `1e8046a`) where the closure it makes is also made by
  another function: React DevTools' console override (Expensify 248) kept one method for all three. No row in the lists.
- **Speed** (`wip/speed-discord`, `d0b0562`), output byte-identical: nine passes run in parallel or no longer repeat
  work. Discord 90 s to 75 s on the quick build.
- **Nor is a captured local or `this`** (`wip/captured-locals`, `200978c`): a caught error is `error`, `this` is `_self`,
  the rest `obj`. A module's own variable, and one that walks the field (`sibling`), keep the name. Such names left:
  Equinox 49 to 11, CoachRX 233 80 to 27, CoachRX 230 31 to 16, Expensify 547 to 60, Discord 717 to 147, mostly imports
  and list walks.
- **A captured parameter is not named after a field read off it** (`wip/captured-params`, `11e7c13`): `channelId.channelId`
  is `obj.channelId`; Equinox 167 to 18, CoachRX 233 197 to 8, CoachRX 230 167 to 21, Expensify 278 to 25, Discord 655
  to 11. Those left that were read mostly walk a list (`sibling`).
- **Classes whose `prototype` is replaced** (`wip/class-prototype`, fixtures `proto_replaced`, `known_new`, `babel_sub`,
  `ts_extends`): such a constructor is a function; Babel's subclasses print as `class X extends Y` with `super(…)`; a
  constructor hermesc inlined the `new` of is a `new` again; a class called without `new` is a function. The recompile
  check ignores a lost `key` or `constructor` in a module that prints a class.
- **Babel's parameter defaults** (`wip/babel-defaults`, `537b10f`, fixture `babel_defaults`) print in the parameter list:
  `arguments[N] === undefined` tests fell on Equinox from 971 to 67, CoachRX 230 717 to 85, Expensify 25 to 2.
- **Native async generators and `for await`** (`wip/native-async-gen`, fixtures `native_async_gen`, `native_for_await`):
  a v99 `async function*` prints as one; an async function with a native `for await` is lifted on v98 and v99.
- **The last rows that printed wrong code** (`wip/last-wrong-rows`): two classes of a module under one name (Discord
  4502); a helper made of a function that makes itself again (zustand's `toThenable`, Discord 4990; React Native's
  `Animated.parallel` is one helper, not five copies); a generator that never yields (Expensify's `_loop2`). Also a
  value lost by a copied function on v98 and v99, in none of the five apps. Fixtures `two_supers`, `to_thenable`,
  `never_yields`, `inlined_thunk_extra`.
- **Two variables under one name** (`e960ae7`, `wip/a4b-hidden-names`): a local that hides an outer variable, and
  variables sharing one `let`, take names of their own; a `for…of` that picks an item no longer overwrites it (wrong on
  v96, v98 and v99). 9 rows gone, 7 of them wrong. Fixtures `hidden_outer_thunk`, `hidden_outer_list`,
  `loop_local_beside_slot`.
- **A bundle inside a module** (`8f96282`, `wip/inner-module-exports`): its functions take `require` and `exports` from
  their own parameters, not the outer module's. About 205 functions: Discord 4790, 10939, Expensify 248, Equinox
  7844. 2 rows gone. Fixture `inner_bundle`.
- **Ten wrong names** (`wip/bad-rows`): a `catch` reads what its `try` set (Metro's `guardedLoadModule`, jQuery's
  `matchesSelector`); no `closure_unknown_N` left in Expensify 6959, 7875 and Discord 1947; joi's `Set` names itself; a
  copied block keeps its `try` (React's `shim$1()`, and React Native's `reportException`, which had lost a `finally`).

**2026-12-27**

- **A slot its creator reads** (`wip/inlined-copy-vars`): a factory takes `(value) => { selected = value; }`
  where the function only stores the slot (Expensify 2143, jQuery's `inspect`).
- **Variables nothing placed** (`wip/a4d-unplaced`): Discord 4790, 1351, 5966, Expensify 2471, CoachRX 233 1977
  and its `e`. On the way: React Navigation's group `options` lost (CoachRX 233, Expensify, Discord), a filter of
  a filter in d3's `timeInterval`, Redux Toolkit's `pause` always rejecting; spare `finally` copies not printed.
- **Parameter defaults** (`wip/param-defaults`): `function f(a, b = 2)` prints so, generators and `async` functions
  too. The header counts parameters up to the first default, so a test on one past it is the compiler's and one within
  it the source's. 2,576 defaults in CoachRX 233 and Expensify, 10,800 lines fewer; a function's `length` is right, and
  a generator's defaults run when it is called
- **`for...of` and its `catch`es** (`wip/v96-forof-catch`): the source's `catch` in a `for...of` was dropped, silently,
  where it broke, returned or went on (10 in CoachRX 233 and Expensify: React Native's observers, Firebase's
  components): only `IteratorClose r, 1` marks the compiler's. A loop with a global read is a `for...of` again
  (about 240 in four apps, v96 generators' closes with them), and a `try` whose every way out returns or jumps
  has its `finally` back. Comparing the copies went on for ever where one held a `NaN` (Discord 30863).
- **Array patterns, and `yield*` in a `finally`** (`wip/generator-patterns`): a pattern prints when it does the same on
  every path (holes, defaults, a rest, in generators too): 2,600 fewer lines on CoachRX 233. v96 lost the default of
  `[a, b = a]`. A call in a pattern printed its hidden receiver (`str.replace(str, …)`). A `.return()` during a `yield*`
  runs the `finally`s around it on v98/v99 (CoachRX 230 4546), and one inside a `for...of` in nested `try`s reads as
  the source has it (Discord's role save)
- **`finally`s, defaults and patterns that suspend** (`wip/generator-finally`): v96 `.return()` runs a `finally` that
  yields, is left early or is around a `yield*`; a captured parameter's default stays (Expensify, Sentry's HTTP module);
  a pattern's later elements are values (Discord 5736)
- **Generators stopped inside a `for...of`** (`wip/v96-forof-finally`): the iterator is closed and the `finally` runs, v96
  to v99; 175 loops closed by hand in CoachRX 233, Expensify and Discord are `for...of` again. A closure above such a
  loop reads the loop's variable.
- **Closures made in a loop** (`wip/repeated-names`): each round has its own variable again (Redux's `bindActionCreators`).
- **The last `for-in` loops** (`wip/repeated-names`): over a global, and in generators; `__forInKeys` is 0 on all five apps.
- **Globals a module declares again** (`wip/repeated-names`) print as `globalThis.X`. 87 → 59 rows.
- **Helpers called above their definition** (`wip/early-closure-reads`): Discord 17334, 7 names. `early_calls.mjs` is in the gate.
- **Patterns declared in place** (`wip/patterns-in-place`): `const { a, b } = x`, 17,000 fewer lines on CoachRX 233.
- **Small fixes, second batch** (`wip/small-undeclared-2`): inlined calls inside copies put back, and six more. 112 → 87 rows.
- **Small fixes** (`wip/small-undeclared`): slots of one owner never share a name; Discord 17450 compiles. 131 → 112 rows.
- **An outer variable stored in one branch only** (`wip/conditional-stores`): d3-timer's list head. 134 → 131 rows.
- **Two more factories for functions that create themselves** (`wip/self-creating`): lodash's `merge`, `createHybrid`. 166 → 134 rows.
- **One name per slot over its shared bodies** (`wip/shared-slot-names`): Expensify 2471, 508 → 7 references. 173 → 166 rows.
- **Host globals** (`wip/host-globals`) and **captures from an enclosing block** (`wip/captured-in-blocks`): 211 → 173 rows.
- **Speed** (`wip/speed-serial-passes`, `wip/speed-allocator`), output unchanged: CoachRX 233 28.5 s to 12.6 s, Discord 188 s to 65 s.
- **A4d-i to iv, and most of v** (`wip/a4d-declarations`, `wip/a4d-writes`): 761 → 211 rows, out of order 617 → 500.
- **Retry loops and skipped code** (`wip/retry-loops`): lost blocks, counted in printed code only, 12 on all five apps.
- **Short-circuit shapes left from G3d** (`(a && b || c) && d`, also in a loop): checked, right on v96, v98 and v99.
- **Plans archived:** finished stages moved to `done/`, open parts kept under the old names.

**2026-12-26**

- **Object rest** (`wip/object-rest`): one inside a larger expression keeps its omitted keys out (162 lines); a
  default export set on the marked exports; wide module ids as the bundle writes them.
- **Variables never set, code out of order** (`wip/esmodule-values`): two checks in the gate, and their fixes:
  Metro's own values, module id `-2`, the `__esModule` mark, a slot's name in every reader, calls held
  past a store. Never set 366 → 146, out of order 723 → 619, 65 rows gone.
- **B4** (`777932c`, `wip/b4-placement`): placement, evaluation order, use before declaration (0 on all five).
- **B3b's names** (`4f4da22`, `wip/helper-row-names`): inlined cleanup calls are put back too.
- **B3c and closures that create each other** (`8bb2391`, `wip/b3-mutual`, with `wip/b3-chainable`):
  helpers are made from their copies; ts-pattern's matchers call one `chainable`. Nine rows accepted.
- **More than 127 scopes in a function** (`12441df`, `wip/many-scopes`): they shared one level. 54 rows gone.
- **Globals** (`5a34c4b`, `wip/known-globals`): a real global is no fault (1,074 rows), and no slot hides one.
- **Modules of one name** (`15c9a6b`, `wip/one-import-name`): each keeps a variable of its own. About 1,370 rows gone.
- **Several scopes in one function** (`661036c`, `wip/several-scopes`): their names stay apart. 694 rows gone.
- **A4a, the shadow allocator** (`78968c6`): built and measured, log only.
- **Samples for large-app regressions** (`e03c9b2`), and ratchet rows by variable, not name (`649abd1`).
- **Unplaced captures** (`969b57c`): functions shared by several creators are placed in every scope.
- **Package names for modules:** measured, not worth building; about half of 44 sampled labels were wrong.

**2026-12-25**

- **Code after a `try` printed inside it** (`wip/v96-finally`), and errors lost after the handler.
- **A `finally` that throws or suspends** (`wip/swallowed-error`): no raw generator left on any bundle.
- **Two variables of one name** (`wip/module-branch-values`, `wip/own-name-clash`): wrong-variable
  references 16,480 → 11,736. 25 rows accepted.
- **Lost values, writes, calls, exports and text** (`wip/recompile-finds`, `wip/boolean-values`,
  `wip/lost-exports`, `wip/dropped-objects`, `wip/call-and-text`), found with the recompile check.
- **Recompile check** (`wip/recompile-check`): `recompile_check.py`, now in the gate.
- **Two silent errors found against npm source** (`54e3752`).
- **Labelled blocks** (`wip/labelled-blocks`): lost blocks 12,161 → 1,206, undeclared 19,776 → 11,323.

**2026-12-24**

- **Conditions that lost their second half** (`wip/lost-conditions`): lost blocks 13,953 → 12,161.
- **Raw generator machines** (`wip/discord-raw-machines`): 35 → 6.
- **Builtin calls taken for the bundle's own** (`wip/builtin-calls`), and small fixes (`wip/small-fixes`).
- **Parameter names** (`wip/name-ranks`, `wip/param-names`): one order of evidence. BINDING_MODEL.md §9.
- **Wrong-variable check** (`wip/binding-check`).
- **Array defaults, object rests, function expressions, classes, B2 double effects, parent cycles**
  (`713420d`, `8522dae`, `c93a032`, `a9572db`, `89eb505`). OUTPUT_DEFECTS_PLAN.md §10–12.
- **BINDING_MODEL step 3** (`7fc1f52`).

**2026-12-23 and earlier**

- **BINDING_MODEL steps 1 and 2** (`93dedbe`, `900055d`), option (c) adopted (`0751829`); gate tooling (`6597808`).
- **Speed, output byte-identical** (23 and 24): Discord about 58 → 6 min, `d875afe` to `f35e2eb`.
- **Guarded copy** (`f653baf`) and **`item10010`** (`41dd734`).
- **Plan B:** B0, B1a–B1c, B3a steps 1–2, B2 (`0a6f095`).
- **IDENTITY_PLAN A3:** steps 1–3, 4.0–4d, 5a, 5a2, 5b; 5c rounds one and two.
- **SELF_CREATING_SHARED_PLAN:** SC0, SC2a, SC2c, SC3.
- **LATER_FIXES_PLAN:** item 1, L1–L4, L5's `gen_delegate` and `gen_try_catch_finally`.
- **GENERATOR_LIFT_PLAN:** G0, G1, G2, G3a, G3b, G3c, G3d (most of it).
