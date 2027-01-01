# Status: what is open, and where its numbers come from

One page for every open item, with its latest number and the commit it was measured on. The plan docs
hold the design; finished ones are in the `done/` folders. When an item changes, update its row here.
Open work comes first. A finished item leaves its table and becomes one short line under Done, at the bottom;
its details go to `LOG.md` in the `done/` folder of its stage.

Last updated 2027-01-01. The open items that could be counted in the nine apps or tried in a snippet were checked on
2026-12-31; the others keep the number, and the commit or date, they had.

## In flight

| Branch | What |
|---|---|
| none | |

## Order of work

Wrong code first, then what tells us about wrong code, then speed, then readability, then naming, which has no
known fault left. Closure naming is one subsystem, so its branches run one after another; the rest may run beside them.

1. **A method called without its object:** `const f = o.m; f(x)` prints `o.m(x)`, which passes `o` as `this` (below).
2. **Status's largest function:** IR generation 21 s and W1 13 s, on one core. No other app needs it.
3. **`new X()` with an inlined constructor:** the 120 places left, in Discord and CoachRX 2.1.233.
4. **Parameter defaults still in the body,** under 40 functions.
5. **Object literals that stay open:** read what is left before changing anything.
6. **Generators:** native `for await`, v96 array patterns with a rest element, then one lifter in place of two (G5) and the leftovers in lifted bodies (G6).
7. **Naming:** accesses the scope graph doesn't place (A2c3), then the rest of A3, then readable names for `fn31451_of`, then a copied `first1` that
   keeps its name over a better one (about 20 in Discord, `product` and `width` among them).
8. **Write path:** string packing P3a, the measurement P3 waits for.

Not in line: rows marked parked, research or blocked, and the minor ones with no app case.

## Gate state

**Last full gate:** `wip/loop-headers` (`24047ca`), 2027-01-01, with `--bundles`: every step passed but the lists, for 75 new rows, all looked at: 63 of the
input check's new kind, 5 inputs and 7 work counts. 74 are accepted and 69 gone ones dropped. **Not accepted yet:** Rocket.Chat 661 `f20946` `===`, app 1, ours 3,
right and the same function as Mattermost's accepted `f43649`; until it is, the work counts fail for Rocket.Chat. The input check finds its loops another
way since; its rows for the nine apps are the same. No raised limit, no app skipped.

The accepted rows of each list, and the seconds one app takes to decompile alone (quick build):

| Bundle | HBC | Work counts | Inputs | Out of order | Lost text | Bad variables | Seconds |
|---|---|---|---|---|---|---|---|
| Equinox 11.48.0 | 96 | 7,903 | 1,498 | 65 | 33 | 1 | 17 |
| CoachRX 2.1.230 | 96 | 7,444 | 839 | 25 | 42 | 3 | 10 |
| Mattermost 2.47.1 | 96 | 9,300 | 1,818 | 81 | 111 | 1 | 19 |
| Status 2.34.4 | 96 | 2,609 | 2,849 | 25 | 4 | 1 | 80 |
| Expensify 9.5.14-3 | 98 | 12,427 | 528 | 93 | 9 | 2 | 54 |
| Discord 350.8 | 98 | 13,737 | 1,516 | 160 | 15 | 6 | 81 |
| CoachRX 2.1.233 | 99 | 6,313 | 226 | 26 | 5 | 2 | 15 |
| BlueWallet 8.0.5 | 99 | 4,478 | 434 | 71 | 6 | 1 | 15 |
| Rocket.Chat 4.80.0 | 99 | 3,901 | 207 | 36 | 5 | 2 | 15 |

- **A row is not a fault, nor proof there is none.** Most are hermesc's own doing. The work counts and the inputs were read by kind and by sample, not row by row.
- **Zero on all nine:** unparsable modules, lost blocks, unrecovered for-in loops, raw generator machines, `closure_unknown_N`, and variables used
  before their declaration, but for BlueWallet's 18, which are bignumber.js's own order.
- **Bad variables:** 19 rows accepted; of those read ([IDENTITY_PLAN.md](03_analysis/closure_model/IDENTITY_PLAN.md) A4), none prints wrong code.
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
| A method read into a variable and called from it (`const f = o.m; f(x)`) prints `o.m(x)`: `this` is then `o`, where the app passes none | `inline/strip_this.rs` drops the call's receiver, then the read is inlined (stage F7) | open, seen in a sample on v96, v98 and v99; in the apps lodash's `conformsTo` and two date formatters in Discord, not known to use `this` | 11 places the input comparison can see, the real number is not known |
| Parameter defaults still in the body: one built with branches of its own, one below a destructured parameter (`f({ a }, t = Date.now())`), one that is no literal below other code, and a class constructor's in a native class on v99. The function's `length` is then one too high | `pipeline/context/param_defaults.rs`, `default_steps.rs` | open, minor | under 40 functions, Expensify 911 among them. Babel's `arguments[N] === undefined` left: Mattermost 190, CoachRX 2.1.230 59, Equinox 46, Rocket.Chat 27, Status 10, Expensify 1; how many are defaults was not read for the first two and Status |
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
| Known gaps in the checks: some undeclared variables inside functions are missed; the `CallRequire` half of the `eval` fix has no test; the input comparison misses most swaps of two local variables | `scripts/measure/` | open | swaps planted: about 6 of 40 found |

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
| `new X()` with X's constructor inlined by hermesc still prints as `Reflect.construct(Object.getPrototypeOf(X), […], X)` where part of the constructor was computed ahead, returns early, or was given a function | `class_patterns/inlined_derived.rs` | open, readability | places: Discord 114, CoachRX 233 6 |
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
| A native `for await` (v98, v99) prints as the iterator calls it stands for; with a `yield` inside one, an async generator stays raw | open | 0 in five apps when last counted; still so in a snippet on v98 and v99 |
| v96: an array pattern with a rest element that sets members prints step by step (04_transforms/RISKS.md) | open | not counted; still so in a snippet, where v98 and v99 print the pattern |
| A literal stays open where a value would pass a call or a property read it may not (`o = { a: f(), b: null }; t = p.x; if (t) …; o.b = t`), or a method is read off its object first (`t = o.t; obj.b = t.call(o, …)`) | `transforms/objects/sink.rs`, `slot_fills.rs`, `inner.rs` | open, minor; most of what is left was not read | stores with a block between: Equinox 6, CoachRX 233 1,112, BlueWallet 869, Rocket.Chat 677 (were 17, 1,938, 1,319, 1,115) |
| G5: one generator lifter in place of two | open, cleanup | – |
| G6: temporaries and loader calls left in lifted bodies | open; count first | – |

### Structure

| Item | Where | State | Latest numbers |
|---|---|---|---|
| Function bodies kept as data until the module prints, each printed once, children first: checks then see variables, not words. Steps 1 (parameter defaults), 2 (getters, `export *`, private names), 3 (methods, `FunctionText`), 4 (loop and `catch` variables) and 5 (printed once, `rendering/in_order.rs`) are done. Left until something needs it: 6, the cache stores the bodies, and with it import renames on variables, still on text since the nested functions are text by then | `rendering.rs` (`prepared`, `inline_bodies`), `codegen/` (`rename_everywhere`) | parked | peak memory with the data kept: Discord 4,571 MB against 4,242, Equinox 1,577 against 1,559. Cache, Discord: 561 MB, bodies 242 MB where the text is 121. The import rename touched 2 places in the six apps, both right |

### Speed

Only Status has a step worth the work; elsewhere no single pass is left that is.

| Item | Latest numbers (`--log timing=debug`) |
|---|---|
| The largest, Discord, quick build, `d0b0562` (75 s in all) | IR generation 9.4 s, codegen 9.2 s: both use every core. W17 5.2 s, W16b 4.0 s, W1 3.5 s, W10 3.0 s, W16g 2.9 s |
| Still on one core for most of their time | W1's ordered analysis, W10 and W11 naming, W16b, W16g's plan, SC2c, W16h; none is over 2 s by itself |
| **Next:** Status, 80 s: function 273, the body of module 15, runs on one core | IR generation 21 s (5 s of it "to statements"), W1 13 s |
| Per-function work: F18, structure recovery, SSA inside IR generation | – |
| The import map is built once per module; W17's `with_shared_imports` could cover it | CPU time only |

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
| 01-01 | – | A `finally` kept on every `return` of a generator (Rocket.Chat's `downloadMediaFile`); four more `finally`s in BlueWallet; 17,400 leftover lines of v96 `new`s and `for…in`s; array patterns only of lists; reads at the top of a loop that ran once (149 loops changed); module ids for a function's own `arg6[0]` (BlueWallet's scrypt) | Unmatched cleanups join the gate, v96 generators too; the input check lists what the app does in a loop and ours does outside; Shopify, a one-off test, finishes in 77 s |
| 12-31 | Locals named like an outer variable. Closed on checking: d3's `hue` declares `diff1` once; no `closure_unknown_N` prints in any app | Code after a `try` with several ways out, in generators too; 95 more `finally`s in them; calls doubled by JSX props; modules loaded only behind a branch | Status 99 s to 80 s; nested loops; full gate 12 min to 8; the input comparison joins the gate, then sees `typeof`, `.apply` and one thing done twice |
| 12-30 | Mattermost 3382; modules of one name | Lost `new`s, calls and updates; `eval`; comparisons' parentheses; optional modules; no app loses a block; more literals close; bodies, imports and exports as data; `--show-offsets` | Status finishes, and joins the gate with Mattermost; order rows are a list |
| 12-29 | Reads nothing sets; A4e closed; BlueWallet and Rocket.Chat, the rest | One rule for when code may move; `NaN` and `this` tests; props an element lost; v96 `async` functions | Gate time halved; work counts |
| 12-28 | Hidden variables; captured names; the last rows that printed wrong code | Babel subclasses and defaults; native async generators; unused reads kept | Discord 90 s to 75 s |
| 12-27 | A4d: 761 rows to 59; factories for functions that create themselves | `for…of`, `finally` and defaults in generators; array and object patterns in place | CoachRX 233 28 s to 13 s, Discord 188 s to 65 s |
| 12-26 | B3, B4, several scopes, globals, one name per import | Object rest | Samples for large-app regressions |
| 12-25 and earlier | Binding model; plan A to A3 5c; plan B to B3a; SC0, SC2a, SC2c, SC3 | Labelled blocks; lost conditions; generators G0 to G3d | Recompile check; Discord 58 min to 6 |
