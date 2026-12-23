# Design pass: how names bind

Status: **adopted (2026-12-23): option (c), staged as in §5.** Step 1 starts once `wip/gate-tooling` (the per-name gate) has merged and `wip/parent-cycles` is closed. This is a review, not a new plan. It asks
why the closure-naming fixes keep producing new naming bugs, and what to do next. The work it
recommends is already staged in IDENTITY_PLAN.md A4. This doc proposes the order, and a first
step small enough to measure.

> **Ownership.** *Owns* the invariant below and the choice between the options in §4.
> *Delegates* the stages themselves to IDENTITY_PLAN.md (A3 step 5b, A4), Plan B's naming to
> INLINED_HELPERS_PLAN.md B3b, and the parent cycles to PARENT_CYCLES_PLAN.md.

**[code]** references are `file:line` at `f653baf`; re-derive them before trusting.

## 1. The invariant

1. **Every name a function reads resolves to a declaration** in that function or in a scope
   that creates it: its own, a creator's, up the lexical chain to the module.
2. **Each binding has one identity**, and one identity prints under one name everywhere it is
   read. Two identities never print under one name where both are visible.

Undeclared names in the output break part 1, and the runtime sees them as a `ReferenceError`.
Two variables merged under one spelling break part 2, and nothing sees it: the output parses,
runs and reads the wrong variable. In practice every bug below breaks part 2 first, and part 1
only when the merge happens to leave a name undeclared.

## 2. What breaks it today

### 2.1 A variable is equal to its spelling

`Var` holds `name`, `slot: Option<SlotRef>` and, since A3 step 1, `local: Option<LocalRef>`
(`crates/hbc-decomp/src/ir/types.rs:124`). Its `PartialEq`, `Hash` and `Ord` all use `name`
alone (`types.rs:289-318`), and so do the `PartialEq<str>` impls below them. The identity
exists, as `Var::identity()` (`types.rs:280`), which gives `Identity::Slot` or
`Identity::Local`. But every comparison that doesn't ask for it explicitly merges two
variables of one spelling.

The places this merges live are the drops of `x = x`:
- **`cleanup_noise`** (`transforms/inline/cleanup.rs:7`, `is_self_assign_value`, called at
  `:565` and `:589`). It is half identity-aware: it keeps a store between two different
  slots, and a store from a slot into an unstamped local. It still drops `x = x` between two
  locals of one spelling ("dropped as before", `:17-18`). `stamp_merged` (`:469`) then makes
  the merge permanent: it re-stamps the local's other references as the slot.
- **Codegen** drops `x = x` and `const x = x` by spelling alone, with no identity check
  (`transforms/codegen/stmt_gen.rs:59-67` and `:139-147`). Whatever reaches render with two
  identities under one name is merged here, and the store is lost.

Evidence:
- **`item10010`** (fixed in `58eb7cb`). A `reduce` callback fills the inlined helper's slot
  from its parameter (`item = arg1`). Render printed both as `item` and dropped the store, so
  no statement in the callback named the slot, and the shared body fell back to
  `mergeVoiceState`'s name. The fix (`param_name`, `shared_bodies.rs:687`) recovers the
  dropped store's meaning after the fact.
- **The guarded copy** (fixed in `4d63ff2`). W6 named the slot after the local that fills it,
  so the fill printed `pinotReadyAction = pinotReadyAction`, and W13 dropped it "by design"
  (GUARDED_COPY_PLAN.md, "The case"). B2 then saw the slot's write as the local's definition,
  outside the `if`. The fix (`plan_guarded`) puts back a synthetic `slot = local` fill.
- **`_fireSurveyAction`** (Discord): the parameter and its slot copy, spelled alike. It was
  once the last unparsable module (IDENTITY_PLAN.md §1).

### 2.2 Shared bodies renamed per creator, by spelling

A shared function (one compiled body, several creators) is printed once per creator by
`shared_body_variants` (`pipeline/context/shared_bodies.rs:268`). The body was named against
one creation scope, `rep`, chosen at `:306` as the one creation scope the family's stamps read.
Each other creator's copy renames the body's names for that scope's slots, through a chain of
cases (`:330-470`). Each case is a guess about what the creator calls the slot when nothing in
the IR says it directly:
- the creator names it once: take that name;
- it names it twice: unreadable;
- it never names it, but filled it from a parameter: take the parameter (`:427`, the
  `item10010` fix);
- it never names it at all: take the context's decided name (`:445-452`), or give up.

`separate_copy_names` (`:84`) first moves creation scopes' names apart within a creator.

Evidence:
- **`item10010`**: the "never names it" case, reached because of 2.1's drop.
- **`c32` and `uploadBytesResumableResult2`** (CoachRX), and **`c02`** (Expensify jQuery
  `mightThrow`), on `wip/parent-cycles` at `ad3dd74`. Placing the loop's outside creator
  changed which scope the family's stamps reach, so `rep` became the retry copy's scope. The
  sibling closures, the original stall timer among them, were then named against the copy's
  names (PARENT_CYCLES_PLAN.md §7 on that branch). A change in placement became a change in
  names, because the names come from the representative scope.
- **I1 at codegen** (one slot, several names) stays above the end of naming only in shared
  copies: Expensify 53 against 50, as of 2026-12-20 (IDENTITY_PLAN.md 5b).

### 2.3 The slot named after its filler (W6), then the fill dropped (W13)

Naming a slot after the value stored into it is good evidence. Combined with 2.1, though, the
fill becomes `x = x` and disappears. `separate_slots_from_reused_locals`
(`transforms/inline/cleanup.rs:243`) splits the two only when the register is reused. The
guarded copy is this case: the slot's fill, inside the `if`, merged with the local's
definition outside it.

### 2.4 Placeholder names passed along as real names

- The for-of matchers name the loop variable `item{register}`
  (`transforms/patterns/loops/for_of/legacy.rs:60`, `modern.rs:197`). IPA's `is_generic_name` (`analysis/ipa/inference.rs:161`) rejects
  placeholders, counter slots, and a digit suffix on the prefixes `r`, `t`, `arg`, `var`,
  `val`, `tmp`, `obj`, `str` and `num`. `item` isn't one of those prefixes, and
  `is_callback_role_name` (`inference.rs:20`), which ranks a plain `item` below a usage name,
  matches only the bare word. So `item10010` passed as a real name and became
  `mergeVoiceState`'s parameter name across the call graph.
- IPA names a parameter after the object key it is placed under (`walk_expr_for_params`,
  `inference.rs:101-120`: `{ guildId: arg1 }` names `arg1` `guildId`). That is how Discord's
  `reduce` callback parameter prints as `guildId`.
- Treating `itemNNNNN` as generic was tried on `58eb7cb` and reverted: `mergeVoiceState`'s
  parameter then got `userId`, from `vs.userId` passed on, a wrong guess worse than the
  placeholder (S3_PARKED_ENV_PLAN.md S3.3).
- The problem isn't one bad name; there is no rank between "a placeholder", "a weak guess"
  and "a name with evidence". `NameSource` gives that rank for slots, but parameters and
  locals have none.

### 2.5 Parent placement decides names

`parent_function` (`analysis/closure/context/mod.rs:15`) is the lexical tree. Functions that
create each other record each other as parent, and `ancestors_of` (`:526`) stops at the
cycle. `add_child` (`:384`) prefers `scope_parents`, then `shared_parents` (A2d's
representative parent, `:126`).

`allocate_slot_names` (`:430`) orders scopes by `ancestors_of` depth and allocates names in
that order. So moving a parent edge changes:
- which scope is allocated first;
- which names count as taken;
- through 2.2's `rep`, which creator a shared body is named against.

Evidence:
- The parked first attempt hoisted ts-pattern's `optional` and broke Discord module 5745
  (PARENT_CYCLES_PLAN.md §3).
- The second attempt, at `ad3dd74`, fixed `handleUpload`'s error callback, and produced 2.2's
  `c32` and `c02`.
- A2d's attempt to drop the representative parent: Expensify I2 1,320 → 2,114 (IDENTITY_PLAN.md
  A2d).

### 2.6 The common shape

Each fix above answers "what is this called here?" by reading spellings that an earlier pass
merged, or by choosing a representative. The answer is right for the case in front of it and
moves names for every other case that reads the same spelling or the same representative.
That is why each fix surfaces a bug elsewhere. The fixes are correct; the merge underneath
them is the cause.

## 3. IDENTITY_PLAN.md: what it proposed, what is done

Proposed (2026-10-28): every environment access names its scope, every variable has an
identity from creation to codegen, and names are chosen once, at the end (§2 there).

| Stage | State |
|---|---|
| A0, §3 oracle and ratchets | done |
| A1 builder addresses scopes | done |
| A2 retire the level machinery | done in part: A2c3 (accesses not placed) open; A2d's representative parent stays until A4d |
| A3 steps 1–3: locals, parameters, declarations, inlining by identity | done (2026-11-03 to 2026-12-18) |
| A3 step 4: generator machinery keeps identities | done (2026-12-20) |
| A3 step 5a, 5a2: renaming by identity | done (2026-12-20) |
| A3 step 5b: shared bodies by identity | in part: copies are keyed by stamp, but `separate_copy_names` and 2.2's rename chain stay |
| A3 step 5c: every `Var` carries an identity | two rounds done; after W6 the guard reads 397 / 129 / 242 (Equinox / CoachRX / Expensify, 2026-12-21) |
| A4 names at codegen (A4a–A4e) | not started |

So identities exist on nearly every `Var` by codegen. What remains is that **nothing uses them
to choose names**. Naming passes still rename text, `Var` still compares by name, and the
three merge points (2.1's drops, 2.2's copy renaming, 2.5's ordering) still decide by
spelling. A4 is the stage that uses them, and it is the one not started.

## 4. Options

### (a) Keep patching, with the per-name gate as a safety net

- **Scope:** fix each case as it is found, as now. The per-name undeclared gate
  (`wip/gate-tooling`) catches new names before merge.
- **Files:** whichever the case touches, mostly `shared_bodies.rs`, `call_originals.rs` and
  `cleanup.rs`.
- **Risk:** low for each fix, high in total. The gate catches part-1 breaks (undeclared). It
  doesn't catch part-2 merges that leave everything declared, which are the silent ones (the
  old stall timer's `let c3 = true` was declared and wrong). The case list doesn't shrink:
  §2's mechanisms stay, and each new bundle shape meets them again.
- **Order:** none; case by case.

### (b) A4 as written: names given once, from identities

- **Scope:**
  - naming passes record candidates per identity (`NameSource` rank);
  - one allocator assigns names per scope after the shared copies exist;
  - declarations come from writes per identity;
  - the §1 patches of IDENTITY_PLAN.md are deleted (`separate_copy_names`, the rename half of
    `shared_body_variants`, `stamp_merged`, `split_capture_and_local`, `relax_written_consts`,
    `drop_slot_lets_of_params`, `shared_parents`).
- **Files:**
  - the naming passes in `pipeline/context/` (W7b–W12, `naming.rs`, `shared_bodies.rs`);
  - `analysis/closure/context/mod.rs` (`allocate_slot_names`, `shared_parents`);
  - `analysis/closure/rename.rs`;
  - `transforms/inline/cleanup.rs`;
  - the declaration pass (W17);
  - `transforms/codegen/`.
- **Risk:** large churn. Names change across whole bundles, so line diffs stop being readable,
  and the counts and oracles become the judge. Any `Var` without an identity falls back to
  its spelling, so 5c's leftovers (397 / 129 / 242) stay merged until placed. Run time is the
  other risk, since the allocator is whole-program.
- **Order:** A4a (shadow, log only) → A4b (slots) → A4c (locals) → A4d (declarations) → A4d2
  → A4d3 → A4e, as in IDENTITY_PLAN.md.

### (c) Identity at the merge points first, then A4

- **Scope:** keep today's naming passes. Make the three places that merge by spelling ask for
  identity, then run A4a in shadow to measure what the allocator would change before switching
  anything.
  1. **The drops.** `is_self_assign_value` and codegen's two self-assignment checks drop
     `x = x` only when both sides have the same identity, or neither has one. Two identities
     under one name instead get a name split, through `rename_slots` for a slot, or a fresh
     local name.
  2. **The copy's names.** In `shared_body_variants`, a creator's name for a slot comes from
     the creator's own `Var`s carrying that `SlotRef`, including the parameter that filled it
     (once 1 stops dropping the fill, `param_name` has nothing left to recover). `rep` is no
     longer what decides the siblings' names.
  3. **The rank of a name.** Parameters and locals get a `NameSource`-like rank:
     - a placeholder, such as `itemN`, `closure_*` or `cN`;
     - a key guess, from `walk_expr_for_params`;
     - a call-site name;
     - a debug name.

     A weaker name never replaces a stronger one, and a placeholder never spreads through IPA.
- **Files:**
  - step 1: `transforms/inline/cleanup.rs` and `transforms/codegen/stmt_gen.rs`;
  - step 2: `pipeline/context/shared_bodies.rs`;
  - step 3: `analysis/ipa/inference.rs` (`is_generic_name`, `is_callback_role_name` and
    `vote_on_names` already form a two-level rank to extend), plus the for-of matchers'
    `item{reg}`;
  - then `pipeline/context/` for A4a's shadow allocator.
- **Risk:**
  - Step 1 changes output wherever the merge was hiding two variables. The guard counts how
    many before it switches.
  - Each step is small, measurable on its own, and can be reverted.
  - It doesn't remove the patches; A4 still does. If A4 then stalls, the merges are at least
    gone where they did harm.
- **Order:** 1 (census, then switch) → 2 → 3 → A4a shadow → A4b onward, as (b).

## 5. Recommendation

**(c), leading into (b).** Stop adding case fixes to `shared_body_variants` and the copy
machinery, other than what is in flight on `wip/parent-cycles`. Land the per-name gate first;
it is the net for everything below.

Staged:

1. **Census of `x = x` drops by identity (log only, about a day).** At each of the three drop
   sites, count the drops where the two sides carry different identities. Split the count by
   kind:
   - slot and local;
   - local and local;
   - parameter and slot.

   Log a sample of functions per kind. No output change.

   Exit: the counts on Equinox, CoachRX 233, Expensify and Discord against the `f653baf`
   snapshot. If the count is small, step 2 is cheap. If it is large, it says how much silent
   merging the output carries today, which the project should know either way.
2. **Stop dropping a store between two identities.** Split the names instead, one site per
   commit, with the per-name gate and the round trip as the check. Fixtures:
   - `inlined_guarded_copy` and `shared_body_param_slot` should keep passing, ideally without
     their special cases (`plan_guarded`'s synthetic fill, `param_name`);
   - add an env fixture with two locals of one spelling copied into each other.
3. **The copy's names from the creator's stamps** (step 2 of (c)); this closes A3 step 5b. Its
   acceptance: the `ad3dd74` case passes, the stall timer named against `startUploadTask`'s
   own scope with or without the parent-cycle placement.
4. **Name ranks for parameters and locals** (step 3 of (c)). Placeholders stop spreading:
   `item10010` becomes a parameter named from evidence or left generic. Acceptance:
   `mergeVoiceState` gets neither `item10010` nor `userId` unless the evidence supports it.
5. **A4a shadow allocator.** Read its difference counts by class before deciding whether
   A4b–A4e go ahead as written or are re-planned.

Steps 1–4 are each one branch in the closure-naming subsystem, so one at a time (STATUS.md,
Process rules).
