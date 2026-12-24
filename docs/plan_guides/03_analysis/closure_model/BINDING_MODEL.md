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

## 6. Step 1 census (2026-12-23)

**[code]** `ir/drop_census.rs`, hooked at the four drop points: `cleanup_noise_here`'s
`x = x` and `let x = x` (`transforms/inline/cleanup.rs`), and codegen's `let x = x` and `x = x`
(`transforms/codegen/stmt_gen.rs`). It counts a dropped store by site and kind (target <- value:
`slot`, `reg`, `param`, `made`, `none`), with ` across` when the two sides belong to different
functions. A block scope's slot belongs to the function that built it, and a lifted
generator's body to its wrapper (`ClosureContext::scope_function`). Cleanup's `slot = local`
drops are split again: `restamped`, where `stamp_merged` made the local's other references the
slot's (a merge on purpose), and plain, where the local is only read. Log only:
`RUST_LOG=binding=debug`, with `--no-cache`. All four outputs are byte-identical to snapshot
`52e0d88239ba` (same decompiler code as `f653baf`), and the gate shows 0 new, 0 more, 0 fewer
and 0 gone names.

Distinct pairs (site, both identities, function, spelling); drops are within a few percent,
except at codegen, where a function rendered twice counts twice.

| Site | Group | Equinox | CoachRX 233 | Expensify | Discord* |
|---|---|---|---|---|---|
| cleanup, restamped | slot/local | 18,003 | 9,643 | 32,638 | 40,311 (all slot/local) |
| cleanup, restamped | slot/local across | 2,014 | 291 | 3,330 | 1,200 (all across) |
| cleanup | param/slot | 9,545 | 2,327 | 17,493 | 30,795 |
| cleanup | slot/local, only read | 800 | 688 | 962 | in the 40,311 |
| cleanup | slot/local across, only read | 1 | 1 | 3 | in the 1,200 |
| cleanup | param/local | 111 | 114 | 305 | 280 |
| cleanup | local/local | 11 | 12 | 11 | 36 |
| cleanup | no identity | 0 | 117 | 0 | 3 |
| codegen | slot/local | 51 | 89 | 126 | 172 |
| codegen | slot/local across | 0 | 1 | 2 | 1 |
| codegen | slot/slot (incl. across) | 1 | 6 | 15 | 19 |

\* Discord ran on the build before the restamped split (one 69-minute run). Its cleanup
slot/local rows hold both kinds; the other bundles say about 95% of them are restamped.

What each kind is, from the samples:
- **Restamped slot/local, and param/slot** (about 30k to 70k a bundle): a function's own local
  or parameter stored into its own environment, `require = arg1` in a module factory,
  `setupSetImmediate = <closure>` and so on. That is how hermesc captures a variable, and
  printing the two as one variable is right. The across ones are the same with a child function
  writing an enclosing slot through its own local: Babel's lazy redefinition
  (`_isNativeReflectConstruct`, which writes its parent's slot 249:3 on Discord), Discord's
  `sessionId` and `channelId`. `stamp_merged` turns the local into the slot, so the write goes
  where the original wrote. **Not a loss; step 2 must not split these**, or every capture
  prints `x = x`'s two halves as two variables.
- **Slot/local, only read** (700 to 1,000): mostly a class's inner binding filled from the class
  register (`Blob`, `DOMRect`, `LRUMap`, `AbortController`). One value, one name: benign.
- **Across, only read** (1 to 3 a bundle): **placeholder names**: `item10007` (Equinox),
  `key10003` (CoachRX), and `key10013`, `key10003`, `key10008` (Expensify). These are the
  `item10010` shape (§2.1): an inlined scope filled from another function's for-in or for-of
  placeholder, the store dropped, and nothing restamped.
- **Param/local** (100 to 300): `let num = arg0` folded into the parameter (`value`, `arr`,
  `client`, `nativeEvent`). That is right while the parameter isn't read after the local is
  written.
- **Local/local** (11 to 36): two registers of one spelling, mostly module bindings
  (`module_59` copied register to register in CoachRX F3655; `javaScriptFlagGetter` five times
  in Discord F27). These are the copies §2.1 says are dropped "as before".
- **Codegen slot/local** (50 to 170): what cleanup kept, because its identity check said keep,
  or what was made after it, then dropped by spelling at render. Mostly a block scope's slot
  filled from its function's local once per entry: `self` in per-iteration scopes (CoachRX
  F40477, eight scopes), `abort`, `close`, `start` and `write` in `WritableStream` (F40472),
  `headers` (Expensify F18252). The printed program then has one variable where the
  bytecode has two. That is equivalent when the local isn't written after the store; in a loop
  it can't be shown equivalent without looking.
- **Codegen slot/slot** (1 to 19): two environments' slots both named `closure_N` (unresolved),
  a block scope filled from its parent's slot of the same index: `closure_1`, `closure_2$2`
  (Expensify), `closure_3` (Discord). The store between two environments is lost at render.
  These are the `closure_unknown` leftovers (IDENTITY_PLAN.md 5c) in another form.
- **Codegen reg/slot across** (1 each): `uri` (CoachRX F47186), `promise` (Expensify F65058);
  `errorHandler` (Discord F84304 and Expensify F68753) the other way round.

**What it means for step 2.** Small. The silent merges worth stopping come to about 200 to
250 distinct pairs a bundle (codegen 50 to 190, param/local 100 to 300, local/local 10 to 40,
the placeholders 1 to 3), against 30k to 70k merges on purpose, which stay. Order:
1. **Codegen first.** It is the only site with no identity check at all, and the only one where
   two slots are merged (`closure_N`). It should keep a store whose sides carry two identities
   and print the two names apart: per-function renaming already has the identity. The `self`
   and `headers` block-scope cases will grow the output by a store each, as the bytecode has.
2. **Cleanup's local/local and param/local**, in one commit, with the env fixture §5 asks for
   (two locals of one spelling copied into each other).
3. **The across-only-read placeholders** need no rule of their own. Step 4 (name ranks) stops
   `itemNNNNN` and `keyNNNNN` becoming names, and the `param_name` special case can then be
   tested for removal.
Leave the restamped and param/slot drops alone; they are the merges the model means.
`plan_guarded`'s synthetic fill (the guarded copy) is a restamped-style merge, so step 2
doesn't remove it. Step 3 (the copy's names from its creator) is where it can go.

**Timing (Discord, same run, `hbc_decomp::pipeline=debug`).** Total 4,148 s (69 minutes; two
3-minute small runs overlapped its start). IR generation took 148 s and render 123 s. Naming
took 1,958 s, of which **capture sync is 1,752 s (42% of the run)** for 87,021 renamed
references. Transforms took 1,869 s, of which about 1,750 s fall between the "post-reconstruct
object-key naming" and "hoisted N repeated closures" lines. That stretch is SC2c, B2
(`call_surviving_originals`) and W16g, with no timer between them. Expensify, 1,108 s
(overlapping the gate): capture sync 104 s, transforms 689 s. Logs: the scratchpad's `bc/`
folder (`discord-350.8.log`, `v4/expensify-9.5.14-3.log`).


## 7. Step 2 result (2026-12-23)

**[code]** `wip/binding-step2`, two commits on `93dedbe`: `40bc560` (codegen) and `c2ed774`
(cleanup). New module `transforms/inline/same_spelling.rs`; census sites in `ir/drop_census.rs`.

**The rule.** A store `x = x` between two identities of one spelling is dropped only when
printing the two as one variable reads the same as the bytecode (`merge_is_safe`, by statement
order, a loop making each event follow the other):
- the target is not read before the first store;
- after a write of the target other than the store, the value is not read again (a slot value,
  read by closures out of view, takes no such write at all);
- the value is not written after the first store, or in a loop around one, unless the target
  is a local not read after that write (a slot target must see the value stay put).

Otherwise the store is kept and render names the function's own local apart
(`split_same_spelled_locals`, fresh names `value2`, `arr2_2`, avoiding every name the body or
an enclosing scope uses). The local side is renamed, never the slot: renaming a slot leaked the
new name into shared-body and inlined copies, which take slot names by spelling (CoachRX
`obj2_2`, `obj2_3` became undeclared). Slot/slot pairs go through
`separate_same_spelled_slot_stores`, which renames a slot only when every reader is under the
storing body and no shared body uses the name; on all four bundles every such slot (the
`closure_N` pairs) is left, logged as `slot left`.

**Codegen (`40bc560`).** Render runs the split after the W17 stages and at the end of
`codegen_statements`, so the store is in the tree when `stmt_gen.rs` reaches it, and the drop
there no longer applies. CoachRX 233: 70 pairs proved equivalent and kept merged, 4 locals
named apart (`obj2` in `Deferred`, `uri3`, `first2` in `bimap`, `obj2` in `NetworkRequest`).
Equinox: byte-identical. What is still dropped at codegen is **class-method bodies**
(`Statement::Class` methods, built at IR-gen by `class_patterns`): neither visitor walks them
and they skip the render cleanup, so their `slot = local` stores reach `stmt_gen.rs` and go by
spelling. The census counts them apart (`in class method`: CoachRX 94 + 4 across, Equinox 76 +
1 slot/slot across). Equinox's 51 codegen pairs are all of this kind.

**Cleanup (`c2ed774`).** `cleanup_noise` keeps a local/local or param/local `x = x` that
`merge_is_safe` rejects (`unsafe_local_merges`, per body), and render names it apart. Fixture
`env/two_locals_one_spelling` (v98, v99): Sentry's `addBreadcrumb(crumb, maxBreadcrumbs)`
default printed `num = 100` over its argument, `c:100:100` for `c:5:5`.

| Census (drops / distinct pairs) | CoachRX 233 before | after | Equinox before | after |
|---|---|---|---|---|
| cleanup param/local | 115 / 114 | 93 / 92 | 115 / 111 | 72 / 71 |
| cleanup local/local | 12 / 12 | 9 / 9 | 11 / 11 | 9 / 9 |
| codegen slot/local | – / 89 | 211 / 82 | – / 51 | 125 / 51 |
| codegen slot/slot | – / 6 | 14 / 6 | – / 1 | 2 / 1 |
| locals named apart | – | 27 | – | 42 |
| kept merged (proved equivalent) | – | 70 | – | 0 |

"Before" is §6's census for codegen and the commit-1 run for cleanup (commit 1 left cleanup
alone). The codegen rows keep the equivalent merges and the class-method stores; their pair count is by
function, and a function rendered twice counts twice.

**Output.** Changed lines against snapshot `52e0d88239ba`: CoachRX 233 317, Equinox 367,
CoachRX 230 257, Expensify 1,435, Discord 465. Every hunk sampled is a kept store with its
two names apart: `_close(num, str)`'s defaults (`let num2 = 1000; if (typeof num ===
"number") num2 = num;`, where `num = 1000` overwrote the argument), React's
`findCurrentFiberUsingSlowPath` (`alternate3`), get-intrinsic's `getBaseIntrinsic` (`text2`),
the events module's `listener2`, `binaryToBase64`'s `uint8Array2`, Headers' `append(str)`.
Discord's React Native style attributes (F27, the §6 local/local `javaScriptFlagGetter`) were
all printed as one variable, so every attribute took the last default; the first eight
(`colorAttribute` to `backgroundRepeatAttribute`) now print as eight. The last four
(`transform`, `transformOrigin`, `fontVariant`, `aspectRatio`) still share the flag's own name
and come out wrong: no `x = x` store joins them, so the merge is not one of this step's.
Per-name undeclared on all five bundles: 0 new, 0 more, 0 fewer, 0 gone. Copies-called census
and output ratchets unchanged.

**Left for later.** Class-method bodies (above): the same check would apply once something
walks them. The `closure_N` slot/slot pairs: step 3 (the copy's names from its creator) or 5c.
The placeholders, as §6 says: step 4.

## 8. Step 3: the copy's names from its creator (2026-12-24)

**[code]** `pipeline/context/shared_bodies.rs`, `transforms/inline/captured.rs`,
`pipeline/context/rendering.rs`. Against snapshot `900055d8996c` (step 2's merge).

**What changed.**
- **No representative scope.** `shared_body_variants` read the family against one creation
  scope (`rep`, the one the stamps reached) and refused a family stamped with several ("reads
  several creation scopes"). Every creation scope of one compiled function has its layout, so
  a stamp on any of them is that function's slot. The read is now kept per slot index and per
  stamp, and each creator renames every stamp that is not its own scope to its own name for
  the slot (the same chain as before: the creator's one name, its parameter, the decided
  name, or unreadable); a stamp on the creator's own scope keeps the body's name, and the
  slot's other stamps take it. A family read on several scopes is restamped onto the creator's
  scope even where the names agree, since declarations go by stamp.
- **A copy's `let` of a creator's slot becomes the write.** A member stamped with another
  creator's scope was declared where it first wrote the slot, because nothing visible declared
  that scope (`let c3 = true` in the stall timer). In a copy, where the creator names the slot,
  the `let` becomes the assignment (a bare `let x;` goes). Not in the member that owns the
  stamped scope, nor in a family that creates itself (its members build the scope again for
  their own run: regenerator's `invoke`, an inlined recursive `prepareMenu`).
- **A member the creator also creates directly** reads the same copy (`start` creates the
  stall timer itself and through its progress callback); the timer is not a shared function of
  its own, since one of its creations is unplaced.
- **The creator's fill is kept** (`names_used_by_descendants_in`, W13, W16b and W17): a
  creator whose scope no member's stamp names saw its store as unread and dropped it (`obj2 =
  obj` in `startUploadTask`), so the copy read an undeclared name. Each creator keeps its names
  for the slot indices the family reads in any creation scope.
- **And declares it where the copy sees it** (`shared_family_reads`): the slot looked unread
  below, so it was declared at its first write, inside one branch (lodash `reject`'s
  `iterateeResult`). A block scope's slot written in a loop stays where it is declared.
- **Self-creating families read on several scopes keep the old refusal**: renaming them per
  stamp traded names in Discord (`notifyEventProcessors`'s `closure_2_2`, module 849).

**Acceptance.** `inlined_retry_stall` (from `wip/parent-cycles`, without its placement code):
`start`'s own stall timers write its `stalled` and cancel its own task, where feat/s3 printed
`let c3 = true` and an undeclared `obj2`; the error callback reads `start`'s `attempt` (it
declared its own). The run still fails, on the parent cycle: the retry arrow, created by the
callback that it creates, is hoisted by W16g to a declaration nothing renders, and the
callback's `delay` block is unplaced (KNOWN). In CoachRX 233 module 3033 the same:
`startUploadTask`'s timers write `c3` (`let c3 = true` before), and the error callback no
longer declares its own `timeout` and `uploadBytesResumableResult`.

| Against `900055d8996c` | Equinox | CoachRX 233 | CoachRX 230 | Expensify | Discord |
|---|---|---|---|---|---|
| undeclared references | 1,453 → 1,453 | 1,477 → 1,326 | 988 → 988 | 11,100 → 10,848 | 5,726 → 5,462 |
| per-name: new / more | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 |
| copies called | – | 33 of 123 → 35 of 127 | – | 98 of 384 → 100 of 381 | 344 of 752 → 350 of 757 |
| changed lines | 0 | 1,448 | 0 | 2,737 | 2,935 |

Samples of what went: d3's `continuous` reads its `domain`/`range` (was `closure_0` ×29,
`closure_1` ×10, CoachRX 4614); Discord 11423's control envelope is built where it was thrown
away (`user` ×18); Firebase's `UploadTask` (`obj5` ×18). Expensify's two "copies gone" (F42477,
F81097) are originals no longer counted; called rose.

**What is left.** `separate_copy_names` stays: one creator holding several copies still needs
their names apart, and that is not a representative choice. The rename chain stays as the way a
creator's name is found; what went is the representative. `param_name` and `plan_guarded`'s
fill are untouched (the census still drops their stores at the restamped merge). Self-creating
families read on several scopes: SC2b. The `closure_N` slot/slot pairs (§7) were not touched:
`separate_same_spelled_slot_stores` still leaves them, and renaming the slot side still leaks
into copies that take slot names by spelling where a creator never names the slot.

