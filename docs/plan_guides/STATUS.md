# Status: what is open, and where its numbers come from

One page for every open item, with its latest number and the commit it was measured on. The plan docs
hold the design; finished ones are in the `done/` folders. When an item changes, update its row here.
Open work comes first. A finished item leaves its table and becomes one short line under Done, at the bottom;
its details go to `LOG.md` in the `done/` folder of its stage.

Last updated 2027-01-02. The open items that could be counted in the nine apps or tried in a snippet were checked on
2026-12-31; the others keep the number, and the commit or date, they had.

## In flight

| Branch | What |
|---|---|
| – | nothing |

## Order of work

Wrong code first, then what tells us about wrong code, then speed, then readability, then naming, which has no
known fault left. Closure naming is one subsystem, so its branches run one after another; the rest may run beside them.

1. **Speed, what is left:** nothing large and simple; see Speed below for the two things known.
2. **Object literals that stay open:** 17,950 (were 51,251); most of them, 14,619 when last counted, close only if a value that can't move gets a name of its own. To decide.
3. **Generators:** little is left to gain: no native `for await` in the nine apps, two v96 array patterns with a rest element at most, then one lifter in place of two (G5).
4. **Naming:** accesses the scope graph doesn't place (A2c3), then the rest of A3, then readable names for `fn31451_of`, then a copied `first1` that
   keeps its name over a better one (about 20 in Discord, `product` and `width` among them).
5. **Write path:** string packing P3a, the measurement P3 waits for.
6. **Another module, in a module's own body:** `module_check.py` compares functions only. Of 853 planted swaps it missed, 828 were used only while the module loads; why it missed the other 25 is not known.

Not in line: rows marked parked, research or blocked, and the minor ones with no app case.

## Gate state

**Last full gate:** `wip/module-targets` (`21cdfdc`), 2027-01-02, with `--bundles`: all nine steps passed in 9:26, no app skipped, no row new and none gone. It was the first with
the check for another module (`module_check.py`), which runs beside the others; none is allowed and the nine apps have none.

The accepted rows of each list, and the seconds one app takes to decompile alone (quick build):

| Bundle | HBC | Work counts | Inputs | Out of order | Lost text | Bad variables | Seconds |
|---|---|---|---|---|---|---|---|
| Equinox 11.48.0 | 96 | 7,944 | 1,295 | 82 | 33 | 1 | 17 |
| CoachRX 2.1.230 | 96 | 7,487 | 592 | 33 | 42 | 3 | 10 |
| Mattermost 2.47.1 | 96 | 9,386 | 1,145 | 110 | 111 | 1 | 19 |
| Status 2.34.4 | 96 | 2,619 | 1,566 | 45 | 4 | 1 | 60 |
| Expensify 9.5.14-3 | 98 | 12,437 | 507 | 95 | 9 | 2 | 54 |
| Discord 350.8 | 98 | 13,372 | 569 | 157 | 15 | 1 | 68 |
| CoachRX 2.1.233 | 99 | 6,305 | 169 | 27 | 5 | 2 | 15 |
| BlueWallet 8.0.5 | 99 | 4,478 | 395 | 71 | 6 | 1 | 15 |
| Rocket.Chat 4.80.0 | 99 | 3,917 | 208 | 36 | 5 | 2 | 15 |

- **A row is not a fault, nor proof there is none.** Most are hermesc's own doing. The work counts and the inputs were read by kind and by sample, not row by row.
- **Zero on all nine:** unparsable modules, lost blocks, modules loaded through another loader, functions that use another module, unrecovered for-in loops, raw generator machines, `closure_unknown_N`, and variables used
  before their declaration, but for BlueWallet's 18, which are bignumber.js's own order.
- **Bad variables:** 14 rows accepted; of those read ([IDENTITY_PLAN.md](03_analysis/closure_model/IDENTITY_PLAN.md) A4), none prints wrong code.
- **Small limits, each row read and harmless:** a `const` written (Equinox 1), variables never set (13 in five apps), hidden variables (18 in seven).
- **Where the limits are:** `scripts/build/output_baseline.tsv` and the lists beside it, `work_counts/`, `inputs/`, `out_of_order/`,
  `recompile_losses/` (lost text), `bad_variables/` and `unfit_machines/`. What each means: [docs/GATES.md](../GATES.md).
- **Without `--bundles`,** `output_ratchets.sh` skips the large apps, Discord among them. Compare the times in `<label>.times.tsv` before a merge.
- **`round-trip` can fail on a busy machine:** its node runs stop after 5 s. Run it again alone.
- **Snapshot:** `feat-s3.latest` in `../hd-snapshots` names it; taken after each merge that changes output. Times per pass: `--log timing=debug` (docs/USAGE.md).

## Open items

States: **open** (planned, nobody on it), **parked** (tried, with the reason recorded),
**research** (needs a design before code), **blocked**.

### Wrong output

This code parses and does something else, or may.

| Item | Where | State | Latest numbers |
|---|---|---|---|
| Parameter defaults still in the body: built with branches of their own, guarded by "Trying to call a non-function", or a class constructor's in a native class on v99. The function's `length` is then one too high | `pipeline/context/param_defaults.rs`, `arguments_defaults.rs`, `default_steps.rs` | open, minor | 61 tests of `arguments[N]` left in the nine apps, hand-written checks among them (Rocket.Chat 21, Equinox 12, Mattermost 10) |
| Imports placed after a module's early `return` always load | `module_hoist/` | open, minor | – |
| `x++` whose value is not known to be a number, nor a BigInt, and that has no `++` form prints `+x + 1`: a BigInt throws there | `codegen/expr_gen.rs`, `transforms/numeric.rs` | open, no case known | of the modules that name BigInt in four apps, all 40 or so sites count places |
| `for (const x of …)` over a slot of the function's own prints one variable a round, where the bytecode has one for the loop; seen only through a closure kept past the round | none yet | open, minor: the source most likely had `const` | v96, v98 and v99, in a snippet |
| An object rest's pattern reads the omitted keys once more (seen only through a getter or proxy) | [04_transforms/RISKS.md](04_transforms/RISKS.md) | open, minor | patterns: CoachRX 2.1.233 208, Expensify 112, Discord 905 |
| A property read stays below a spread whose own iterator changes it | [04_transforms/MOVES.md](04_transforms/MOVES.md) | open, no app case | fixture `moves_keep_values`, on `KNOWN` |
| v96: a `break` or `continue` out of a `catch` with a `finally`, in a generator's loop, can run the `finally` twice | `machine_cfg.rs`, `fold_finally` | open, no app case | a text search of the nine apps found none. To see it: build `finally_stream.js` for v96 (the fixture is v98 and v99 only) |
| v98 and v99: a generator with one cleanup called from its slot and from a register stays a raw machine | `machine_cfg.rs`, `fold_finally` | open, no app case | `own` in `env/finally_sides_apart`; it runs right |
| `finally`s printed as two copies of their cleanup: right, only longer | `ir/builder/finally_match.rs` | open: needs the fold to work from the blocks | 2,436 handlers matched, 1,446 `finally`s printed (one can print more than once); about a dozen printed today are missed, half of them `catch {} finally {}` |
| `nested_destr` on v59, v60, v62, v71 | 04_transforms/RISKS.md | skipped unless those versions matter | 4 known round-trip rows |
| Work a function does more or less often than the app's | `scripts/build/work_counts/`; docs/GATES.md | open: the rows where ours does less were gone through; where ours does more, 1,122 rows were sampled, and the 16,609 of CoachRX 2.1.230, Mattermost and Status grouped and sampled: no wrong code found | table above |
| Known gaps in the checks: some undeclared variables inside functions are missed; the `CallRequire` half of the `eval` fix has no test; the input comparison misses most mix-ups of two local variables, and the order check can pair a function with another one (Expensify 7299) | `scripts/measure/` | open | 280 mistakes planted in each of two apps: 120 and 121 found; local variables 10 and 8 of 40 |

### Closure model and naming (one branch at a time)

Plan docs are in [03_analysis/closure_model/](03_analysis/closure_model/README.md).

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| Declarations decided by identity, which would retire the older declaration passes and the placeholder parsers | [IDENTITY_PLAN.md](03_analysis/closure_model/IDENTITY_PLAN.md) A4e | parked: large, no known output fault needs it | 31 passes measured, 28 still change output |
| `closure_N` slot pairs merged at render | the same | open; not counted since 2026-12-24 | Equinox 1, CoachRX 6, Expensify 15, Discord 19 |
| Passes that still rename by spelling, and the A3 exit | IDENTITY_PLAN.md A3 | open | renames with no identity after W6: 0 in Equinox, CoachRX 230 and CoachRX 233 (were 397 and 129 on Equinox and 233); at codegen: Equinox 2,311, CoachRX 230 1,854, CoachRX 233 81, at `b78aee5`; after W6 Expensify 9, Discord 5, at codegen 96 and 28, at `0f68365` |
| `separate_copy_names` (one creator holding several live copies) | IDENTITY_PLAN.md A3 5b | open | – |
| Accesses the scope graph doesn't place | IDENTITY_PLAN.md A2c3 | open | CoachRX 233: unresolved closures 1,932, off the chain 201, other 7; Equinox and CoachRX 230: none unresolved; at `b78aee5`. At `0f68365`: Expensify 2,615, 495 and 14; Discord 2,924, 3,980 and 9 |
| Guarded copies of a named original (`callbackWrapper`) not called | INLINED_HELPERS_PLAN.md B2 | open | 0 of 18 and 0 of 21 copies, as of `c201cdc` |
| A subclass's `new X()` or `super(…)` that still prints as `Reflect.construct(Object.getPrototypeOf(X), […], X)`: the constructor tests a value hermesc knew, or makes a function that reads a parameter; six are `super(…)` in a constructor with two ways out | `class_patterns/inlined_derived.rs`, `inlined_around.rs` | open, readability, small | places: Discord 16, CoachRX 233 3 |
| Factories for unnamed functions print as `fn31451_of` | INLINED_HELPERS_PLAN.md B3b | open, readability | names: Discord 46, Expensify 42, CoachRX 233 30, Rocket.Chat 17, BlueWallet 8 |
| Factories over level-2 slots (`inlined_self_node`, `inlined_mutual_pair`) | INLINED_HELPERS_PLAN.md B3a | parked: no read in the five apps has their shape | 4 rows on `KNOWN` |
| Sibling blocks at a function's top level share one namespace | INLINED_HELPERS_PLAN.md B3a | parked, `wip/flat-block-names` (`26f8a16`) | needs measuring again |
| C10: the declaration pass refuses `closure_N$K` | [PLAN.md](03_analysis/closure_model/PLAN.md) C10 | open | still refused in `inline/declarations/mod.rs` |
| SC2b: self-creating families read on several scopes | [SELF_CREATING_SHARED_PLAN.md](03_analysis/closure_model/SELF_CREATING_SHARED_PLAN.md) | research | – |
| SC1: the parent for plain recursion through a helper | SELF_CREATING_SHARED_PLAN.md | blocked: every case also reads level 1 | as of 2026-12-19 |

### Harder to read but right

The plan for generators is [GENERATOR_LIFT_PLAN.md](04_transforms/GENERATOR_LIFT_PLAN.md).

| Item | State | Latest numbers |
|---|---|---|
| `decompile --function` doesn't see who awaits a machine, so one lifted for that stays raw | open, minor | CoachRX 233 F46701 |
| A Babel class's async method on v96 stays an entry of `_createClass` | open, minor | the function it is made in is not written out there, so its value is a call: Equinox 128 entries. They are defined after the class body's methods, so the order of the names changes |
| A Babel class made inside an `if` stays a function and a method list | open, no app case | `rebuild_babel_classes` reads a function's own list only; Rocket.Chat's one (module 1705) no longer shows |
| A native `for await` (v98, v99) prints as the iterator calls it stands for; with a `yield` inside one, an async generator stays raw | open, no app case | 0 in the nine apps (2027-01-01); still so in a snippet on v98 and v99 |
| v96: an array pattern with a rest element that sets members prints step by step (04_transforms/RISKS.md) | open, minor | two in the nine apps at most (Mattermost 573 and 2577, unread); still so in a snippet, where v98 and v99 print the pattern |
| A literal stays open where a value would pass a call or a property read it may not (`o = { a: f(), b: null }; t = p.x; if (t) …; o.b = t`) | `transforms/objects/sink.rs`, `slot_fills.rs`, `inner.rs` | open, minor | `wip/method-calls`: Equinox 2,522, CoachRX 230 905, Mattermost 1,052, Status 289, CoachRX 233 1,109, BlueWallet 834, Rocket.Chat 450, Expensify 3,249, Discord 7,540 |
| G5: one generator lifter in place of two | open, cleanup | – |
| G6: temporaries left in lifted bodies | open, minor | mostly method calls with a branch or a `yield` between: `wip/method-calls` took the others |

### Structure

| Item | Where | State | Latest numbers |
|---|---|---|---|
| Function bodies kept as data until the module prints, each printed once, children first: checks then see variables, not words. Steps 1 (parameter defaults), 2 (getters, `export *`, private names), 3 (methods, `FunctionText`), 4 (loop and `catch` variables) and 5 (printed once, `rendering/in_order.rs`) are done. Left until something needs it: 6, the cache stores the bodies, and with it import renames on variables, still on text since the nested functions are text by then | `rendering.rs` (`prepared`, `inline_bodies`), `codegen/` (`rename_everywhere`) | parked | peak memory with the data kept: Discord 4,571 MB against 4,242, Equinox 1,577 against 1,559. Cache, Discord: 561 MB, bodies 242 MB where the text is 121. The import rename touched 2 places in the six apps, both right |

### Speed

No single pass decides an app's time any more; Status still has one very large function.

| Item | Latest numbers (`--log timing=debug`) |
|---|---|
| Discord, quick build, `wip/speed-three` (68 s in all) | IR generation 7.1 s, W17 6.1 s, W16b 4.5 s, codegen 3.8 s, W10 3.0 s, W1 2.9 s |
| Status, the same (60 s in all) | IR generation 15.0 s, W16b 5.4 s, codegen 3.8 s, W1 3.5 s, W8 3.3 s, most of it in function 273, the body of module 15 (600,000 instructions), on one core |
| Known and left | Structure recovery reads a function again for each ending it labels (`print_the_rest`) and copies its statements each time: about 2 s in Status, but every structure would have to hold them another way. B2 (1.8 s in Discord) takes its helpers in order, each changing the bodies the next one reads. Not traced: SSA's second pass (1.2 s) and `insert_declarations_impl` (1.4 s) on function 273 |
| Per-function work: F18, structure recovery, SSA inside IR generation | – |

### Read and write path

Each plan's own status line holds its state (see [README.md](README.md) § The lineage).

| Item | Plan doc | State |
|---|---|---|
| String packing P3, P4 | [06_write/string_packing/PLAN.md](06_write/string_packing/PLAN.md) | open; P3 waits for the measurement P3a |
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

- **`let`s read as `x()` that nothing sets:** the 13 left are the apps' own ([closure log](03_analysis/closure_model/done/LOG.md)).
- **Statement order:** what is left is by design, or two like functions compared ([output log](04_transforms/done/LOG.md)).
- **Lost text:** read for seven apps, all harmless; Mattermost's and Status's are in the order of work ([checks log](05_pipeline/done/LOG.md)).
- **A4e, cleanup:** two passes removed, the rest still do work ([closure log](03_analysis/closure_model/done/LOG.md)).

## Done, most recent first

What was wrong, the fix, its fixture and its numbers are in three logs:
[closure model and naming](03_analysis/closure_model/done/LOG.md), [output](04_transforms/done/LOG.md),
[speed, gate and checks](05_pipeline/done/LOG.md).

| Date | Closure model and naming | Output | Speed, gate and checks |
|---|---|---|---|
| 01-02 | – | A method goes back to its call when its arguments are in place (`f.call(o, …)` lines 87,420 to 54,285); 1,174 dynamic imports print as `import("…")`; open object literals 18,348 to 17,950 | The recompile check reads `import(…)` as the app's own call, and the input check compares the module each one loads (1,141 rows gone); a function that uses another module than the app's fails the gate (none does) |
| 01-01 | – | Values stored under a number key no longer land on a named property (122 literals, wrong in all nine apps); object literals close (51,251 open to 18,348); parameter defaults that stood below something (`arguments[N]` tests 332 to 61); one flag set for another where inlined copies became a helper (Discord 2020); a `finally` kept on every `return` of a generator (Rocket.Chat's `downloadMediaFile`); four more `finally`s in BlueWallet; 17,400 leftover lines of v96 `new`s and `for…in`s; array patterns only of lists; reads at the top of a loop that ran once (149 loops changed); methods called without their object keep their variable (about 850 calls); module ids for a function's own `arg6[0]` (BlueWallet's scrypt); 101 more inlined subclass `new`s; `importDefault` printed as `require` in eight Discord modules, and 220 modules with real imports for `globalThis.__r`; one import for each of Metro's loaders (1,259 Discord modules); `import * as X` for all a module exports, `import X` for its default (344,000 imports) | Unmatched cleanups join the gate, v96 generators too; the input check lists what the app does in a loop and ours does outside; Shopify, a one-off test, finishes in 77 s; Status 88 s to 60 s, Discord 81 s to 68 s; dead code and second copies removed, one hook for a variable in every walk, `plan_env_levels` split into stages; a decompile no longer hangs now and then while matching inlined `new`s; the input check sees what a function tests, returns, throws and puts at a key; the loader a module calls, and the form of each import, are checked against the bytecode |
| 12-31 | Locals named like an outer variable. Closed on checking: d3's `hue` declares `diff1` once; no `closure_unknown_N` prints in any app | Code after a `try` with several ways out, in generators too; 95 more `finally`s in them; calls doubled by JSX props; modules loaded only behind a branch | Status 99 s to 80 s; nested loops; full gate 12 min to 8; the input comparison joins the gate, then sees `typeof`, `.apply` and one thing done twice |
| 12-30 | Mattermost 3382; modules of one name | Lost `new`s, calls and updates; `eval`; comparisons' parentheses; optional modules; no app loses a block; more literals close; bodies, imports and exports as data; `--show-offsets` | Status finishes, and joins the gate with Mattermost; order rows are a list |
| 12-29 | Reads nothing sets; A4e closed; BlueWallet and Rocket.Chat, the rest | One rule for when code may move; `NaN` and `this` tests; props an element lost; v96 `async` functions | Gate time halved; work counts |
| 12-28 | Hidden variables; captured names; the last rows that printed wrong code | Babel subclasses and defaults; native async generators; unused reads kept | Discord 90 s to 75 s |
| 12-27 | A4d: 761 rows to 59; factories for functions that create themselves | `for…of`, `finally` and defaults in generators; array and object patterns in place | CoachRX 233 28 s to 13 s, Discord 188 s to 65 s |
| 12-26 | B3, B4, several scopes, globals, one name per import | Object rest | Samples for large-app regressions |
| 12-25 and earlier | Binding model; plan A to A3 5c; plan B to B3a; SC0, SC2a, SC2c, SC3 | Labelled blocks; lost conditions; generators G0 to G3d | Recompile check; Discord 58 min to 6 |
