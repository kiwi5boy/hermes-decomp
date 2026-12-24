# Status: what is open, and where its numbers come from

One page for every open item across the plan docs. Plan docs hold the design and the history;
this file holds the state, and the latest number with the commit it was measured on. When an
item changes state or gets a new number, update its row here, not the plan doc.

Last updated 2026-12-24, `feat/s3` at `f7a701d`. Open work first; done work at the bottom.

## Order of work (decided 2026-12-23; step 4 moved first 2026-12-24)

Closure naming is one subsystem, so its items run one after another. Speed fixes that keep
output byte-identical may run beside them, but not while a naming branch needs the large-bundle
lock: queueing for the lock now costs more than any remaining pass (decided 2026-12-24).

1. **Done:** B2's double effects, the last speed branches (W16e JSX, codegen) and the class
   fixtures (all below). Further speed work (W1 closure context, ~30 s on Discord; W16 post-IPA)
   waits until step 4 is merged. In flight beside the naming work, each on its own branch:
   `wip/discord-raw-machines` and `wip/binding-check` (a gate for
   names that resolve to the wrong variable).
2. **[BINDING_MODEL.md](03_analysis/closure_model/BINDING_MODEL.md) §5 step 4:** ranks for
   parameter and local names (placeholders such as `item10010` stop spreading). First because
   it is bounded, and B3b names through identities on top of it, so B3b is built once.
   Acceptance: `mergeVoiceState` gets neither `item10010` nor `userId` unless the evidence
   supports it. **Merges only once `wip/binding-check` passes on it** (decided 2026-12-24).
3. **The rest of B3** ([INLINED_HELPERS_PLAN.md](03_analysis/closure_model/INLINED_HELPERS_PLAN.md)):
   B3c and the parked level-two factories (`inlined_mutual_pair`, `inlined_self_node`, the two
   env fixtures still on `KNOWN`), then B3b naming through identities, not a new naming pass.
   Exit: ts-pattern's matchers call one `chainable`.
4. **B4:** placement, evaluation order, TDZ.
5. **BINDING_MODEL.md §5 step 5:** A4a's shadow allocator, before deciding on A4b–A4e.

## Gate state at `f7a701d`

- Gate `RATCHET_JOBS=1 bash scripts/build/gates.sh --nextest --sample`: passed. Round trip 262
  pass, its one failure (`capture_vs_local`, v96) on the known list. Names: 0 new, 0 more,
  0 fewer, 0 gone on Equinox and CoachRX 233.
- Snapshot: `7fc1f5266c97` is the last complete one (BINDING_MODEL step 3). One for `f7a701d`
  (adds `parent-cycles2`) was being taken when this was written; see
  `C:/src/hd-snapshots/feat-s3.latest`.
- Ratchet ceilings (`scripts/build/output_baseline.tsv`), unchanged since `f653baf`:

| Bundle | Unparsable | Consts written | Raw machines | Lost blocks | Unrecovered for-in |
|---|---|---|---|---|---|
| Equinox 11.48.0 | 0 | 1 | 0 | 4,759 | 1 |
| CoachRX 2.1.233 | 0 | 1 | 2 | 1,812 | 0 |
| CoachRX 2.1.230 | 0 | 0 | 0 | 1,553 | 1 |
| Expensify 9.5.14-3 | 0 | 1 | 10 | 7,483 | 1 |
| Discord 350.8 | 0 | 0 | 23 | 5,462 | 4 |

- Undeclared references and copies called (B2), as of `parent-cycles2` (`c201cdc`), which the
  per-name lists in `scripts/build/undeclared/*.tsv` now hold:

| Bundle | Undeclared refs | (module, name) pairs | Copies called |
|---|---|---|---|
| Equinox | 1,453 | 361 | 0 of 0 |
| CoachRX 2.1.233 | 1,303 | 406 | 37 of 148 |
| CoachRX 2.1.230 | 988 | 294 | 0 of 0 |
| Expensify | 10,818 | 6,356 | 101 of 403 |
| Discord | 5,431 | 1,434 | 351 of 758 |

- Run time, Discord: about 58 min at `f653baf`, under 10 min at `f7a701d` (the speed fixes
  below). Per-pass times: `--log timing=debug` (docs/USAGE.md).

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
  and adds others is a trade; the per-name gate fails on it. Fix the trade or stop and report;
  don't `accept` it to get a merge through.
- **Tooling** ([docs/GATES.md](../GATES.md)): the per-name check runs in every ratchet
  (`scripts/build/undeclared_names.sh check|lower|accept|init`), and beside it the
  wrong-variable check (`scripts/build/wrong_variables.sh`, same commands): a printed name that
  resolves to another variable than the one the bytecode reads; `snapshot.sh` takes a
  `feat/s3` baseline once per batch of merges that change output; `compare_snapshot.sh` diffs a
  branch against it; `gates.sh --sample` checks the modules in `scripts/build/sample_modules.tsv`.
  Large runs go through `scripts/measure/large_lock.sh`. Speed fixes are checked byte for byte
  against the snapshot's `out.js`.

## Open items

States: **in progress** (on the named branch), **open** (planned, nobody on it), **parked**
(tried, with the reason recorded), **research** (needs a design before code).

### Closure model and naming (one subsystem: one branch at a time)

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| A store into an outer scope printed before the call it follows (Discord's Preact `Dialog`: `useMemo(…); currentHook = 1; useReducer(…)` prints the store first, so `useReducer` reads 7) | INLINED_HELPERS_PLAN.md B4b | open, predates B2's fix, which only made it visible (the store was dropped before) | seen once, F21771; not counted |
| Name ranks for parameters and locals: placeholders (`itemNNNNN`, `keyNNNNN`) and member-based guesses (`guildId`, `userId`) passed along as real names | BINDING_MODEL.md §5 step 4; S3.3 note in [done/S3_PARKED_ENV_PLAN.md](03_analysis/closure_model/done/S3_PARKED_ENV_PLAN.md) | open (after B3, B4) | across-only-read placeholders 1–3 a bundle (BINDING_MODEL.md §6) |
| `closure_N` slot/slot pairs merged at render; renaming the slot side leaks into copies that take slot names by spelling | BINDING_MODEL.md §7, §8 | open | codegen slot/slot pairs: Equinox 1, CoachRX 6, Expensify 15, Discord 19 (§6) |
| Class method bodies still drop same-spelled stores by spelling (built at IR generation, no visitor reaches them) | BINDING_MODEL.md §7 | open | all of Equinox's 51 codegen slot/local pairs, most of CoachRX's 82 |
| `separate_copy_names` (one creator holding several live copies) | [IDENTITY_PLAN.md](03_analysis/closure_model/IDENTITY_PLAN.md) A3 step 5b | open | – |
| SC2b: self-creating families read on several scopes (keep the old refusal), a helper rebuilt by value | [SELF_CREATING_SHARED_PLAN.md](03_analysis/closure_model/SELF_CREATING_SHARED_PLAN.md) SC2b | research | – |
| SC1: the parent for plain recursion through a helper | SELF_CREATING_SHARED_PLAN.md SC1 | blocked: every case also reads level 1 | as of 2026-12-19 |
| Unplaced captures after W6 | IDENTITY_PLAN.md A3 step 5c | open | as of 2026-12-21: Equinox 397 / CoachRX 129 / Expensify 242 |
| … `closure_unknown_N` (environments in a parent's slots 0 and 1) | IDENTITY_PLAN.md 5c; INLINED_HELPERS_PLAN.md B3 | open | CoachRX 114, as of 2026-12-21 |
| … Equinox's generator wrappers whose creator is lifted away | IDENTITY_PLAN.md 5c | open | Equinox 397, as of 2026-12-21 |
| A3 exit: the identity guard at 0 at every checkpoint from W6 on | IDENTITY_PLAN.md A3 exit | open | gated on the rows above |
| Accesses the scope graph doesn't place | IDENTITY_PLAN.md A2c3 | open | level model answers Expensify 559 / Discord 429 accesses, as of 2026-10-30 |
| The shared-parent install out of the tree | IDENTITY_PLAN.md A2d | open, moved to A4d | – |
| Names at codegen: A4a shadow allocator, A4b slots, A4c locals, A4d declarations, A4d2 I1/I2, A4d3 retire the spelling, A4e | IDENTITY_PLAN.md A4 | open (BINDING_MODEL.md step 5 starts A4a) | – |
| C10: late renamers by text; `closure_N$K` refused by the declaration pass | [PLAN.md](03_analysis/closure_model/PLAN.md) C10; IDENTITY_PLAN.md 5a | open | experiment numbers in IDENTITY_PLAN.md 5a, 2026-12-21 |
| Plan B, B3a level two: factories over level-2 slots (`inlined_self_node`, `inlined_mutual_pair`, on KNOWN) | INLINED_HELPERS_PLAN.md B3a | parked | 12 / 15 level-2 reads stay unknown in CoachRX / Expensify, as of 2026-12-22 |
| Plan B, B3b naming, B3c self-creating families, B4 placement and order | INLINED_HELPERS_PLAN.md B3b, B3c, B4 | open | – |
| B2 refuses guarded copies such as `callbackWrapper` | INLINED_HELPERS_PLAN.md B2 | open | 0 of 18 and 0 of 21 copies, as of `c201cdc` |
| Sibling blocks at a function's top level share one namespace | INLINED_HELPERS_PLAN.md B3a ("Level two, investigated") | parked, `wip/flat-block-names` (`26f8a16`) | as of 2026-12-22, needs re-measuring |
| `fn39459_of` … `fn39462_of` referenced and never declared | INLINED_HELPERS_PLAN.md B3a | open | 8 references in CoachRX |
| d3-interpolate `hue`: `let diff1` declared in both branches | INLINED_HELPERS_PLAN.md B2 | open | CoachRX 1 name |
| Discord's style attributes `transform`, `transformOrigin`, `fontVariant`, `aspectRatio` share one name (no `x = x` store joins them) | BINDING_MODEL.md §7 | open, cause unknown | Discord, 4 attributes |
| `capture_vs_local` (v96): a capture beside a local of one name | `scripts/build/roundtrip_known_failures.tsv`; IDENTITY_PLAN.md A4d2 | open, waits for A4 | the one known round-trip failure |

### Generators and structuring

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| Machines still raw: F147365 (`.return` side runs through a shared block); F155695 and F155437 (`for...of` in `try`/`finally`) | [LATER_FIXES_PLAN.md](04_transforms/LATER_FIXES_PLAN.md) L5 | open | raw ceilings 0 / 2 / 0 / 10 / 23 |
| The rest of G3b: a `finally` with a branch or a `yield`, CFG-lift refusals | [GENERATOR_LIFT_PLAN.md](04_transforms/GENERATOR_LIFT_PLAN.md) G3 open items 1 | open, re-count before planning | counts from 2026-11-01 |
| Short-circuit shapes left from G3d (`(a && b \|\| c) && d`, the same in a loop) | GENERATOR_LIFT_PLAN.md G3 open items 3 | open, needs snippets | – |
| Lost blocks (a trend) | GENERATOR_LIFT_PLAN.md G3 open items 4 | ratchet | ceilings above |
| A raw `for...of` over an array tests the iterator for `undefined` | LATER_FIXES_PLAN.md L5; `tests/fixtures/machinery/raw_machines.js` | open | pinned as is |

### Output defects outside the environment model

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| An object rest inside a larger expression still gains the keys it leaves out (`Object.assign({}, props, { ref: 0, __proto__: null })`) | [OUTPUT_DEFECTS_PLAN.md](04_transforms/OUTPUT_DEFECTS_PLAN.md) §12 | open, wrong output | lines: CoachRX 233 80, Expensify 42, Discord 40 |
| An object rest written as a pattern reads the omitted keys once more than the bytecode (seen only through a getter or proxy) | [OUTPUT_DEFECTS_PLAN.md](04_transforms/OUTPUT_DEFECTS_PLAN.md) §12 | open | patterns: CoachRX 233 208, Expensify 112, Discord 905 |
| A function stored in one slot reads another slot of the same name, so it calls itself (lodash `join`, `isFinite`, `random`; `defineProperty`) | OUTPUT_DEFECTS_PLAN.md §11 | open, slot naming (BINDING_MODEL.md) | CoachRX 233 3, Expensify 4; the 126 where only the expression's own name hid the variable are fixed (`wip/fn-expr-self-name`) |
| A property read moved past a later write of it: `o.walk = f; const walk = o.walk; o.walk = null` prints `const walk = { walk: null }.walk` | none yet; next to INLINED_HELPERS_PLAN.md B4b | open, not investigated | seen while writing the `fn_expr_self_name` fixture |
| Consts written | OUTPUT_DEFECTS_PLAN.md; IDENTITY_PLAN.md A4 exit | open | 1 / 1 / 0 / 1 / 0 |
| `nested_destr` on v59, v60, v62, v71 | LATER_FIXES_PLAN.md "No plan needed here" | skipped unless those versions matter | 4 rows not checked |

### Speed

| Item | Where | State | Latest numbers |
|---|---|---|---|
| W16e JSX | `pipeline/context/transforms_phase.rs` | in progress, `wip/speed-jsx` | ~50 s on Discord before |
| Codegen (render modules); module codegen also builds the import map once per module (W17's `with_shared_imports` could cover it) | `pipeline/batch.rs`, `transforms/codegen/` | in progress, `wip/speed-codegen` | 80–170 s on Discord, load-dependent |
| Left after those: per-function work (F18, structure recovery, SSA inside IR generation), W16b ~48 s | `--log timing=debug` | none planned | as of `f7a701d` |

### Read and write path

Unchanged; each plan's own status line holds its state (see [README.md](README.md) § The lineage).

| Item | Plan doc | State |
|---|---|---|
| String packing P3, P4 | [06_write/string_packing/PLAN.md](06_write/string_packing/PLAN.md) | open |
| Relocation P3 | [06_write/relocation/PLAN.md](06_write/relocation/PLAN.md) | waits on a named trigger |
| Unmodeled regions P1b, P4, P6 | [01_read/unmodeled_regions/PLAN.md](01_read/unmodeled_regions/PLAN.md) | open; P1b waits on the closure model |

### Tooling

| Item | Where | State |
|---|---|---|
| GATES.md still quotes the pre-speed-fix times (Discord 58 min, `--bundles` ~75 min) | docs/GATES.md | open, small |

## Done, most recent first

One line each, with the merge on `feat/s3`. Details are in the plan doc named.

- **Array defaults, object rests, detached receivers** (`wip/lang-iterators`):
  `lang_destructuring` and `lang_async_iteration` off KNOWN on every version. A dropped default
  or nested element keeps its protocol; a rest no longer gains the omitted keys; a method called
  after an `await` keeps its receiver. OUTPUT_DEFECTS_PLAN.md §12.
- **Function expressions hiding a variable** (`8522dae`, `wip/fn-expr-self-name`): 126 expressions on the
  five bundles that called themselves or lost a write (Expensify's Checkbox `onPress`) print
  without their name; OUTPUT_DEFECTS_PLAN.md §11.
- **B2 double effects** (`a9572db`, `wip/b2-double-delete`): a replaced copy's effects go with it instead of
  running again before the call; undeclared names unchanged on every bundle; copies called
  CoachRX 233 36 of 146, Expensify 100 of 401, Discord 350 of 757 (`addEventListener`, a wrong
  call, is gone). PARENT_CYCLES_PLAN.md §8.1.
- **Classes and object literals** (`c93a032`, `wip/lang-classes`): static privates, `super` in
  literals, inlined `new` with folded arguments; OUTPUT_DEFECTS_PLAN.md §10.
- **JSX folding and codegen speed** (`dd4cb7e`, `f35e2eb`): byte-identical.
- **W17 speed** (`f7a701d`): declarations, import map and missing bodies without per-function
  whole-bundle work; Discord W17 115 → 9.7 s; byte-identical.
- **Parent cycles, B2 named calls, retry naming** (`89eb505`, `wip/parent-cycles2`):
  `inlined_retry_stall` and `inlined_retry_load` pass; undeclared CoachRX 233 1,326 → 1,303,
  Expensify 10,848 → 10,818, Discord 5,462 → 5,431, no name new; copies called up by
  `handleEntries`. PARENT_CYCLES_PLAN.md §8, §8.1.
- **IR generation speed** (`d2a81de`): steps linear in one function's size; Discord's global
  function 95 → 1.9 s, IR generation 99 → 11 s; byte-identical.
- **Sanitize slot names speed** (`c77bdcc`): one slot index across rounds; Discord 38.6 → 2.3 s.
- **W5, W6 speed** (`c069629`): declared-name sets built once; Discord ~86 → ~1.5 s.
- **BINDING_MODEL step 3** (`7fc1f52`): shared-body copies named per creator stamp, no
  representative scope (closes A3 step 5b except `separate_copy_names` and SC2b); CoachRX 233
  undeclared 1,477 → 1,326, Expensify 11,100 → 10,848, Discord 5,726 → 5,462, no name new.
  BINDING_MODEL.md §8.
- **Rename slots, make factories speed** (`7aff6d4`): Discord 49.6 → 3.6 s and 53.7 → 2.2 s;
  run 803 → 593 s.
- **BINDING_MODEL step 2** (`900055d`): a same-spelled store between two identities is kept and
  the local named apart unless the merge provably reads the same; fixture
  `two_locals_one_spelling`. BINDING_MODEL.md §7.
- **W16i speed** (`6823030`): literal sinking and slot fills without quadratic rescans; Discord
  150 → 5.1 s.
- **BINDING_MODEL step 1** (`93dedbe`): log-only census of dropped `x = x` stores
  (`RUST_LOG=binding=debug`). BINDING_MODEL.md §6.
- **W16g, W11c, SC2c speed** (`d875afe`): Discord about 58 → 16 min; byte-identical.
- **Per-pass timers** (`d4e8312`): `--log timing=debug|trace`.
- **Gate tooling** (`6597808`; lists tracked at `dff862c`, LF at `e7a50fe`): per-name undeclared
  check, snapshots and compare, sample modules. docs/GATES.md.
- **STATUS.md and BINDING_MODEL.md** (`3a3f394`; option (c) adopted at `0751829`).
- **Guarded copy** (`4d63ff2`, merged at `f653baf`): `dispatchOrResetSocket` called at 186 of
  186 copies. [done/GUARDED_COPY_PLAN.md](03_analysis/closure_model/done/GUARDED_COPY_PLAN.md).
- **`item10010`** (`58eb7cb`, merged at `41dd734`): a shared body reads the creator's parameter
  that filled its slot.
- **Plan B, B2** (`cb69934`, merged at `0a6f095`): originals called.
- **Plan B, B0, B1a–B1c, B3a steps 1–2** (2026-12-21/22).
- **IDENTITY_PLAN A3**: steps 1–3, 4.0–4d, 5a, 5a2, 5b (2026-11-03 to 2026-12-24); 5c first
  and second rounds (2026-12-21).
- **SELF_CREATING_SHARED_PLAN**: SC0, SC2a, SC2c, SC3 (SC3 landed 2026-12-21).
- **LATER_FIXES_PLAN**: item 1, L1–L4, L5's `gen_delegate` and `gen_try_catch_finally`.
- **GENERATOR_LIFT_PLAN**: G0, G1, G2, G3a, G3c, G3d (most of it).

## Closed plans

Each says at its top where its open items went. Closure-model plans that are finished live in
[03_analysis/closure_model/done/](03_analysis/closure_model/done/); the index is
[closure_model/README.md](03_analysis/closure_model/README.md).
