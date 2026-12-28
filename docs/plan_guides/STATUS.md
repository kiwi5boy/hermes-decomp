# Status: what is open, and where its numbers come from

One page for every open item across the plan docs. Plan docs hold the design and the history;
this file holds the state, and the latest number with the commit it was measured on. When an
item changes state or gets a new number, update its row here, not the plan doc. A finished item
leaves its table and becomes one line under Done, at the bottom.

Last updated 2026-12-27, with the speed work (`mimalloc` included), `wip/small-undeclared`, `wip/small-undeclared-2`, `wip/patterns-in-place` and `wip/early-closure-reads` merged into `feat/s3`.

## In flight

| Branch | What | Left before merge |
|---|---|---|
| `wip/repeated-names` | A global read where the module declares its name (`requestAnimationFrame`, `self`), closures made in a loop, the last `for-in` loops | gate |

## Order of work

Closure naming is one subsystem, so its branches run one after another. Generators, output
defects and tooling may run beside them. Agreed 2026-12-26: checks and small samples come before
more naming work, since most time went to regressions found late on the large apps.

1. **A4d, declarations by identity** (decided 2026-12-27, measured in IDENTITY_PLAN.md A4). Most of its rows come from a
   read given the wrong scope, so scopes go first. i to iv and most of v are merged; the rest of v is in the rows below.
2. **A4b, A4c and A4e** after it, on a new measurement.
3. **Package check, what is left:** the `lost` rows whose text is elsewhere in the module, on CoachRX 230,
   Expensify and Discord. CoachRX 233 and Equinox are read. Known harmless: property reads with no
   use, a `require`'s second argument (the package path), `__assign`.

## Gate state

- **Last full gate:** `wip/early-closure-reads` (`977aec2`), with `--bundles`: clean, no row moved.
- **Snapshot:** `feat-s3.latest` in `C:/src/hd-snapshots` names it; taken after each merge that changes output.
- **Run time:** Discord about 65 s, CoachRX 233 about 13 s, a full gate about 10 min. Per pass: `--log timing=debug` (docs/USAGE.md).
- **Limits** are `scripts/build/output_baseline.tsv` and the lists `scripts/build/bad_variables/*.tsv`.

| Bundle | Consts written | Lost blocks | Unrecovered for-in | Bad-variable rows (references) | Never set, throws | Out of order |
|---|---|---|---|---|---|---|
| Equinox 11.48.0 | 1 | 0 | 1 | 11 (31) | 0 | 85 |
| CoachRX 2.1.233 | 0 | 3 | 0 | 9 (34) | 5 | 32 |
| CoachRX 2.1.230 | 0 | 0 | 1 | 15 (36) | 0 | 28 |
| Expensify 9.5.14-3 | 0 | 3 | 1 | 22 (60) | 4 | 131 |
| Discord 350.8 | 0 | 6 | 4 | 30 (201) | 3 | 220 |

Unparsable modules, raw generator machines and variables used before their declaration are 0 on all
five. The first three number columns are limits. The bad-variable rows are the lists,
87 in all.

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

## Open items

States: **open** (planned, nobody on it), **parked** (tried, with the reason recorded),
**research** (needs a design before code), **blocked**.

### Wrong output

This code parses and does something else, or may.

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| Names that print as another variable, or that nothing declares. Some rows were accepted by the user on 2026-12-24, 25 and 26; those still listed include Expensify 2143 and 2471 | the lists; docs/GATES.md | open; A4 should lower it | table above |
| A `let` read as `x()` or `x.y` that nothing sets. Most of those traced read a slot one scope off (CoachRX 233 177, 1348, 1435, 1563: a logger printed as `spanId.debug`); 2366 meets its own name in its own function | INLINED_HELPERS_PLAN.md B3; IDENTITY_PLAN.md A4 | open, with A4b–A4e | table above |
| Calls and stores in another order than the app's. Equinox's are mostly interop calls at the head of a module, printed below the imports | docs/GATES.md | open | table above |
| An object rest's pattern reads the omitted keys once more (seen only through a getter or proxy) | OUTPUT_DEFECTS_PLAN.md §12 | open, minor | patterns: CoachRX 233 208, Expensify 112, Discord 905 |
| A captured `var` that a closure reads before it is set (`note(); width = box.width; note();`) prints as `const width` at the store, so the first call throws | none yet | open, minor | v96, seen in a snippet; 0 in the five apps (`early_calls.mjs`) |
| `nested_destr` on v59, v60, v62, v71 | LATER_FIXES_PLAN.md | skipped unless those versions matter | 4 known round-trip rows |

### Closure model and naming (one branch at a time)

Plan docs are in [03_analysis/closure_model/](03_analysis/closure_model/README.md).

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| A4b–A4e: names chosen at codegen, with A2d's shared-parent install (A4d) | IDENTITY_PLAN.md A4 | on hold, to be decided | IDENTITY_PLAN.md A4 |
| Parameter names given up in a clash with a capture, local or slot | IDENTITY_PLAN.md A4c; BINDING_MODEL.md §9 | open, waits for A4c | at `338cdca`: Equinox 55, CoachRX 233 50, CoachRX 230 37, Expensify at most 123, Discord at most 128 |
| A captured parameter's slot named after a member read off it (`channelId.channelId`) | BINDING_MODEL.md §9 | open | at `7f8c120`: Equinox 155, CoachRX 233 192, CoachRX 230 147, Expensify 265, Discord 639 |
| Captures with no known variable, and `closure_unknown_N` | INLINED_HELPERS_PLAN.md B3; IDENTITY_PLAN.md A3 5c | open, four causes left | Expensify 248, 6959, 7875, Discord 1947; `closure_unknown_N` printed: Expensify 19, Discord 3 |
| A3 exit: the identity guard at 0 at every checkpoint from W6 on | IDENTITY_PLAN.md A3 | open, waits on the row above and the next | – |
| `separate_copy_names` (one creator holding several live copies) | IDENTITY_PLAN.md A3 5b | open | – |
| Accesses the scope graph doesn't place | IDENTITY_PLAN.md A2c3 | open | Expensify 559, Discord 429, as of 2026-10-30 |
| `closure_N` slot pairs merged at render | BINDING_MODEL.md §7, §8 | open | Equinox 1, CoachRX 6, Expensify 15, Discord 19 (§6) |
| Class method bodies still drop same-spelled stores | BINDING_MODEL.md §7 | open | Equinox 51 pairs, most of CoachRX's 82 |
| Discord's style attributes `transform`, `transformOrigin`, `fontVariant`, `aspectRatio` share one name | BINDING_MODEL.md §7 | open, cause unknown | 4 attributes |
| B2 refuses guarded copies such as `callbackWrapper` | INLINED_HELPERS_PLAN.md B2 | open | 0 of 18 and 0 of 21 copies, as of `c201cdc` |
| d3-interpolate `hue`: `let diff1` declared in both branches | INLINED_HELPERS_PLAN.md B2 | open | CoachRX, 1 name; not measured again |
| B3a level two: factories over level-2 slots (`inlined_self_node`, `inlined_mutual_pair`) | INLINED_HELPERS_PLAN.md B3a | parked: no unplaced read in the five apps has their shape | – |
| Sibling blocks at a function's top level share one namespace | INLINED_HELPERS_PLAN.md B3a | parked, `wip/flat-block-names` (`26f8a16`) | needs measuring again |
| C10: late renamers by text; `closure_N$K` refused by the declaration pass | [PLAN.md](03_analysis/closure_model/PLAN.md) C10 | open | as of 2026-12-21 |
| SC2b: self-creating families read on several scopes | [SELF_CREATING_SHARED_PLAN.md](03_analysis/closure_model/SELF_CREATING_SHARED_PLAN.md) SC2b | research | – |
| SC1: the parent for plain recursion through a helper | SELF_CREATING_SHARED_PLAN.md SC1 | blocked: every case also reads level 1 | as of 2026-12-19 |

### Generators and structuring

The plan is [GENERATOR_LIFT_PLAN.md](04_transforms/GENERATOR_LIFT_PLAN.md) G3 unless named.

| Item | State | Latest numbers |
|---|---|---|
| Lost blocks that labelled blocks don't reach (G3 open 4) | parked | one jump in zlib's `inflate_fast`, Expensify F60260; the other 11 counted print right or cannot run |
| Two scopes of one function share a printed name, and the one built in a loop is declared above it, so every round shares it | open, minor | 1 place: Expensify 248 (React DevTools' console override), by `loop_captures.mjs` |
| Short-circuit shapes left from G3d (`(a && b \|\| c) && d`) (G3 open 3) | open, needs snippets | – |
| A `finally` left through a labelled block around the `try` prints as a catch with copies and a flag | open, minor | CoachRX 233 1805 |
| `decompile --function` doesn't see who awaits a machine, so one lifted for that stays raw | open, minor | CoachRX 233 F46701 |
| A raw `for...of` over an array tests the iterator for `undefined` (LATER_FIXES_PLAN.md L5) | open | pinned in `machinery/raw_machines.js` |

### Speed

May resume, though queueing for the large-bundle lock costs more than any remaining pass.

| Item | Latest numbers (`--log timing=debug`) |
|---|---|
| W1 closure context | Discord about 30 s |
| W16b and W16 post-IPA | Discord W16b about 48 s, as of `f7a701d` |
| Per-function work: F18, structure recovery, SSA inside IR generation | – |
| The import map is built once per module; W17's `with_shared_imports` could cover it | CPU time only |

### Read and write path

Each plan's own status line holds its state (see [README.md](README.md) § The lineage).

| Item | Plan doc | State |
|---|---|---|
| String packing P3, P4 | [06_write/string_packing/PLAN.md](06_write/string_packing/PLAN.md) | open |
| Relocation P3 | [06_write/relocation/PLAN.md](06_write/relocation/PLAN.md) | waits on a named trigger |
| Unmodeled regions P1b, P4, P6 | [01_read/unmodeled_regions/PLAN.md](01_read/unmodeled_regions/PLAN.md) | open; P1b waits on the closure model |

## Closed plans

Each says at its top where its open items went. Finished closure-model plans are in
[03_analysis/closure_model/done/](03_analysis/closure_model/done/).

## Done, most recent first

One line each. Details are in the merge on `feat/s3` and the plan doc named.

- **Helpers called above their definition** (`wip/early-closure-reads`): a value that calls a closure is folded into an
  object only if the object can move down to it (Discord 17334, 7 names). `early_calls.mjs` checks for more in the gate.
**2026-12-27**

- **Patterns declared in place** (`wip/patterns-in-place`): `let a; let b; ({ a, b } = x)` prints as
  `const { a, b } = x`, 4,600 of 6,100 on CoachRX 233 and 17,000 fewer lines. About 760 of the rest sit in a block
  inside the one that declares their names; they stay, as a loop's rounds may share the variable.
- **Small fixes, second batch** (`wip/small-undeclared-2`): calls hermesc inlined are put back when the copy holds
  another copy or writes a shared variable (TanStack's `createRetryer`, Onyx's `resolveIsReadyPromise`); a load of the
  app's own global into a local of its name prints; a copy of a shared body moves its own captured variable; a private
  key loaded in two arms; a parameter named for a quoted key; a getter that does more than return; a key read inside a
  destructuring target. 112 → 87 rows, 429 → 362 references.
- **Small fixes** (`wip/small-undeclared`): two slots of one owner never take one name (d3-zoom's two timers); an
  inlined call's slot used between uses of another of its name takes its own (d3-scale divided by a function); a
  temporary moves aside for a block's slot the body never mentions (reselect's `lastResult`, React's stack-frame
  `prefix`); `o.message || ""` read several times stays in its variable; throwing arms become guard clauses in a
  function nested past 200 levels, so Discord 17450 compiles. 131 → 112 rows, 528 → 429 references. The functions
  that called themselves through a second slot of their name (lodash's `join`) are 0 on CoachRX 233 and Expensify.
- **An outer variable stored in one branch only** (`wip/conditional-stores`) stays apart from the local it is spelled
  like: d3-timer's list head was overwritten by every timer, an `else` lost. 134 → 131 rows, 559 → 528 references.
- **Two more factories for functions that create themselves** (`wip/self-creating`): a slot only filled in where it is
  empty (lodash's `merge`), and a function made ahead of its slots, one of them itself (`createHybrid`). And a store
  that reads its own object is not folded into it (React's `context.Provider = context`, `hook.memoizedState = ref`).
  166 → 134 rows, 733 → 559 references.
- **One name per slot over its shared bodies** (`wip/shared-slot-names`): a slot its creator never names had one name per
  body (Expensify 2471, 508 → 7 references). And a local stored into its slot stays apart where the slot is read
  beside it (`href !== href`; `rest = [f, rest]` held itself). 173 → 166 rows, 1,268 → 733 references.
- **Host globals** (`wip/host-globals`): `globalThis.X` prints so unless every engine has X, and a `typeof` leaves no
  bare read above it, so neither throws where the app gets `undefined`.
- **Captures from an enclosing block** (`wip/captured-in-blocks`): a local spelled like one was undeclared and wrote to
  it (Expensify 122, react-dom's `currentHook`). With the globals, 211 → 173 rows, 2,190 → 1,268 references.
- **`mimalloc`** in Windows builds (`wip/speed-allocator`): CoachRX 233 18.0 s to 12.6 s, Discord 109 s to 65 s, no
  more memory.
- **Speed** (`wip/speed-serial-passes`), output unchanged: about twenty passes read the bodies one at a time on one
  core, now side by side; a shared function's creators asked the same questions over and over (Discord, 9.7 s to
  0.7 s). CoachRX 233 28.5 s to 18.1 s, Discord 188 s to about 117 s.
- **A4d-v, most of it** (`wip/a4d-writes`): names a pattern assigns, names of blocks and functions printed in one
  body, module names against exports and method results; reads and calls in order (B4b); an array
  element used twice; a class made twice; top-level `var`; unread temps. 553 → 211 rows, out of order 617 → 500.
- **Retry loops and skipped code** (`wip/retry-loops`): a loop that goes round only from a `catch`, a body two tests
  share, code after a `switch` that starts a loop. Lost blocks are counted in printed code only: 12 on all five apps.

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
