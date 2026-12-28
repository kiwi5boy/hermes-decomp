# Impl plan — B, putting hermesc's inlined helpers back

> **Archived 2026-12-27.** The full plan, with every finished stage and its numbers. What is still open is in
> [../INLINED_HELPERS_PLAN.md](../INLINED_HELPERS_PLAN.md), under the same stage names.
> Figures below are history, each with its date or commit; current ones are in [STATUS.md](../../../STATUS.md).

Status: **B0, B1 (B1a–B1c) landed 2026-12-21; B2 landed 2026-12-22 (Discord included, all 186
`dispatchOrResetSocket` copies called), with named calls since 2026-12-24; B3a steps 1–2 landed
2026-12-22, the synthesized helper and B3c 2026-12-26 (ts-pattern, B3's exit). Open: B3a level two
(parked), B3b, B4 — next in the order of work.** Depends on
IDENTITY_PLAN.md (plan A) through A3 step 5, which is done.

> Compacted 2026-12-24. The full text (B0–B1 tables and design notes, B2's step-by-step history
> on Discord) is in git at `f7a701d`:
> `git show f7a701d:docs/plan_guides/03_analysis/closure_model/INLINED_HELPERS_PLAN.md`.

## 1. Where things stand

`hermesc -O` inlines small functions into their callers. When the inlined function creates a
closure, every caller creates the *same* compiled closure on an environment of its own: one
compiled function, many creators. The decompiler prints that correctly by printing the body once
per creator (`shared_body_variants`), but it is the compiler's inlining printed back as source:
- **size:** Discord's `dispatchOrResetSocket` callback had 187 creators, printed 187 times;
  shared functions with more than one creator: Expensify 980, Discord 1,324;
- **readability:** 187 near-identical blocks where the source had one helper;
- **what copies cannot express:** a shared function that creates itself (ts-pattern's
  `optional`) needs a function taking `pattern` as a parameter.

Often the original survives (hermesc keeps an inlined function that has other uses), and then
putting the helper back is replacing each inlined copy with a call to it. v96 bundles have no
shared functions: Plan B is for v98/v99.

## 2. Goal and non-goals

Goal: where creators of one compiled closure hold copies of one inlined function, print that
function once and a call to it at each site, with the per-site values as arguments; give a
self-creating shared function a factory form. Not in this plan: inlining that created no closure
(no shared compiled function to anchor on); other optimizations hermesc applied after inlining.

## 3. The shape to recognise

An inlined copy, in a creator, is the slice that (1) builds the copy's environment (the creation
scope in `shared_creations`), (2) stores the inlined function's parameters and locals into its
slots (values stored from outside are the per-site inputs), (3) creates the shared closure(s) on
it and leaves them as its result. The same slice in every creator, up to its inputs, is the body.

## 4. Stages

Measured like plan A's stages: env fixtures, output ratchets, module oracle, undeclared and
placeholder counts, strings and properties per module (a module *should* shrink; each shrink read
as a removed copy, never a removed effect), gates, run time.

### B0 — Census (landed 2026-12-21)

Log only, `RUST_LOG=planb=debug`. **B0a** shared functions by shape (`log_shared_shapes`);
**B0b** surviving originals (a creator whose whole body is the copy); **B0c** the self-creating
rest SC2c refused (`transforms/inlined_slices.rs`). CoachRX 233 / Expensify: 615 / 972 shared
functions on several scopes; 452 / 781 helpers, 129 / 284 with an original (B2's reach: 271 / 751
copies); no self-creating family SC2c refused cuts one shape, so those wait on SC2b.

### B1 — Recognise the slice (landed 2026-12-21)

Log only. **B1a** find the slice: from the creation scope's build to the creations, stepping
over the caller's argument computations. **B1b** compare slices: identical once slots are named
by slot number, inputs by order of first read, the slice's own locals by order of appearance.
**B1c** inputs and their order: the parameter list and each site's argument expressions. Most
mismatches were the inlined function's arguments computed at each site; the rest genuinely
different code (stays as copies, §6).

### B2 — Call the surviving original (landed 2026-12-22; named calls 2026-12-24)

`transforms/call_originals.rs`, after SC2c and before W16g; census `B2:` under
`RUST_LOG=planb=debug`, refusals at trace. The first Plan B stage that changes output.
- **B2a the original:** a creator whose whole body is the copy, created once, not in a loop, not
  async/generator, not itself shared or block-created. Slices compared after normalizing: slots
  filled from a parameter are arguments (`@arg{slot}`), aliases read as what they alias.
- **B2b the call:** the copy's statements go except the caller's argument computations; the
  result's place takes the call. Refused: an argument that could run code (unless
  `running_args_hold`: nothing left in place between its computation and the call, parameter
  order kept), a statement between fill and call writing what the fill read, an effect moving
  past the creator's, a creator still using the copy's scope. Let through since: quiet object and
  array literals, non-converting operators over quiet operands, an argument the caller builds on
  after the fill (`built_after`), a local copy of an outer slot (`alias_of`), a store into a fresh
  object the slice holds (`store_into_fresh`), an unread result as the original's effect.
- **B2c reachable:** the call names the original by its creation expression; W16g declares it
  once where its sites meet.
- **The guarded copy** (scope created inside the `if` its fill guards): `plan_guarded`, see
  GUARDED_COPY_PLAN.md. Discord's `dispatchOrResetSocket` called at 186 of 186.
- **Named calls** (2026-12-24, PARENT_CYCLES_PLAN.md §8): when no original qualifies as a
  slice, one whose whole body is the copy and that is stored in a variable is tried whole; only a
  copy behind hermesc's `if (typeof f !== "function") throw` guard on that variable is replaced, by
  a call through the variable, and the guard goes with it (`handleEntries` in each bundle).

Fixtures: `inlined_original_called`, `inlined_original_map`, `inlined_guarded_copy`,
`inlined_retry_stall`. Copies called at `c201cdc`: CoachRX 233 37 of 148, Expensify 101 of 403,
Discord 351 of 758 (STATUS.md has the latest). **Open in B2:**
- most copies left "differ from the original": hermesc folded a constant into the copy or
  optimized its control flow; they wait for B3;
- guarded copies of named originals still refused (`callbackWrapper`, 0 of 18 / 0 of 21: the
  original's result is not in the copy, or the copy has another output);
- a statement of a replaced copy left before the call (`map.delete(e.url); handle2(false, e)`,
  run twice): `wip/b2-double-delete`;
- d3-interpolate's `hue` declares the inlined `linear`'s slot `diff1` in both branches of an `if`
  (`let diff1` twice, read after); predates B2 (CoachRX 1 name).

### B3 — Synthesize the helper (done; level two parked)

- **B3a — the synthetic function.** Reuse SC2c's machinery: an id from the factory range,
  parameters through `param_names`, body the slice with inputs turned into parameter reads, result
  what the slice yields.
- **B3b — naming.** From the closure it creates or the property it is stored under, as the naming
  passes would; distinct from every binding where it is declared; through identities, not a new
  naming pass.
- **B3c — self-creating families.** Where the slice contains its own creation, the helper calls
  itself (SC2c's factory is the case whose slice is only the creation); this is where B3 meets
  SC2b, and only for slices B1b matched.

Exit: `inlined_recursive` and `inlined_recursive_deep` still pass; ts-pattern's matchers each call
one `chainable`.

**B3's targets in the env suite.** Five fixtures model the self-creating families (v98, v99):
`inlined_family_array_optional`, `inlined_retry_async`, `inlined_family_tspattern` pass (B3a steps
1–2); **`inlined_self_node` and `inlined_mutual_pair` are on KNOWN** (level two, below).
`tspattern_optional_is_one_factory_per_function` pins one `function optional(` per compiled
`optional`, each in its factory; `tspattern_matchers_call_one_chainable` pins the exit.

**B3a, first step (2026-12-22): self-creating functions reach SC2c's factory.** A function
created once outside and again by itself counts as shared (S3.3 in `ir_gen.rs`), so SC2c gives it
`optional_of(pattern)`; a site passes what the creator filled the slot from; a block every outside
creator sits in is outer. SC2c's factories: CoachRX 233 7 → 11, Expensify 8 → 24.

**B3a, second step (2026-12-22): ts-pattern's family.** A read two levels up through a
self-creating function is what every outside creator reaches there (S3.4's `chain_answer` walks on
from the creators); SC2c's outside creators leave out the family; a family with several outside
holders is let through when each factory can see the ones it calls (`family_placement`);
factories are distinct (`optional_of`, `optional_of2`) and a factory's function renames its own
slots that would hide an outer variable it reads. Factories CoachRX 233 11 → 13, Expensify 24 → 26;
undeclared 651 → 634 and 2,655 → 2,632.

**B3a, third step, and B3c (2026-12-26): a helper made from the copies**
(`call_originals/made.rs`). Where no original survives, or none matches, the largest group of
copies with one form gives a function (ids from `0x3800_0000`); B2's `call_copies` then replaces
each copy that is it, and with fewer than two replaced everything is put back. It is declared where
the scopes around all its copies meet. What it needed, each from a trace:
- **Whose scope.** One statement can hold two copies' creations (`then.call(p, resolve(a),
  resolve(b))`): a copy's result is the one on its own scope. A shared function's parent is the
  block it is made on, not the creator around it (`creation_scopes` keeps one creator).
- **Arguments.** A slot the copy never fills is an argument left out (`undefined`). One may move
  past hermesc's own `Trying to call a non-function` guard, and past nothing else that runs code.
- **B3c.** A family that creates itself gets a helper even when that is the closure alone, since it
  has no other name to call; W16g prints what such a helper makes inside it.
- **The local for a methods object** (`call_originals/one_use.rs`): `x = {…}; Object.assign(p, x)`
  is folded on trial bodies, kept only where a call replaces the copy.
- **Refused:** the closures read a scope the helper is not in (TypeScript's `__generator`), or a slot
  filled outside the copy (the class in d3's `cardinal`).

ts-pattern's fixture: 12 of 13 copies call one helper. The last reads `merged3.tag` for its
argument across an unrelated call, and stays. Fixtures: `inlined_two_in_a_call` (jQuery's
`Deferred.then`), `inlined_direct_self`, `static_shared_method`. Known leftover: unused `let`s for a
replaced copy's slots.

**Closures that create each other, and results set in branches (2026-12-26).** Sentry's
`dropUndefinedKeys` (CoachRX 1204, Expensify 739, Discord 698) and Discord's `containsMatchingNode`
(8135) are recovered whole: one function, called from its callbacks.
- **A result a branch sets** (`call_originals/joined.rs`): the local the copy's last `if` sets gets a
  statement of its own on trial bodies, `@out = value`, which is the result.
- **An original that returns from its branches** (`call_originals/branches.rs`): hermesc made each
  `return` an assignment. The original gets one exit on its trial body, the branches of both sides
  are brought to one shape for comparing, and a copy inside another copy is called first. 14 helpers
  in the five apps.
- **Compared past:** slots filled in another order, first stores of `undefined` left out, unread
  register loads, a value stored through a local, a constant argument folded into the body
  (`ping(0)`'s `n: 0` for `n: n`).
- **Refused:** a result that leaves another closure of the scope outside. Before, that closure read a
  scope that was gone and the output was silently wrong (`inlined_folded_argument` printed 10 for 12).
- **W16g:** a function called at several of its creations is declared once, so a closure that calls
  it back is on no cycle and stays in the scope it reads.

Fixtures: `inlined_mutual_callbacks`, `inlined_folded_argument`, `inlined_mutual_tree`.

**Found, not fixed: levels in an async function with no environment of its own.** CoachRX 233 1563's
timer callback (F46630) reads `closure_2_0` and `closure_3_13`, one level further out than the walk
up its parents finds them, and `closure_3_0`, the logger, prints as `spanId`. Placing the names after
B3 by the walk reached one name in the app; the levels have to be right first (with A4b–A4e).
The `closure_3_N` rows of Expensify 1279 and Discord 1064 look the same, not traced.

**B3b (2026-12-26).** A helper is named for the closure it makes, else for what it hands that closure
to (`map_helper`, `Promise_helper`), and Babel's import wrapper `interopRequireWildcard`
(`base_name` in `made.rs`, where the name is given). `make_helper` is left for closures it returns.

**Reads with no known variable (2026-12-26).** All of them in the five apps were read: 9 rows, in
Expensify and Discord, and none has the shape of the two parked samples. Most are a call to a stored
function that hermesc inlined, reading the callee's scope through its closure:
- **Fixed:** a slot that also held a constant (`teardown = null`) told nothing about its closure
  (Expensify 2143 and 2357, Discord 506), and the copy was compared only up to its last read of the
  callee's scope (`uninline.rs`). Sample `inlined_cleanup_call`.
- **Open, one cause each:** Discord 1947 (F26090: the slot holds closures of several scopes),
  Expensify 7875 (F83951: it also holds another value), 248 (F69369: the slot's own scope is not
  known), 6959 (F102508: a `setTimeout` callback, not through a closure).

**Level two (parked, 2026-12-22).** In both fixtures every copy calls one helper since 2026-12-26;
what is missing is only `t`, two scopes up. In `inlined_self_node` and `inlined_mutual_pair` the helper's
outer function (`make`, `outer`) is inlined twice into `global`, so the level-2 scope (`t`)
differs between creations. They need a factory over the level-2 slots too, an inner creation
passing its own, and the shared-body copies renaming level-2 reads per creation scope. Findings:
- **Naming collision:** `allocate_slot_names` gave two sibling blocks' slots one name (`c02`), and
  W13 moved a store as if they were one variable. A fix (blocks written at their function's top
  level share one namespace) is parked on `wip/flat-block-names` (`26f8a16`): it fixes real
  misreads but changes SC2c's outcome for CoachRX F39459–62 (per-module undeclared CoachRX
  1,501 → 1,504, Expensify 11,204 → 11,211, as of 2026-12-22; needs re-measuring).
- **Those four factories are already broken:** `fn39459_of`…`fn39462_of` are referenced and never
  declared, in every build since S3 (8 references in CoachRX).
- **Not worth their machinery yet:** stamping disagreeing level-two reads with the first creation's
  answer finds no such read in CoachRX or Expensify (12 and 15 stay explicit unknowns) and alone
  makes the fixture print `12 10` silently. Taken back.
- **Tried and taken back:** a cycle-tolerant scope graph resolved ts-pattern's `optional` to one
  parent (printed twice, hoisted, wrong); reading a self-creating function's creation scope as its
  first one broke ts-pattern's declaration order.

### B4 — Placement and order (done 2026-12-26 but for one part of B4b)

- **B4a — where it is declared.** The nearest scope every creator sees, never above a binding it
  reads (W16g's common scope, under the relocation check).
  Done 2026-12-26 for cycles. Functions that create each other and are entered from two places: one
  member is declared where both entries see it (`cycle_two_entries`, CoachRX 233 3609, Expensify
  1946), and a helper on a cycle where every entry to the whole cycle does (`cycle_through_helper`,
  Discord 1752: `f86403` at module level called a helper declared inside `hasInlineStyles`). Both
  stay nearer when moving out would lose a slot.
- **B4b — evaluation order.** A call evaluates its arguments first; a slice that interleaves an
  input's evaluation with its own effects stays as copies, counted.
  Done 2026-12-26, two faults in passes older than plan B: a call used once was carried past a store
  into a captured variable (`call_before_captured_store`; Preact's `currentHook = 1` above the
  `useMemo` it follows, lodash's `lastCallTime = time` above `shouldInvoke(time)`; Equinox 120
  places, CoachRX 233 131), and a store folded into a literal above a read of the same property
  (`property_read_before_store`; React's `startTransition`).
  Done 2026-12-27: a call carried past a *read* of what it may change (`909456b`, `eval_order.rs`). Refusing
  every such move had split 1,460 places in Equinox, so the check knows which captured variables and
  objects are ever written again. A value the inliner then gives up on goes back where it was
  assigned, not in front of the next statement (`d751c46`).
- **B4c — TDZ and hoisting.** No read moved above its `let`. Done 2026-12-26: `tdz.mjs` counts them
  (docs/GATES.md) and is a gate column. At `4f4da22` it found 27 in CoachRX 230, 367 in CoachRX 233,
  20 in Equinox (5 modules did not parse for it then), 27 in Expensify and 973 in Discord, none from
  hoisted closures: an `export const` took the name of an import the module still read (nearly all),
  or of a global it read. None are left.

Exit: no new undeclared or TDZ reads (module oracle), the fixtures pass.

## 5. Order and size

Plan A to A3 step 5 → B0 → B1 → B2 → B3 → B4. B0 and B1 changed no output; B2, B3 and B4 do. Each
sub-stage one commit with its counts. SC2c and SC3 already built B3a's synthetic function and
placement for the self-creating case.

## 6. Risks

- **Not a copy after all.** hermesc optimizes the inlined body in its new context; a slice that
  differs is left as copies; match up to inputs only, never up to "similar".
- **Effects and order.** A call evaluates its arguments before the body; B4 checks order and leaves
  what it cannot prove.
- **`this`, `arguments`, `new.target`** bind to the caller's when inlined; a synthesized function
  must take them as parameters or the slice is left alone.
- **Hoisting and TDZ.** A declaration placed above a `let` it reads changes what runs; the module
  oracle is the check.
- **Debugging the output.** A reader comparing with stack traces sees calls where the bytecode has
  none; say so in a comment at the synthesized function.
