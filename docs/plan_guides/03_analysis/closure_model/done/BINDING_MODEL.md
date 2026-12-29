# Design pass: how names bind

> **Archived 2026-12-27.** Closed. The invariant (§1) is repeated in [../README.md](../README.md); what §7 and §9 left open, and step 5, are in
> [../IDENTITY_PLAN.md](../IDENTITY_PLAN.md).
> Figures below are history, each with its date or commit; current ones are in [STATUS.md](../../../STATUS.md).

Status: **adopted (2026-12-23): option (c), staged as in §5. Steps 1–3 done (merged at `93dedbe`,
`900055d`, `7fc1f52`); step 4 done, with 18 ratchet rows accepted: §9
([STATUS.md](../../../STATUS.md)).** A review, not a new plan: why the closure-naming fixes kept
producing new naming bugs, and what to do next. The stages themselves are IDENTITY_PLAN.md's
(A3 step 5b, A4).

> **Ownership.** *Owns* the invariant below and the choice in §4. *Delegates* the stages to
> IDENTITY_PLAN.md (A3 step 5b, A4), Plan B's naming to INLINED_HELPERS_PLAN.md B3b, and the
> parent cycles to PARENT_CYCLES_PLAN.md.

> Compacted 2026-12-24. The full text (`file:line` evidence at `f653baf`, full census samples)
> is in git at `f7a701d`: `git show f7a701d:docs/plan_guides/03_analysis/closure_model/BINDING_MODEL.md`.

## 1. The invariant

1. **Every name a function reads resolves to a declaration** in that function or in a scope
   that creates it, up the lexical chain to the module.
2. **Each binding has one identity**, and one identity prints under one name everywhere it is
   read. Two identities never print under one name where both are visible.

Undeclared names break part 1 (a `ReferenceError` at run time). Two variables merged under one
spelling break part 2, and nothing sees it: the output parses, runs and reads the wrong variable.
Every bug in §2 broke part 2 first, and part 1 only when the merge left a name undeclared.

## 2. What broke it (as of `f653baf`)

- **2.1 A variable is equal to its spelling.** `Var { name, slot, local }` compares, hashes and
  orders by `name` (`Var::identity()` exists but is opt-in). The merges went live at the drops of
  `x = x`: `cleanup_noise` (half identity-aware; `stamp_merged` makes a merge permanent) and
  codegen's `stmt_gen.rs`, which dropped by spelling alone. Evidence: `item10010` (`58eb7cb`,
  recovered after the fact by `param_name`), the guarded copy (`4d63ff2`, `plan_guarded`'s
  synthetic fill), Discord's `_fireSurveyAction`.
- **2.2 Shared bodies renamed per creator, by spelling.** `shared_body_variants` named the body
  against one creation scope, `rep`, then renamed each other creator's copy through a chain of
  guesses (the creator's one name; two names: unreadable; the filling parameter; the context's
  name). Evidence: `item10010`; `c32`, `uploadBytesResumableResult2` and `c02` on
  `wip/parent-cycles` (placement moved `rep`, so names moved). **Removed by step 3 (§8).**
- **2.3 The slot named after its filler (W6), then the fill dropped (W13).** Good evidence, but
  combined with 2.1 the fill became `x = x` and disappeared (the guarded copy).
- **2.4 Placeholder names passed along as real names.** For-of names the loop variable
  `item{register}`; IPA's `is_generic_name` doesn't reject `item` + digits, so `item10010` became
  `mergeVoiceState`'s parameter across the call graph. IPA also names a parameter after the key
  it's placed under (`{ guildId: arg1 }`). Treating `itemNNNNN` as generic (tried on `58eb7cb`)
  gave `userId`, worse. There's no rank between a placeholder, a weak guess and a name with
  evidence: `NameSource` ranks slots; parameters and locals have none. **Step 4.**
- **2.5 Parent placement decides names.** `allocate_slot_names` orders scopes by
  `ancestors_of` depth, so moving a parent edge changed allocation order, taken names, and
  (through `rep`) which creator a shared body was named against. Evidence: the first parent-cycles
  attempt broke Discord module 5745; A2d's attempt to drop the representative parent took
  Expensify I2 1,320 → 2,114.
- **2.6 The common shape.** Each fix answered "what is this called here?" by reading spellings an
  earlier pass merged, or by choosing a representative. Right for the case at hand, it moved
  names for every other case reading the same spelling. The merge underneath was the cause.

## 3. IDENTITY_PLAN.md: what it proposed, what is done

Proposed: every access names its scope, every variable has an identity from creation to codegen,
and names are chosen once, at the end. At `f7a701d`: A0, A1, A3 steps 1–5a2 done; A3 step 5b done
except `separate_copy_names` (step 3 here); A2c3, A2d, A3 step 5c and A4 open. Identities exist
on nearly every `Var` by codegen; what remains is that **naming doesn't use them**. A4 does.

## 4. Options

- **(a) Keep patching, with the per-name gate as a safety net.** Low risk per fix, high in total:
  the gate catches undeclared names, not silent merges, and §2's mechanisms stay.
- **(b) A4 as written.** Candidates per identity (`NameSource` rank), one allocator per scope
  after the shared copies exist, declarations from writes per identity, IDENTITY_PLAN.md §1's
  patches deleted. Large churn: names change across whole bundles; a `Var` without identity
  falls back to its spelling; the allocator is whole-program.
- **(c) Identity at the merge points first, then A4.** Keep today's passes; make the three
  places that merge by spelling ask for identity: (1) the drops keep a store between two
  identities and split the names; (2) a copy's names come from the creator's own `Var`s carrying
  the `SlotRef`, not from `rep`; (3) parameters and locals get a rank (placeholder < key guess <
  call-site name < debug name; a weaker name never replaces a stronger one, a placeholder never
  spreads). Then A4a in shadow. Each step small, measurable and revertible; the patches stay
  until A4.

## 5. Recommendation (adopted)

**(c), leading into (b).** Stop adding case fixes to the copy machinery; land the per-name gate
first (done 2026-12-23, docs/GATES.md).

1. **Census of `x = x` drops by identity** (log only). **Done, §6.**
2. **Stop dropping a store between two identities**; split the names, one site per commit, with
   the per-name gate and the round trip as the check. Fixtures `inlined_guarded_copy` and
   `shared_body_param_slot` keep passing; add one with two locals of one spelling copied into
   each other. **Done, §7** (fixture `two_locals_one_spelling`).
3. **The copy's names from the creator's stamps**; closes A3 step 5b. Acceptance: the stall
   timer named against `startUploadTask`'s own scope. **Done, §8** (`separate_copy_names` stays).
4. **Name ranks for parameters and locals.** Placeholders stop spreading: `item10010` becomes a
   parameter named from evidence or left generic. Acceptance: `mergeVoiceState` gets neither
   `item10010` nor `userId` unless the evidence supports it. **Merge condition:** no new or
   raised row in the wrong-variable ratchet on any of the five bundles
   (now `scripts/build/bad_variables.sh`, docs/GATES.md). This step renames parameters and locals
   everywhere, and a name that lands on another variable in scope is one the undeclared-name
   ratchet cannot see. **Done, with 18 rows accepted by the user: §9.**
5. **A4a shadow allocator.** Read its difference counts by class before deciding whether
   A4b–A4e go ahead as written or are re-planned. **Open.**

Steps 1–4 are each one branch in the closure-naming subsystem, so one at a time.

## 6. Step 1 census (2026-12-23, merged at `93dedbe`)

`ir/drop_census.rs`, hooked at the four drop points (cleanup's `x = x` / `let x = x`, codegen's
`let x = x` / `x = x`); `RUST_LOG=binding=debug` with `--no-cache`. Counts a dropped store by
site and kind (`slot`, `reg`, `param`, `made`, `none`; ` across` when the sides belong to
different functions). Cleanup's `slot = local` drops split into `restamped` (a merge on purpose)
and plain. Output byte-identical. Distinct pairs, against `52e0d88239ba`:

| Site | Group | Equinox | CoachRX 233 | Expensify | Discord* |
|---|---|---|---|---|---|
| cleanup, restamped | slot/local | 18,003 | 9,643 | 32,638 | 40,311 (all slot/local) |
| cleanup, restamped | slot/local across | 2,014 | 291 | 3,330 | 1,200 (all across) |
| cleanup | param/slot | 9,545 | 2,327 | 17,493 | 30,795 |
| cleanup | slot/local, only read | 800 | 688 | 962 | in the 40,311 |
| cleanup | slot/local across, only read | 1 | 1 | 3 | in the 1,200 |
| cleanup | param/local | 111 | 114 | 305 | 280 |
| cleanup | local/local | 11 | 12 | 11 | 36 |
| codegen | slot/local | 51 | 89 | 126 | 172 |
| codegen | slot/slot (incl. across) | 1 | 6 | 15 | 19 |

\* Discord ran before the restamped split.

What each kind is: **restamped and param/slot** (30k–70k a bundle) are how hermesc captures a
variable (`require = arg1`); printing them as one is right, and step 2 must not split them.
**Slot/local only read** is mostly a class's inner binding: benign. **Across, only read** (1–3)
are placeholders (`item10007`, `key10003`): step 4. **Param/local** and **local/local** are the
silent merges step 2 targets. **Codegen slot/local** is mostly a block scope filled once per
entry from its function's local (`self` in per-iteration scopes). **Codegen slot/slot** are two
environments' slots both named `closure_N`: the store between them is lost at render.

About 200–250 distinct pairs a bundle are worth stopping, against 30k–70k merges on purpose.

## 7. Step 2 result (2026-12-23, merged at `900055d`)

`40bc560` (codegen) and `c2ed774` (cleanup); new module `transforms/inline/same_spelling.rs`.

**The rule.** A store `x = x` between two identities of one spelling is dropped only when
printing the two as one variable reads the same as the bytecode (`merge_is_safe`, by statement
order, a loop making each event follow the other): the target isn't read before the first store;
after another write of the target the value isn't read again (a slot takes no such write); the
value isn't written after the first store, or in a loop around one, unless the target is a local
not read after that write. Otherwise the store is kept and render names the function's own local
apart (`split_same_spelled_locals`: `value2`, `arr2_2`). **The local side is renamed, never the
slot**: renaming a slot leaked into shared-body and inlined copies, which take slot names by
spelling (CoachRX `obj2_2`, `obj2_3` undeclared). Slot/slot pairs go through
`separate_same_spelled_slot_stores`, which on all four bundles leaves every `closure_N` pair. (Removed 2026-12-29: it
changed nothing in any app.)

Census after (CoachRX 233 / Equinox): cleanup param/local 114 → 92 / 111 → 71 pairs; locals named
apart 27 / 42; merges proved equivalent and kept 70 / 0. Changed lines against `52e0d88239ba`:
CoachRX 233 317, Equinox 367, CoachRX 230 257, Expensify 1,435, Discord 465; every hunk sampled a
kept store with its two names apart (`_close(num, str)`'s `let num2 = 1000; if (typeof num ===
"number") num2 = num;`). Per-name undeclared: 0 new, 0 gone on all five.

**Left (open in STATUS.md):**
- **Class-method bodies** (`Statement::Class` methods, built at IR generation by
  `class_patterns`): no visitor walks them and they skip the render cleanup, so their stores
  still drop by spelling (census `in class method`; all of Equinox's 51 codegen pairs).
- **`closure_N` slot/slot pairs:** untouched by steps 2 and 3.
- **Discord's style attributes** (F27): the first eight now print apart; `transform`,
  `transformOrigin`, `fontVariant`, `aspectRatio` still share the flag's name, with no `x = x`
  store joining them: a different merge.

## 8. Step 3: the copy's names from its creator (2026-12-24, merged at `7fc1f52`)

`pipeline/context/shared_bodies.rs`, `transforms/inline/captured.rs`,
`pipeline/context/rendering.rs`. Against snapshot `900055d8996c`.

- **No representative scope.** The family's reads are kept per slot index and per stamp; each
  creator renames every stamp that isn't its own scope to its own name for the slot (the same
  chain: its one name, its parameter, the decided name, or unreadable). A family read on several
  scopes is restamped onto the creator's scope.
- **A copy's `let` of a creator's slot becomes the write** (`let c3 = true` → `c3 = true`); not in
  the member that owns the stamped scope, nor in a self-creating family.
- **A member the creator also creates directly** reads the same copy.
- **The creator's fill is kept** (W13, W16b, W17 had dropped it as unread) **and declared where
  the copy sees it** (`shared_family_reads`); a block scope's slot written in a loop stays put.
- **Self-creating families read on several scopes keep the old refusal** (per-stamp renaming
  traded names in Discord's `notifyEventProcessors`, module 849): SC2b.

| Against `900055d8996c` | Equinox | CoachRX 233 | CoachRX 230 | Expensify | Discord |
|---|---|---|---|---|---|
| undeclared references | 1,453 → 1,453 | 1,477 → 1,326 | 988 → 988 | 11,100 → 10,848 | 5,726 → 5,462 |
| per-name: new / more | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 |
| copies called | – | 33 of 123 → 35 of 127 | – | 98 of 384 → 100 of 381 | 344 of 752 → 350 of 757 |

`inlined_retry_stall`'s naming half passed here; its placement half came with
PARENT_CYCLES_PLAN.md §8. **Left:** `separate_copy_names` (one creator holding several
copies needs their names apart; not a representative choice); the rename chain stays as the way
a creator's name is found; `param_name` and `plan_guarded`'s fill are untouched; the `closure_N`
slot/slot pairs.

## 9. Step 4: ranks for parameter names (2026-12-24, merged)

`analysis/ipa/rank.rs` holds the order; `inference.rs` votes, `mod.rs` spreads over the links.

**The ranks**, weakest first: callback role, constant argument, body type, vague key (`current`,
`value`, or two different keys), error text, shape, call result, call argument, key. The strongest
source wins; among equals, the most frequent name.

- **Key is above call argument**, the reverse of the order first proposed. Of about 90 sampled
  parameters where the two differ, the key read better in about 28, the call site's name in
  about 5, the rest were even (`product_type` / `productType`, `items10` / `activeOffsetYStart`).
- **Not evidence, because it names another value:** a member read off the parameter
  (`p.userId`), a key holding something made of it (`{ id: p.id }`), the object of a passed
  member (`f(match[1])`).
- **No names at all:** loop placeholders (`item10010`, `ir/placeholder.rs` `is_loop_var`), the
  language's builtins, and a global object passed as an argument (`f(window)`).
- **Spreading.** Callback roles, constants and vague keys stay where they are. A call site's name
  goes down to the functions the parameter is passed to; it goes back up to other callers only
  where at least two call sites agree and none differs. One caller's word had reached all the
  others (`printFilteredSchema(queryType)`, `startProfileForSpan(ImageFilter)`).
- **One name, one variable.** Two parameters of a function never get one name
  (`number_repeated_names`). At render a parameter takes `arg<i>`, by identity, when a capture has
  its name (also one read only by a function inlined there), when a slot of the name is not its
  copy, or when a variable of the name is written before the parameter is last read
  (`separate_params_from_captures`, `params_held_by_locals`, `params_held_by_slots`). A shared
  body moves its own parameter aside for the creator's parameter it reads (Discord 6057), and a
  function's placeholder slots avoid those of its blocks built on an outer environment
  (`allocate_slot_names`, Discord 6139). Fixtures `param_names_apart`, `param_reassigned_captured`.

`mergeVoiceState(guildId, item10010)` prints as `mergeVoiceState(guildId, arg1)`: its callers pass
a for-of variable nothing named, and `userId` is only read off it.

Names are counted against `a9572db`, before `feat/s3` was merged in; the rest at `338cdca`
against the lists of `a13ddb8`.

| | Equinox | CoachRX 233 | CoachRX 230 | Expensify | Discord |
|---|---|---|---|---|---|
| parameters named | 32,101 → 21,871 | 20,567 → 14,246 | 25,391 → 15,593 | 62,413 → 43,637 | 74,486 → 46,920 |
| named after a placeholder | 71 → 0 | 82 → 0 | 87 → 0 | 262 → 0 | 245 → 0 |
| same name / another / now generic | 17,685 / 4,157 / 10,259 | 11,900 / 2,291 / 6,376 | 13,405 / 2,143 / 9,843 | 32,047 / 11,503 / 18,863 | 38,434 / 8,407 / 27,645 |
| of the generic: named after another value | 8,931 | 4,919 | 8,526 | 16,854 | 25,647 |
| undeclared references | 1,453 → 1,452 | 1,301 → 1,292 | 988 → 988 | 10,812 → 10,777 | 5,412 → 5,330 |
| wrong variables, rows | 463 → 353 | 952 → 891 | 281 → 211 | 938 → 750 | 1,238 → 1,109 |
| wrong variables, references | 1,593 → 1,164 | 4,476 → 4,290 | 934 → 738 | 7,740 → 7,016 | 4,847 → 4,316 |
| references with no identity | 0, same | 1,181, same | 0, same | 730, same | 2,687, same |
| copies called | – | 36 of 146, same | – | 100 of 401, same | 350 of 757, same |

**Rows the ratchets report.** Paired by function and variable where the row has them.

| Bundle, module | Before | After | What it is |
|---|---|---|---|
| Equinox 7960 | undeclared `_constructor_name_` 30 | undeclared `arg1` 30 | not a fault: the function's own parameter, renamed. The function holds a direct `eval()`, where eslint-scope resolves nothing |
| CoachRX 233 1026, 230 958; Expensify 2706 | undeclared `arg0` 2 | undeclared `result` 2 | the same |
| Expensify 309 | – | undeclared `arg0` 2 | the same; the old name was not on the list |
| CoachRX 233 952 | undeclared `closure_0` 9, `set2` 8; wrong `set` 2 | undeclared `gesture` 9, `closure_1` 2; wrong `set` 8 | the same 19 reads of three captures, in an arrow lifted out of its function |
| Discord 902 | undeclared `tags2` 30; wrong `tags` 10 | wrong `closure_1` 30; undeclared `closure_0_2` 10 | the same 40 reads, in copies of `mergeOptions` whose captures are not placed |
| Expensify 1032 | undeclared `tags2` 30 | wrong `closure_1` 30 | the same |
| Discord 1351, 1696 | undeclared `message` 1, `current22` 3 | undeclared `closure_0` 1, `closure_2$2` 3 | the same reads |
| Expensify 248 | wrong `window` 14 (`param<-global`) | undeclared `window` 72 → 86 | repaired: two parameters called `window` hid the global, which the list counts as undeclared |
| Expensify 3388 | wrong `name` 1 (`param<-capture`) | undeclared `name` 1 | the same read; a parameter of the name had caught it |
| Expensify 8476 | wrong `enter` 7 (`param<-slot`) | wrong `enter` 1 (`local<-local`) | repaired: `typeof enter` tested the default, not the caller's option. The one left is a register checked just before it is stored |
| Equinox 5240, Expensify 8570 | – | wrong `sum` 32, 30 (`local<-local`) | the text of the body is the same line for line; the parameter was `sum` too, now `let sum; sum = arg2`. The check did not report the merge under a parameter |

No row is a read that was right before. The merge condition counts them; the user accepted these 18 (2026-12-24).
In 1032 and 902 reads leave the undeclared list for the other one, so 60 of the undeclared drop is
not a fix.

**Left:**
- Correct names lost with the wrong ones when one caller's word stopped going up:
  `useQuery(…, queryClient)`, lodash's `predicate`, semver's `options`.
- A captured parameter's slot keeps its own guess from a member read, which now shows
  (`const channelId = arg1; channelId.channelId`): Equinox 100 → 155 copies, CoachRX 233
  125 → 192, CoachRX 230 75 → 147, Expensify 193 → 265, Discord 459 → 639 (at `7f8c120`). Slot
  names have their own ranks (`NameSource`), which this step did not touch.

**Follow-up: the good names that went** (2026-12-24, `wip/param-names`). The census does not show
that these ~8,100 stood for another value. Counted by the rule that dropped each, on a build of
`aa48ce5` with a switch per rule:

| Dropped by | Equinox | CoachRX 233 | CoachRX 230 | Expensify | Discord |
|---|---|---|---|---|---|
| one caller's word not going back up | 947 | 1,261 | 966 | 1,482 | 1,528 |
| a weak source no longer passed on | 115 | 42 | 93 | 115 | 95 |
| another value's name (receiver, derived link, loose shape) | 137 | 60 | 115 | 137 | 105 |
| placeholder, builtin, global | 79 | 60 | 81 | 200 | 182 |
| two rules or more | 50 | 34 | 62 | 75 | 88 |
| all | 1,328 | 1,457 | 1,317 | 2,009 | 1,998 |

- **34 of 200 read were good (17%):** 16 of 60 for one caller's word, 11 of 40 for weak sources,
  1 of 40 for another value's name, 3 of 30 for each of the last two.
- **"Named after another value" holds:** none wrong in 90 rows read under that label.
- **`exports` was no loss.** 698 of CoachRX 233's are `exports` on module factories, which take it
  from the factory's roles after the vote (`pipeline/context/naming.rs`, W8). The `exports` that left
  the output were on other functions, and wrong: that bundle has one function called
  `defineProperty`, so 16,504 calls of `Object.defineProperty` were taken for calls of it
  (STATUS.md has the row).

**Brought back:** one caller's word, or a weak source's, goes up where the called function's own name
has it as whole words (`ipa/callee_words.rs`): `useQueryClient(p)`, `getInputForChannelId(p)`. Not
what the function returns (`getRootSpan(p)`), nor builtins and vague words. It fills only empty
places, after every other source.

| | Equinox | CoachRX 233 | CoachRX 230 | Expensify | Discord |
|---|---|---|---|---|---|
| parameters printing a new name | 57 | 18 | 30 | 163 | 188 |
| of them in the group above | 37 | 12 | 18 | 108 | 109 |

Of 50 read, 49 good.

**Tried and dropped:** one caller's word going up when it came from an object key. 23 of 50 good:
one caller's `{ message: p }` named every other caller of `isBuiltin`. Asking two callers to agree
on the key left 10 names over the five bundles.

About 1,200 good names, by estimate from the sample, stay lost: nothing tried tells them from the
wrong ones. Two called functions agreeing did not (`applyResult`), and a function with a single
caller is rare here (67 cases).

**A source beside the callers: what a builtin documents** (`ipa/builtin_signatures.rs`, names from
MDN). `setTimeout(p, q)` makes `p` a `callback` and `q` a `delay`. Only for functions read off the
global object, so a local of the name does not count.

| | Equinox | CoachRX 233 | CoachRX 230 | Expensify | Discord |
|---|---|---|---|---|---|
| `argN` or a type word to a name | 312 | 155 | 150 | 313 | 592 |
| a callback's `item` to `key` | 241 | 948 | 911 | 797 | 19 |

- **Read:** 44 of 50 of the first row good, 20 of 20 of the second (Babel's re-export loops). Both
  wrong ones were `Object.create(proto)`, which named the base class in inheritance helpers, 27 of
  its 27 names; it left the table.
- **Lowest rank, and last.** It is given at the end of naming (W11e2). Given during IPA it blocked the
  object keys nested functions store the parameter under (`canvas` became `target`).
- **No name** where the documented one is vague (`JSON.stringify(value)`, `Object.keys(obj)`), where
  two builtins differ, or where some body reads a global of that name.
- **Hermes's private builtins are left out:** the parameters passed to them are parts of a template
  (`HermesInternal.concat`) or the source of a spread or rest, which name nothing.

**Clashes are not in these counts.** The census is taken before render, where a parameter gives its
name up to a capture, local or slot. Parameters that lost a name they printed at `a9572db`: Equinox 55,
CoachRX 233 50, CoachRX 230 37; Expensify at most 123 and Discord at most 128 (clashes that were
there before are not taken off). Most are with a local. They wait for A4c, whose allocator can take
the next candidate or rename the other variable (IDENTITY_PLAN.md A4).
