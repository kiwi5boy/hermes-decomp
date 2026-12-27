# Status: what is open, and where its numbers come from

One page for every open item across the plan docs. Plan docs hold the design and the history;
this file holds the state, and the latest number with the commit it was measured on. When an
item changes state or gets a new number, update its row here, not the plan doc. A finished item
leaves its table and becomes one line under Done.

Last updated 2026-12-26, `feat/s3` with `wip/b4-placement` merged (`777932c`). Open work first; done work at the bottom.

## In flight

| Branch | What | Left before merge |
|---|---|---|
| none | | |

Next snapshot of `feat/s3`: with the next batch of merges that change output.

## Order of work

Closure naming is one subsystem, so these run one after another. Generators, output defects and
tooling may run beside them. Speed work waited for the name ranks (merged): queueing for the
large-bundle lock costs more than any remaining pass (decided 2026-12-24).

Changed 2026-12-26 (agreed with the user): most time went to regressions found late, on the large
apps, and to ratchet rows that only changed name. So the checks come first, then the allocator.

1. **A small sample for each large-app regression,** as it comes up: `tests/fixtures/bundles/`, listed at
   the end of `output_baseline.tsv`, run by every quick ratchet (under 2 s). From here on: trace the
   cause before a fix, one fix per commit.
2. **A4a, the shadow allocator:** built, measured and merged 2026-12-26 (counts in
   IDENTITY_PLAN.md A4). At first naming alone would have fixed 582 bad-variable rows and 1,922
   lacked a declaration; `wip/several-scopes` (2026-12-26) took 694 rows off the lists with two small
   fixes and `wip/one-import-name` (2026-12-26) about 1,370 more. **A4b–A4e are on hold** (agreed
   2026-12-26): they would reach 535 rows. The rows with no variable known were mostly real globals.
3. **The rest of B3** ([INLINED_HELPERS_PLAN.md](03_analysis/closure_model/INLINED_HELPERS_PLAN.md)): the
   exit (ts-pattern's matchers call one `chainable`), B3c, and closures that create each other are
   done 2026-12-26, and B3b's names. The level-two factories (`inlined_mutual_pair`,
   `inlined_self_node`, the only fixtures on `env_model.rs`'s `KNOWN`) stay parked: no unplaced read
   in the five apps has their shape.
4. **B4:** placement, evaluation order and use before declaration are done 2026-12-26 (`wip/b4-placement`)
   but for one part of the order: a call printed below a read it may change. Next: a new measurement,
   then the decision on A4b–A4e.

Queued beside these, after the branches in flight are merged:

- **Checking the output against published packages** (requested 2026-12-25, ahead of the rest of
  B3). The packages Equinox lists were compared by hand; what is left runs without them:
  `scripts/measure/recompile_check.py` compiles our output again and compares each module's names,
  strings, numbers and calls with the bundle's (docs/GATES.md). At `8c87efd`, modules that
  hold the same facts: Equinox 7,842 of 8,298, CoachRX 233 4,637 of 5,049, CoachRX 230 4,467 of
  4,822, Expensify 11,862 of 13,421, Discord 16,112 of 18,766. It is part of the ratchets now, on
  text that is gone. hermesc refuses one module: Discord 17450 nests too
  deep (590 inlined `instanceof` guards; printing `if (!ok) throw …;` first would flatten it).
  CoachRX 233 ships no package list; 323 packages inferred from its Expo SDK 58,
  version strings and the app's own architecture notes match 1,644 modules, 15 with a
  difference, all explained. Its chart library is victory-native 45 on Skia.
  The `lost` rows whose text is elsewhere in the module: the richest on CoachRX 233 and Equinox were
  read (2026-12-25), and what they showed is fixed; the other three bundles' are not read. Known harmless: property reads
  with no use, a `require`'s second argument (the package path), `__assign`.
- **Package names for modules:** measured 2026-12-25, not worth building offline. The list and its
  order place 129 of 282 packages, and about half of 44 sampled labels were wrong.

## Gate state

- At `956c529` (`wip/helper-row-names`, with `--bundles`): passed, no exceptions; 836 rows in the lists.
- At `9cef29a` (`wip/b3-mutual`, with `--bundles`): passed but for nine accepted rows (old faults under a
  helper's name) and two clippy errors, fixed in `00622e3` with the same output. 841 rows in the lists.
- **Gate** (`RATCHET_JOBS=1 bash scripts/build/gates.sh --nextest --sample`) at `851fdda` (labelled blocks):
  passed; at `04a7850` (calls and text) too, but for the accepted row Equinox 3884 `obj4`. Round trip 262
  pass, its one failure (`capture_vs_local`, v96) on the known list.
  At `8531d19` (`wip/lost-exports`): the same, but for the rows accepted on 2026-12-25.
  At `c364741` (`wip/boolean-values`) and `b949b0c` (`wip/recompile-finds`): passed, no exceptions.
  At `8c87efd` (`wip/own-name-clash`): passed but for the accepted row Equinox 909 `window`. Round trip
  263 pass, no failure.
  At `8ae044c` (the error lost in a nested `finally`): passed, and the five apps have the same rows as `8c87efd`.
  Round trip 265 pass, one failure (`await_nested_finally`, v96: the inner `finally` runs twice), on the known list.
  At `1544990` (`wip/v96-finally`): passed, no exceptions, and the five apps have no new rows. Round trip 274
  pass, one failure (`gen_finally_suspends`, v96), on the known list; `await_nested_finally` passes.
  Rows named by name below and before 2026-12-26 are from the two lists `bad_variables` replaced.
  At `03b6c9b` (`wip/unplaced-captures`): passed, round trip the same; the large apps have 16 new or raised rows
  (Expensify 14, Discord 2), accepted by the user on 2026-12-26.
  At `e586658` (`wip/rows-by-variable`), with `--bundles`: passed on all five apps, but for one CoachRX 230
  row its list had under an async body's wrapper (the list was made before the fix). Output unchanged.
  At `5f7c3fc` (`wip/regression-samples`), with all five apps (`--bundles`): passed, no new or raised row.
  At `50d86e2` (`wip/a4a-shadow-names`), with `--bundles`: passed, no new or raised row.
  At `1209842` (`wip/several-scopes`), with `--bundles`: passed but for one row, accepted by the user on
  2026-12-26: lodash's `obj22`, undeclared 8 times instead of 7 (CoachRX 233 2366, Expensify 1348, Discord 12).
  At `9b5364e` (`wip/one-import-name`), with `--bundles`: passed but for 21 Discord rows, accepted by the user
  on 2026-12-26: 20 keep their fault and count under the register that is read, and 5966 `guild_id`, already
  undeclared, is read 9 times instead of 8.
  At `723c2df` (`wip/known-globals`), with `--bundles`: passed, no new or raised row.
  At `dfeaf4a` (`wip/many-scopes`), with `--bundles`: passed, no new or raised row, 54 fewer (905 in all:
  Expensify 327, Discord 272, CoachRX 233 182, Equinox 71, CoachRX 230 53). A function's scopes past the
  127th shared one level and read each other's variables, with declared names, so no check had seen it.
- **Snapshot:** `5a34c4b0b3d9`, before `wip/many-scopes`.
- **Run time:** Discord ~6 min, a snapshot ~12 min. Per pass: `--log timing=debug` (docs/USAGE.md).
- **Numbers per bundle.** At `03b6c9b`. Ceilings are
  `scripts/build/output_baseline.tsv`. In brackets: before labelled blocks.

| Bundle | Unparsable | Consts written | Raw machines | Lost blocks | Unrecovered for-in | Undeclared refs (pairs) | Copies called |
|---|---|---|---|---|---|---|---|
| Equinox 11.48.0 | 0 | 1 | 0 | 4 (2,541) | 1 | 868 (187) | 0 of 0 |
| CoachRX 2.1.233 | 0 | 0 | 0 | 128 (914) | 0 | 806 (190) | 36 of 146 |
| CoachRX 2.1.230 | 0 | 0 | 0 | 2 (292) | 1 | 552 (137) | 0 of 0 |
| Expensify 9.5.14-3 | 0 | 0 | 0 | 325 (4,965) | 1 | 2,186 (672) | 100 of 401 |
| Discord 350.8 | 0 | 0 | 0 | 737 (3,449) | 4 | 2,792 (451) | 390 of 757 |

## Process rules

- **One branch at a time per subsystem.** The closure naming code is one subsystem: the closure
  context, `call_originals`, `shared_bodies` / `shared_body_variants`, `inlined_slices`,
  `creation_factory`, the naming passes W6–W12 and the declaration pass. Fixes there interact
  even when their merges are clean. Other subsystems (generators and structuring, output
  defects, the write path, tooling, byte-identical speed fixes) may run in parallel.
- **Every comparison is against the latest `feat/s3` snapshot**, and every number names the
  commit it was measured on. A number taken on an older build says "as of <commit>" and isn't
  used to attribute a change.
- **A new undeclared name counts, even when the total falls.** A fix that removes some names
  and adds others is a trade; the bad-variable check fails on it. Fix the trade or stop and report;
  don't `accept` it to get a merge through.
- **Tooling** ([docs/GATES.md](../GATES.md)): the bad-variable check runs in every ratchet
  (`scripts/build/bad_variables.sh check|lower|accept|init`): a variable that prints under a name
  nothing declares, or one that resolves to another variable; `snapshot.sh` takes a
  `feat/s3` baseline once per batch of merges that change output; `compare_snapshot.sh` diffs a
  branch against it; `gates.sh --sample` checks the modules in `scripts/build/sample_modules.tsv`.
  Large runs go through `scripts/measure/large_lock.sh`. Speed fixes are checked byte for byte
  against the snapshot's `out.js`.

## Open items

States: **in progress** (see In flight), **open** (planned, nobody on it), **parked** (tried,
with the reason recorded), **research** (needs a design before code), **blocked**.

### Wrong output, known cause or sample

These print code that parses and does something else.

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| Names that print as another variable: a second parameter printed as the first, a lost store whose readers find another variable of the name, a block's `let` read from outside it (`_isNativeReflectConstruct`), a local over a global (`Promise`) | the lists `scripts/build/bad_variables/*.tsv`; docs/GATES.md "The bad-variable ratchet" | open; A4 should lower it | rows / references, undeclared ones included, after `wip/known-globals`: Equinox 71 / 264, CoachRX 233 188 / 672, CoachRX 230 53 / 160, Expensify 364 / 2,794, Discord 283 / 1,044 |
| A store is lost and its readers find another variable of the name: Equinox 1330 and CoachRX 233 1558, 1601 (`idleSpanOptions`: a captured slot and a local are both `obj`; printed again since `2811862`, still under the shared name), Equinox 3884 `obj4` (accepted by the user, 2026-12-25) | IDENTITY_PLAN.md A4 | open, waits on A4a | 4 modules |
| Lost blocks labelled blocks don't reach | GENERATOR_LIFT_PLAN.md G3 open 4 | open, causes not sampled yet | at `2b87463`: 4 / 128 / 2 / 325 / 747 (Equinox, CoachRX 233, CoachRX 230, Expensify, Discord) |
| Two variables under one name, in code labelled blocks brought back, accepted by the user (2026-12-25): Equinox 1808 and 5004, CoachRX 230 2137 (`isFunction`, `items1`, `obj`, `obj2` and others), Expensify 11543 `ERROR`, 3421 `authToken2`. Names already wrong or unresolved that it reads again: Equinox 5240, Expensify 10274, 2143, 8570, 8694, Discord 18220 | IDENTITY_PLAN.md A4 | open | 15 new rows, 6 raised |
| Wrong and undeclared names the raw machine merge added, accepted by the user (2026-12-24): two variables of one function share a spelling, in code that was missing or already wrong. Expensify 122 `set`, `map3` (React's strict-mode warnings), 6252 `fn`, 3320 `flag2`; Discord 988 `fn` (Sentry's `sdkInfoIntegration`, which also calls itself). A leftover `const tmp2 = dependencyMap` in Expensify 5047 | IDENTITY_PLAN.md A4 | open | references: 6, 3, 4 more, 1 more, 1 more; 1 |
| Rows of `wip/unplaced-captures`, accepted by the user (2026-12-26). The same fault under a new name: Expensify 324 `c1`, `map3`, 7080096045807 `map3`, 8460 `map`, 4409 `closure_1_2`, 6987 `closure_4`, Discord 7259 `map3`. Wrong before, undeclared or unknown now: Expensify 2143, 2394. Mostly unknown before, named but wrong now: Expensify 2471 `closure_3$2`, 930, Discord 849. Flagged but reads right: Expensify 248 `set2` | IDENTITY_PLAN.md A4 | open | 12 new rows, 4 raised |
| A store `debug = globalThis.debug` is dropped as redundant where a local of that name shadows the global, and its reader then reads the local. Seen with script-level variables only | none yet | open, minor | not counted; the first version of the fixture `shared_ending`, without its function wrapper, showed it |
| An object rest inside a larger expression gains the keys it leaves out (`Object.assign({}, props, { ref: 0, __proto__: null })`) | [OUTPUT_DEFECTS_PLAN.md](04_transforms/OUTPUT_DEFECTS_PLAN.md) §12 | open; likely fix: don't inline the call | lines: CoachRX 233 80, Expensify 42, Discord 40 |
| A function stored in one slot reads another slot of the same name, so it calls itself (lodash `join`, `isFinite`, `random`; `defineProperty`) | OUTPUT_DEFECTS_PLAN.md §11 | open, slot naming | CoachRX 233 3, Expensify 4 |
| A call printed below a read it may change (`x = f(); n = o.count` with `x` used once prints `n = o.count` first) | INLINED_HELPERS_PLAN.md B4b | open, tried and taken back | Equinox 1,460 places, CoachRX 233 426; every sampled one harmless (`react_native.View`, `Fragment.jsx`) |
| A `let` read as `x()` or `x.y` that nothing ever sets (`never.mjs`; the loader names are fixed) | docs/GATES.md | open, counted in the gate | CoachRX 233 44, Equinox 9, CoachRX 230 9 |
| Calls and stores printed in another order than the app's (`recompile_check.py --order`) | docs/GATES.md | open, counted in the gate; 64 of CoachRX 233's are reanimated's worklet setup | CoachRX 233 109, Equinox 119, CoachRX 230 57 |
| An object rest's pattern reads the omitted keys once more than the bytecode (seen only through a getter or proxy) | OUTPUT_DEFECTS_PLAN.md §12 | open, minor | patterns: CoachRX 233 208, Expensify 112, Discord 905 |
| Consts written | OUTPUT_DEFECTS_PLAN.md; IDENTITY_PLAN.md A4 exit | open | table above |
| `nested_destr` on v59, v60, v62, v71 | LATER_FIXES_PLAN.md "No plan needed here" | skipped unless those versions matter | 4 known round-trip rows |

### Closure model and naming (one branch at a time)

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| Parameter names given up in a clash with a capture, local or slot | A4c ([IDENTITY_PLAN.md](03_analysis/closure_model/IDENTITY_PLAN.md)); BINDING_MODEL.md §9 "Follow-up" | open, waits for A4c | at `338cdca`: Equinox 55, CoachRX 233 50, CoachRX 230 37, Expensify at most 123, Discord at most 128 |
| A captured parameter's slot named after a member read off it (`const channelId = arg1; channelId.channelId`) | BINDING_MODEL.md §9 | open | copies at `7f8c120`: Equinox 155, CoachRX 233 192, CoachRX 230 147, Expensify 265, Discord 639 |
| A captured variable compared with its own default folds to the default (`"" !== name` prints `"" !== ""`) | none yet | open, not investigated | Discord 7760; not counted |
| B3a level two: factories over level-2 slots (`inlined_self_node`, `inlined_mutual_pair`) | INLINED_HELPERS_PLAN.md B3a | parked | level-2 reads unknown: CoachRX 12, Expensify 15, as of 2026-12-22 |
| B4 placement and order | INLINED_HELPERS_PLAN.md | done but for a call below a read it may change | – |
| Reads with no known variable, four causes left | INLINED_HELPERS_PLAN.md B3 | open | Expensify 248, 6959, 7875, Discord 1947 |
| Levels one off in an async function with no environment of its own (`spanId.debug` for the logger) | INLINED_HELPERS_PLAN.md B3 | open, with A4b–A4e | CoachRX 233 1563; not counted |
| `closure_N` slot/slot pairs merged at render; renaming the slot side leaks into copies that take slot names by spelling | BINDING_MODEL.md §7, §8 | open | Equinox 1, CoachRX 6, Expensify 15, Discord 19 (§6) |
| Class method bodies still drop same-spelled stores (no visitor reaches them) | BINDING_MODEL.md §7 | open | Equinox 51 pairs, most of CoachRX's 82 |
| Discord's style attributes `transform`, `transformOrigin`, `fontVariant`, `aspectRatio` share one name | BINDING_MODEL.md §7 | open, cause unknown | 4 attributes |
| B2 refuses guarded copies such as `callbackWrapper` | INLINED_HELPERS_PLAN.md B2 | open | 0 of 18 and 0 of 21 copies, as of `c201cdc` |
| `fn39459_of` … `fn39462_of` referenced and never declared | INLINED_HELPERS_PLAN.md B3a | open | CoachRX, 8 references |
| d3-interpolate `hue`: `let diff1` declared in both branches | INLINED_HELPERS_PLAN.md B2 | open | CoachRX, 1 name |
| Sibling blocks at a function's top level share one namespace | INLINED_HELPERS_PLAN.md B3a | parked, `wip/flat-block-names` (`26f8a16`) | needs re-measuring |
| `separate_copy_names` (one creator holding several live copies) | [IDENTITY_PLAN.md](03_analysis/closure_model/IDENTITY_PLAN.md) A3 5b | open | – |
| Unplaced captures after W6: `closure_unknown_N` (environments in a parent's slots 0 and 1), and Equinox's generator wrappers whose creator is lifted away | IDENTITY_PLAN.md A3 5c | open | reads of `closure_unknown_N` at `03b6c9b`: Expensify 28, Discord 5, the other three none |
| A3 exit: the identity guard at 0 at every checkpoint from W6 on | IDENTITY_PLAN.md A3 | open, gated on the two rows above | – |
| Accesses the scope graph doesn't place | IDENTITY_PLAN.md A2c3 | open | Expensify 559, Discord 429, as of 2026-10-30 |
| A4: names at codegen (A4a–A4e), with A2d's shared-parent install (moved to A4d) | IDENTITY_PLAN.md A4 | A4a measured; A4b–A4e to be decided | IDENTITY_PLAN.md A4 |
| C10: late renamers by text; `closure_N$K` refused by the declaration pass | [PLAN.md](03_analysis/closure_model/PLAN.md) C10; IDENTITY_PLAN.md 5a | open | as of 2026-12-21 |
| SC2b: self-creating families read on several scopes, a helper rebuilt by value | [SELF_CREATING_SHARED_PLAN.md](03_analysis/closure_model/SELF_CREATING_SHARED_PLAN.md) SC2b | research | – |
| SC1: the parent for plain recursion through a helper | SELF_CREATING_SHARED_PLAN.md SC1 | blocked: every case also reads level 1 | as of 2026-12-19 |

### Generators and structuring

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| v96: `.return()` on a generator whose `finally` yields runs none of it (the sides are not read; v98 and v99 read them) | GENERATOR_LIFT_PLAN.md G3 | open | sample `gen_finally_suspends` |
| A global saved under its own name (`const cap = globalThis.cap`) is dropped as an alias of the global, though the code writes the global before reading the name back | none yet | open | seen in a sample, not counted |
| Machines `feat/s3` already lifted with lost blocks (a reading that isn't whole). No machine that was raw lifts that way now, but these still do | GENERATOR_LIFT_PLAN.md G3 | open | machines / lost blocks: Discord 21 / 24, CoachRX 233 2 / 2 (F41747, F42179), Expensify 2 / 2 (F98851, F107728), Equinox and CoachRX 230 none |
| `decompile --function` doesn't see the whole bundle, so not who awaits a machine: one that is only lifted because it is awaited (CoachRX 233 F46701) stays raw in that mode | GENERATOR_LIFT_PLAN.md G3 | open, minor | – |
| A closure inlined in a loop prints its slots declared above the loop, so every round shares one | GENERATOR_LIFT_PLAN.md G3 | open, older than the lift work | seen in a hand-written snippet on v98 and v99, not counted |
| Short-circuit shapes left from G3d (`(a && b \|\| c) && d`, the same in a loop) | GENERATOR_LIFT_PLAN.md G3 open 3 | open, needs snippets | – |
| Lost blocks | GENERATOR_LIFT_PLAN.md G3 open 4 | ratchet, a trend | table above |
| A `finally` whose ways out leave through a labelled block around the `try` prints as a catch with copies and a flag (CoachRX 233 1805, `fetch` in react-query) | GENERATOR_LIFT_PLAN.md G3 | open, minor | 1 on CoachRX 233 |
| A raw `for...of` over an array tests the iterator for `undefined` | LATER_FIXES_PLAN.md L5 | open | pinned in `machinery/raw_machines.js` |

### Speed (was paused for the name ranks; may resume)

| Item | Where | Latest numbers |
|---|---|---|
| W1 closure context | `--log timing=debug` | Discord ~30 s |
| W16b and W16 post-IPA | the same | Discord W16b ~48 s, as of `f7a701d` |
| Per-function work: F18, structure recovery, SSA inside IR generation | the same | – |
| Module codegen builds the import map once per module; W17's `with_shared_imports` could cover it | `pipeline/context/codegen.rs` | CPU time only |

### Read and write path

Unchanged; each plan's own status line holds its state (see [README.md](README.md) § The lineage).

| Item | Plan doc | State |
|---|---|---|
| String packing P3, P4 | [06_write/string_packing/PLAN.md](06_write/string_packing/PLAN.md) | open |
| Relocation P3 | [06_write/relocation/PLAN.md](06_write/relocation/PLAN.md) | waits on a named trigger |
| Unmodeled regions P1b, P4, P6 | [01_read/unmodeled_regions/PLAN.md](01_read/unmodeled_regions/PLAN.md) | open; P1b waits on the closure model |

## Done, most recent first

One line each, with the merge on `feat/s3`. Details are in the plan doc named.

**2026-12-26**

- **Globals** (`wip/known-globals`): the bad-variable check no longer lists a global the bytecode reads
  (`window`; 1,074 rows). A slot no longer takes the name of a global read in its view: TypeScript's
  `__awaiter` had `P` named `Promise`, and its fallback `P = Promise` was dropped (117 modules). Sample
  `awaiter_global`.
- **Modules of one name** (`wip/one-import-name`): every variable holding a module took the module's name, so
  Expensify's 228 icons were one `AssetRegistry`. The first keeps the name, the others are numbered. A slot
  no longer takes the name of a module variable that holds something else, and a hoisted load keeps the
  identity of the variable it reuses (`react_native4`, declared nowhere). An import and its interop wrapper
  now have a name each (`invariant`, `invariant2`). Sample `shared_module_names`.
- **Samples for large-app regressions** (`wip/regression-samples`): `module_maps` (Expensify 4819),
  `module_maps_set_again` and `module_maps_set_by_init` (the shape of Discord 7386). The last two showed
  a fault still in the output: numbered to avoid a name of Metro's, a module's captured variable took
  the name of another value the module's body holds. Fixed; CoachRX 233 and Equinox unchanged.
- **Ratchet rows by variable** (`wip/rows-by-variable`, docs/GATES.md): one list per bundle keyed by the
  slot, parameter or register the bytecode reads, in place of the undeclared and wrong-variable
  lists keyed by name. Replayed on `wip/unplaced-captures`: its 16 new or raised rows are 6 (Expensify 2143, 2471, 248,
  6987, 930, Discord 849), and `e8c0fa1`'s real breaks (Discord 7386, Expensify 1258) still fail.
  The undeclared check resolves names in a function that calls `eval()` now, so it no longer
  lists declared variables there (Expensify 324 and 7080096045807 were such): undeclared pairs 1,637 -> 1,455.
- **Unplaced captures** (`wip/unplaced-captures`): a function shared by several creators is followed through
  every scope they are made in, a function made at several sites under it is placed with it, and copies
  are named per level. `closure_unknown_N` reads: CoachRX 233 232 -> 0, Expensify 1,503 -> 28, Discord
  265 -> 5. Undeclared pairs 1,757 -> 1,637 on the five bundles. Fixtures `inlined_upper_scopes`,
  `inlined_hoisted_temporary`, `inlined_repeated_callback`, `inlined_async_parks_scope`. 16 rows accepted.

**2026-12-25**

- **Code after a `try` printed inside it** (`wip/v96-finally`, found from two v96 rows, true of every version):
  where the `catch` rethrows or returns, a throw after the `try` ran the `catch`, and a `finally` twice. Plain
  functions fold a `finally` too. An error caught into a variable was lost after the handler (`throw undefined`:
  77 on Equinox, 63 on CoachRX 230; the 5 left there follow a call to a function that always throws). An async or
  generator method named by a reserved word keeps its key.
- **A `finally` that throws or suspends** (`wip/swallowed-error`): the last three raw generators, on
  Discord and Expensify each, lift, so no bundle has one left. Its `.return` side is read as a machine of its
  own. CoachRX 233's `streamedQuery` reads as its source.
- **The error lost in a nested `finally`** (`wip/swallowed-error`, `139a244`): an `await` in a `finally`
  inside another wrote "no error" over the flag the catch had set, so a rejection ended normally
  (v98, v99). 42 lines change, on CoachRX 233 and Discord.
- **Two variables of one name** (`wip/module-branch-values`, `wip/own-name-clash`, `60a6afb`), found by
  reading the recompile check's rows. A function's own temporary spelled like a slot it owns, or
  like a variable a function created in it reads, takes a name of its own (`closure/apart.rs`,
  `split_local_from_nested_capture`). A module variable set in blocks, string constants per branch and
  an error read after its handler keep their values; a builtin saved under its own name (lodash's
  `parseInt`) is the builtin. Wrong-variable references 16,480 -> 11,736 on the five bundles, two
  modules parse again, `capture_vs_local` passes. The user accepted 25 rows, most of them the same
  references under another kind.
- **Lost values** (`wip/recompile-finds`, `36efa29`), found by the recompile check on the large
  bundles: a fallback after a destructured read (`({ busy: tmp } = state); if (busy) tmp = busy;`)
  was folded away, and a slot's `undefined` initialiser cleared the prop it is named after
  (`isSending`, `contentContainerStyle`). 17 wrong-variable rows gone, none new. The recompile check
  is in the gate (`scripts/build/recompile_losses.sh`), under a minute per bundle.
- **Boolean values** (`wip/boolean-values`, `a94122d`): `!!x`, `x || null`, `x || false` and `x && true`
  printed `x` where the value is used, not only in conditions. No row changed for the worse on
  any bundle; 6 wrong-variable rows gone.
- **Writes, calls and exports the output lost** (`wip/lost-exports`, `479f8da`), found with the
  recompile check and the packages CoachRX uses: a write to an enclosing function's variable dropped
  as a temporary (React's module state), `f({})` for an object a branch replaces, numeric keys
  overwriting a named property, calls dropped with an empty `if` or an equal ternary, private names,
  `this` and `apply` receivers, `"@@iterator"` keys. Undeclared pairs 2,014 -> 1,764. The user
  accepted 29 new and 299 raised rows: restored writes whose names two variables already shared.
- **Code the output lost, calls and text** (`wip/dropped-objects`, `wip/call-and-text`): nested object
  literals, closures numbered 65,536 and up, async functions that never await, exports sharing a
  function's name, an extra argument in calls through a computed key, re-indented template text.
  Undeclared pairs 2,531 -> 2,014 on the five bundles, wrong-variable rows down 110.
- **Recompile check** (`wip/recompile-check`): `scripts/measure/recompile_check.py`, and `disasm --literals`.
- **Two silent errors found against npm source** (`54e3752`): a method call on a second parameter
  no longer prints as `require("…")`, and `Foo.prototype = { … }` keeps its plain values when it
  becomes a class. No row changed on any bundle.
- **Object rest and the wrong-variable check:** measured on all five bundles, the gap hides
  nothing; no change made.
- **Labelled blocks** (`wip/labelled-blocks`): a jump copying can't print is `break label` out of
  `label: { … }` (fixture `labelled_blocks`). Lost blocks 12,161 -> 1,206 on the five bundles, undeclared
  19,776 -> 11,323, wrong variables 16,808 -> 16,446. With it: a slot set in a nested block and read by a
  later closure is declared above the block; `(a && b) ?? c` keeps its parentheses; a spread whose end is
  read stays a call; a `finally` copied onto several flagged ways out folds; `({}.default) = x` is gone.

**2026-12-24**

- **Conditions that lost their second half** (`wip/lost-conditions`): an ending held to print after an
  outer `if` is copied to a jump from a nested condition (`isNaN(rate)` in Sentry's
  `isValidSampleRate`; fixture `shared_ending`). Lost blocks 13,953 -> 12,161 on the five bundles;
  eight raised counts of listed names accepted by the user.
- **Raw generator machines** (`wip/discord-raw-machines`, GENERATOR_LIFT_PLAN.md G3): 35 to 6 on the five
  bundles; the six are async generators whose `finally` suspends. A lift that loses a path is refused
  unless `feat/s3` already made it. React's strict-mode warnings (Expensify 122) print again. Wrong
  variables 17,443 -> 16,808, undeclared 14,838 -> 14,789; eight rows accepted by the user.
- **Builtin calls taken for the bundle's own** (`wip/builtin-calls`): `Object.defineProperty(...)`,
  `text.split(...)`, `parseInt(...)` no longer link to the one bundle function of that name, nor
  name its parameters. Linked calls 37,302 -> 16,543 on CoachRX 233, 46,612 -> 44,843 on Equinox.
  A string that starts with a digit names no parameter (`_6` is `version` now).
- **Good parameter names step 4 dropped** (`wip/param-names`, BINDING_MODEL.md §9 "Follow-up"): 17%
  of ~8,100 were good. 454 parameters print a name again, 49 of 50 read good. The ~1,200 left, by
  estimate, have nothing that tells them from the wrong ones. Builtins' documented signatures name
  1,522 more, and 2,916 `item`s are `key`.
- **Small fixes** (`wip/small-fixes`): a `delete` result that is read is kept (lodash's
  `hashDelete`); modules registered without a dependency list are found; DOT labels escape
  backslashes; `--cache-dir` / `HERMES_DECOMP_CACHE_DIR`; unread copies of standard builtins
  dropped (18,244 / 9,192 / 5,523 / 32,125 / 25,577 on Equinox, CoachRX 233 and 230, Expensify,
  Discord). No new or raised ratchet row; five-bundle run `runs/1a8120461fea`.
- **Name ranks for parameters** (`wip/name-ranks`, BINDING_MODEL.md step 4): one order of
  evidence, one name per variable, no loop placeholders. Wrong-variable rows 463 -> 353, 952 ->
  891, 281 -> 211, 938 -> 750, 1,238 -> 1,109 (Equinox, CoachRX 233 and 230, Expensify, Discord).
  Merged with 18 rows accepted by the user, listed in §9; 30-40% fewer parameters are named.
- **Wrong-variable check** (`wip/binding-check`): every printed reference resolved by JavaScript
  scoping and compared by identity with its declaration; a ratchet per bundle beside the
  undeclared names. Output unchanged. docs/GATES.md.
- **Array defaults, object rests, receivers after an `await`** (`713420d`): `lang_destructuring`
  and `lang_async_iteration` off KNOWN; Discord undeclared 5,430 → 5,412, Expensify 10,818 →
  10,812. OUTPUT_DEFECTS_PLAN.md §12.
- **Function expressions hiding a variable** (`8522dae`): 126 that called themselves or lost a
  write (Expensify's Checkbox `onPress`) print without their name. OUTPUT_DEFECTS_PLAN.md §11.
- **B2 double effects** (`a9572db`): a replaced copy's effects go with the call; a wrong call to
  `addEventListener` gone. PARENT_CYCLES_PLAN.md §8.1.
- **Classes and object literals** (`c93a032`): static privates, `super` in literals, inlined `new`
  with folded arguments. OUTPUT_DEFECTS_PLAN.md §10.
- **Parent cycles, B2 named calls, retry naming** (`89eb505`): undeclared CoachRX 233 1,326 →
  1,303, Expensify 10,848 → 10,818, Discord 5,462 → 5,431. PARENT_CYCLES_PLAN.md §8.
- **BINDING_MODEL step 3** (`7fc1f52`): shared-body copies named per creator stamp; CoachRX 233
  1,477 → 1,326, Expensify 11,100 → 10,848, Discord 5,726 → 5,462. BINDING_MODEL.md §8.

**2026-12-23**

- **BINDING_MODEL step 2** (`900055d`): a same-spelled store between two identities is kept unless
  the merge provably reads the same. BINDING_MODEL.md §7.
- **BINDING_MODEL step 1** (`93dedbe`): census of dropped `x = x` stores. BINDING_MODEL.md §6.
- **BINDING_MODEL option (c) adopted** (`0751829`).
- **Gate tooling** (`6597808`): per-name undeclared check, snapshots and compare, sample modules.
  docs/GATES.md.

**Speed, 2026-12-23 and 24, output byte-identical:** Discord ~58 → ~6 min.

- `d875afe` W16g, W11c, SC2c (58 → 16 min); `6823030` W16i (150 → 5 s); `7aff6d4` rename slots,
  make factories (103 → 6 s); `c069629` W5, W6 (86 → 1.5 s); `c77bdcc` sanitize slot names
  (39 → 2 s); `d2a81de` IR generation (99 → 11 s); `f7a701d` W17 (115 → 10 s); `f35e2eb`
  codegen in parallel; `dd4cb7e` W16e JSX. Per-pass timers: `d4e8312`.

**Earlier**

- **Guarded copy** (merged at `f653baf`): `dispatchOrResetSocket` called at 186 of 186 copies.
  [done/GUARDED_COPY_PLAN.md](03_analysis/closure_model/done/GUARDED_COPY_PLAN.md).
- **`item10010`** (merged at `41dd734`): a shared body reads the creator's parameter that filled
  its slot.
- **Plan B:** B0, B1a–B1c, B3a steps 1–2 (2026-12-21/22); B2, originals called (`0a6f095`).
- **IDENTITY_PLAN A3:** steps 1–3, 4.0–4d, 5a, 5a2, 5b (2026-11-03 to 2026-12-24); 5c rounds one
  and two (2026-12-21).
- **SELF_CREATING_SHARED_PLAN:** SC0, SC2a, SC2c, SC3.
- **LATER_FIXES_PLAN:** item 1, L1–L4, L5's `gen_delegate` and `gen_try_catch_finally`.
- **GENERATOR_LIFT_PLAN:** G0, G1, G2, G3a, G3b (but the row above), G3c, G3d (most of it).

## Closed plans

Each says at its top where its open items went. Closure-model plans that are finished live in
[03_analysis/closure_model/done/](03_analysis/closure_model/done/); the index is
[closure_model/README.md](03_analysis/closure_model/README.md).
