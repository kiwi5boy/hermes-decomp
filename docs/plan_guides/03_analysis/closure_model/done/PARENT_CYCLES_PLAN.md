# Impl plan — cycles in `parent_function`, and the Discord regression a fix caused

Status: **on `wip/parent-cycles2`, not merged (2026-12-24): no name traded.** §8 has it: the
placement onto BINDING_MODEL.md step 3, B2 calling a guarded whole-body copy by name, and the
retry printed at its site naming its own slots apart from its captures (§8.1), make
`inlined_retry_stall` and `inlined_retry_load` pass; no bundle gains an undeclared name.
§7 is the second attempt: a loop is left only when its family is made from outside once. The first attempt (2026-12-21, §2–§4) was dropped before
commit because it broke Discord module 5745 (ts-pattern). This file records the problem, both
attempts and the evidence.

## 1. The problem

`ClosureContext::parent_function` records, for each function, the scope it was created in.
Functions that create each other each recorded the other as their parent. hermesc does this
when it inlines a helper that creates its caller (a regenerator's callbacks, the self-creating
families of SELF_CREATING_SHARED_PLAN.md). Every walk up the tree (`ancestors_of`,
`ancestor_at`) then goes round the pair and stops on its `seen` guard without reaching an
outer scope, so a capture read through that walk is left unplaced (`unplaced:` at
`slots=trace`).

Measured, after W6: CoachRX 2.1.233 had 15 unplaced captures from this, and Expensify 27 of
its 242. Both had visible effects:
- `handleUpload` clears an undefined local (`clearTimeout(timeout)`);
- an `onTTFB` copy does not read `whenReady` and `metric`.

## 2. The attempt

`set_parent(child, parent)` replaced the plain `parent_function.insert` in `record_parent` and
in walk.rs's slot-store path. It walked up from `parent` and refused the edge when the walk
reached `child`, meaning the edge would close a cycle. It parked the refused edge in
`pending_parents`, and retried it once another edge landed, for a child still without a parent.
Otherwise the edge was inserted as before, and the last acyclic creator won. It had a unit test,
`creators_of_each_other_make_no_cycle`.

It worked on the three small bundles:
- unplaced after W6 went from CoachRX 129 to 114 and Expensify 242 to 215;
- `handleUpload` and `onTTFB` were fixed;
- one new problem showed up and got its own fix, which stays: Expensify's Google GenAI
  module (863) lost two hoisted imports. A function the new parents placed in its module
  was a Proxy `get` trap, and W16h took it for a descriptor getter. W16h now skips a
  handler passed to `new Proxy` (`module_hoist/lazy.rs`, test
  `a_proxy_handlers_get_is_no_descriptor_getter`).

## 3. The regression

The Discord ratchet failed with consts written at 1, against a ceiling of 0. The write is in
module 5745, inside `array()`'s nested `optional`:

```js
let merged = Object.assign(obj5, obj2);
merged2 = merged;            // writes the module's `const merged2 = Object.assign(...)`
```

Its `and` / `or` / `select` callbacks read the module-level `const obj19` instead of their
own pattern object. The reads went from 9 to 29 across the module, and every matcher
(`startsWith`, `between`, …) got them.

**Cause.** ts-pattern's chainable `optional` (F92276) is a shared function with about 40
creators:
- the module factory F5746, seven times;
- `v`, `p`, `y`, `b`, `set`, `map`, `not`, `instanceOf`, `shape`;
- the string and number matchers;
- `optional` itself, F92276 creating F92276;
- the other `optional`, F92280, which creates itself and is created by `select`, F92281.

On HEAD the old insert left cycles through these. The walk found no single parent, and the
body was printed nested inside each creator with that creator's names, which is correct
output. With `set_parent` the self-edges and mutual edges were refused, and the parent kept
for F92276 was a chain ending at the module factory. So:
- `optional` was hoisted to module level (`function optional() {…}` at the top of the
  module, reading `closure_0_2`);
- the inlined `and` / `or` / `select` (F92277–F92279) resolved their creation-scope slot
  against F5746's scope, whose slot 0 is named `obj19`;
- the nested copy's store into its own slot resolved to the module's `merged2` with no
  declaration.

**Evidence.** Stage dumps of F35705 and F92280:
- the IR was right through W16h: `obj` and `merged` are slot+local, and the split store is
  `obj(slot) = obj(local)`, merged by W13;
- `merged2` and `obj19` appear in no stage and in no `slots` trace. They come from render
  resolving the slots through the wrong parent.

Rebuilt with only this change reverted (everything else of the 5c second round kept), the
Discord run gave:
- consts written 0;
- `fn2(obj19, arg0)` 9, the same as HEAD;
- `matcherType` 39, the same as HEAD (it was 7, with `optional` printed once at module
  level).

## 4. Decision

The change was dropped from the 5c second-round commit; `context/mod.rs` is back to HEAD, and
walk.rs inserts directly again. With it went the unplaced fixes in §2: CoachRX's 15,
Expensify's 27, `handleUpload` and `onTTFB`. The Proxy-handler fix stays, because it is
correct on its own.

## 5. A next attempt

The failure is a cycle refusal that picks one parent for a function with many outside
creators. For those functions, being unplaced is safer than a wrong placement, because the
shared-body machinery (S3.3, `shared_body_variants`) prints them per creator. Options, in
order of preference:

1. **Refuse cycles only for a function with one outside creator.** These are the
   regenerator pairs and the `handleUpload` and `onTTFB` cases. A function in
   `shared_creations` with more than one creation scope outside its own family keeps
   today's behaviour, and the walks stop on `seen`.
2. **Leave `parent_function` alone and teach the walks.** On reaching a cycle, step out
   through the family's single outside creator when it has one; otherwise stop, as now.
3. **Plan B.** INLINED_HELPERS_PLAN.md's synthesized helpers (B3) and SC2b give these
   families a real home. After that, their parents are the helper's and the question goes
   away.

**Check for any attempt:**
- the Discord ratchet (consts written 0);
- module 5745: `matcherType` stays at 39, `fn2(obj19, arg0)` at 9, and there is no
  `merged2 = merged;` without a `let`;
- the unplaced counts after W6 on the three small bundles;
- Expensify module 863 keeps its imports.

Discord takes about 50 minutes, so run it alone, without trace logging.

## 6. Fixtures

Five env fixtures (`tests/fixtures/env`, v98 and v99) model these families in small. Each is
decompiled, run under node and compared with what hvm prints. All five fail today and are on
`KNOWN`, with or without the parked fix, in different ways.

| Fixture | Today | With the parked fix |
|---|---|---|
| `inlined_family_tspattern`: ts-pattern's shape, an array chainable over an inlined `chainable` created at the top level | `tag2` undeclared | `closure_1_0` undeclared; `optional` hoisted to the top level |
| `inlined_family_array_optional`: the smallest self-creating family | a second `optional()` wraps the first's pattern (silently wrong) | the same |
| `inlined_self_node`: `node` inlined into its own `next` | `closure_unknown_0` | the same |
| `inlined_mutual_pair`: two functions creating each other, with one outside creator | `closure_unknown_0`, and a TDZ read of `c02` | the same |
| `inlined_retry_async`: `handleUpload`'s shape, an async retry starter inlined into its own error callback | the retry never stops (stack overflow) | the same |

`KNOWN` only notices a run that starts passing. To guard the regression itself,
`tspattern_optional_stays_one_copy_per_creator` (in `env_model.rs`) pins the form: the
ts-pattern fixture prints `function optional(` 7 times, once per creator. The parked fix prints
it twice, so the test fails in seconds where only a Discord run caught it before.

`inlined_mutual_pair` is the case the fix aimed at: one outside creator, captures left
unplaced. The parked fix does not make it pass either. It was hermesc inlining `outer` into the
top level, rather than the cycle, that left those captures unknown. 

A sample shaped on `handleUpload` (CoachRX), the fix's one visible win, was tried in five
forms, and none tells the two builds apart:
- top level, and kept out of the top level;
- with the starter kept as a function, and inlined;
- sync and async;
- plain and as a Metro module.

The async form fails on both builds and became the fifth fixture, `inlined_retry_async`.
hermesc inlines the starter into its own error callback, and the self-created callback reads
the outer copy's attempt, so the retry never stops. The sync form with a kept starter passes on
both. What `handleUpload` has beyond these is still unknown: its `try`, the stall timer, three
`task.on` callbacks and module-level imports. Option 1's positive case still lacks a fixture,
and CoachRX's `handleUpload` stays the reference.
Plan B's B3 lowers the count of 7 on purpose, with one helper for the family: update the test
then.

## 7. The second attempt (2026-12-23)

**What it does.** `ClosureContext::break_parent_cycles` (`analysis/closure/context/mod.rs`)
runs once every parent edge is in: after the context build's `analyze_function` loop
(`pipeline/ir_gen.rs`) and after `reanalyze_all`'s first pass, before its deferred stores
(`context/merge.rs`). `add_child` and walk.rs's slot-store path now record each
(creator, scope) they were given (`creators_seen`, not serialized). For each loop in
`parent_function`, the creators of its members are split into inside (a member, or a scope
whose walk up meets the loop) and outside. The loop is left only when there is exactly one
outside (member, creator, scope) and that member has no graph answer (`scope_parents`,
`shared_parents`): the member takes that scope as its parent. Anything else keeps the loop.

This is option 1 narrowed twice:
- **Several outside creators keep the loop** (ts-pattern's `optional`): §3's regression.
- **One outside creator making several members keeps it too.** The first build of option 1
  moved both `ok` and `fail` of the round-trip snippet `mutual_recursive_inlined` (SC3: `wire`
  inlined into both callbacks, each made by the other on a new block) to `main`, and the
  printed copy then read the other depth's block (`fail_of(closure_0$2)`): v98 and v99 failed.
  CoachRX's `dropUndefinedKeys` (`f31855` / `f31856`, each made by the other and by the
  function) was the same shape and read `items2` before it was set. Those families are each
  made on several scopes, and the per-creator factories place them.

Unit test: `creators_of_each_other_with_one_outside_creator_leave_the_loop` (one outside
creator: left; two outside creators: kept; one creator making both members: kept).

**Measured** (feat/s3 `eb5ca2a` against this):

| | Loops left | Unplaced (`slots=trace`) | Undeclared (per module) |
|---|---|---|---|
| CoachRX 2.1.233 | 1 (`handleUpload`'s `f48054`) | 115 -> 114: the one `cycle at` goes | 1,493 -> 1,493 |
| Expensify 9.5.14-3 | 2 (jQuery's `f109494`, `f67994`) | 209 -> 209: the 8 `cycle at` become `has no parent` | 11,166 -> 11,164 |
| Discord 350.8 | 3 | | 2,481 -> 2,474 (whole file; against an older feat/s3 output) |

- **Discord:** consts written 0. Module 5745 prints exactly as on feat/s3: `function
  optional(` 2, `matcherType` 7, `fn2(obj19, arg0)` 0. (§3's 39 and 9 are from before B3a,
  which gave ts-pattern's family SC2c's factory.)
- **Expensify module 863** (Google GenAI) now loads its modules through imports
  (`_mod807.buildMethodPath`), where feat/s3 printed `globalThis.__r(dependencyMap[6])`.
- **CoachRX `handleUpload`:** `f48054`, the upload's error callback, now reads
  `startUploadTask`'s own `timeout`, `uploadBytesResumableResult`, `attempt2` and `stalled`.
  feat/s3 declared `let timeout; let uploadBytesResumableResult;` inside it and read
  `c0` / `c3`, so the first upload error threw. The retry function `f48357` is printed where
  feat/s3 left `f48357` undeclared.

**What it leaves, and the next step.** Every member moved so far is also a shared function
(S3.3, class c of SC0: one outside scope), and its siblings, the other closures both
creators make (`f48052`, `f48053`, `f48055`, `f48355`), are now named against the copy's
scope: the stall timer in `startUploadTask` writes `c32` and reads
`uploadBytesResumableResult2`, the retry copy's names (CoachRX gains `c32` 2,
`uploadBytesResumableResult2` 2, `obj2` 1). feat/s3 printed that timer as `let c3 = true`, a
shadow that never set the flag. jQuery's `mightThrow` in Expensify reads the copy's `c02` the
same way (3). The loop placed the copy's scope, so `shared_body_variants` takes it as the
scope the family reads (`rep`) and the original creator's variant is not made. The fix
belongs there: with two creation scopes of one family, name the body against the outside
creator's scope, not whichever one the family's stamps reach.

## 8. Onto step 3 (2026-12-24, `wip/parent-cycles2`)

On feat/s3 `7fc1f52` (BINDING_MODEL.md step 3, which names each copy per creator stamp and so
took over 66baf57's `shared_bodies.rs` half).

**Commits.**
- `145acfa`: §7's `break_parent_cycles`, cherry-picked unchanged (ad3dd74).
- `0df0154`: what 66baf57 adds besides the naming: the outside creator's siblings leave the
  loop with the member, and W16g leaves a loop member made at one site, inside a member
  declared outside the loop, at that site.
- `30a43c7`, `b71996e`: **B2 named calls.** The fixture's last cause was the retry arrow's
  inlined copy of `start` passing `start`'s own error callback (`f11`) instead of one of its
  own, which would embed the arrow again: each retry read attempt 1. hermesc guards an inlined
  call with `if (typeof start !== "function") throw new TypeError(…)`, and the copy is
  `start`'s whole body. B2 refused `start` twice: it is created on a block, and its body has
  effects between its creations, which no slice allows. When no original qualifies as a
  slice, one whose whole body is the copy and that is stored into a variable is tried as a
  whole body (slots written twice are its body; an unread result is its effect), and only a
  copy behind the guard on that variable is replaced, by a call through the variable. The
  guard goes with the copy (the call throws the TypeError itself, after its arguments), and
  the copy must write the same outer variables. Unguarded sites of a named original are no
  copies of it (not counted).
- `inlined_retry_stall` passes, v98 and v99, and is off KNOWN: the retry prints
  `start(attempt + 1, tmp3)`.

**CoachRX's own `startUploadTask` is not called.** hermesc folded its one real call
(`startUploadTask(1, null)`) into its body (`const attempt2 = 1`), so it ignores its
arguments and the retry's copy differs (`attempt + 1`): B2 refuses it, rightly. The fixture's
`start` keeps its parameters.

**Measured** at `42d49f4` against snapshot `7fc1f5266c97` (feat/s3 `7fc1f52`):

| | Undeclared | Copies called | Names |
|---|---|---|---|
| Equinox | 1,453 → 1,453 | 0 of 0 | unchanged |
| CoachRX 233 | 1,326 → 1,321 | 35 of 127 → 37 of 148 | 5 gone (module 3033: `f48357`, `size`, `type`, `closure_3_6`, `closure_4_14`) |
| CoachRX 230 | 988 → 988 | 0 of 0 | unchanged |
| Expensify | 10,848 → 10,841 | 100 of 381 → 101 of 403 | 5 gone (863: `closure_1` ×3, `f98158`; 2143: `closure_2`, `closure_3`; 11847: `f106134`) |
| Discord | 5,462 → 5,449 | 350 of 757 → 351 of 758 | **1 new** (1450: `closure_1`), 8 gone, 1 fewer |

The new copies called are `handleEntries` in each of CoachRX, Expensify and Discord (a named
call, 1/1) and CoachRX's `shopify_PlayerTs3`; the totals also grow by the guarded copies of
named originals B2 still refuses (`callbackWrapper`, 0/18 and 0/21: the original's result is
not in the copy, or the copy has another output). Ratchets unchanged.

Per name, no bundle gains a name but Discord, where module 1450 (`ImageLoaderUtils.loadImage`) gains
`closure_1` ×1 and loses `f157107`. The retry `backoff.fail(...)` queues, a parent-cycle member
W16g now leaves at its site, prints; its copy of `onload`'s `forEach` callback reads `onload`'s
`size` as the unnamed `closure_1`. `inlined_retry_load` is that shape, small (on KNOWN): there the
printed retry names its own image `obj`, the name of the cache entry it reads, and reads its own
undefined image. Without W16g's at-site rule both fixtures still pass, but CoachRX then gains
`obj2` ×1 in module 3033: the rule is wanted, and what is left is naming the printed retry's
locals and its copies' reads apart from what it captures. A retry printed at its site was an
undeclared `fN` before this branch, so the cause predates it; the branch makes it visible.

### 8.1 The retry's naming (2026-12-24)

Two causes, one per fixture shape; both predate the branch, which made them visible by printing
the retry at its site.

- `74db29f`, `c201cdc`: **own slots apart from captures** (`separate_own_slots_from_captures`,
  after the transforms, beside `separate_same_spelled_slot_stores`). A body that reads a slot of
  an enclosing function and one of its own scopes' slots under one spelling (identity I2
  `TwoSlots`) declares the own one over the capture. hermesc's copy of `load` inside the retry
  gives the retry a block slot per local, spelled like the original's, while it reads
  `loadImage`'s slots by the same names: the retry's own image was `obj`, the cache entry's name,
  and `obj.backoff == null` read the image. The own slot takes `{name}_{k}` through
  `rename_slots`. Only a slot of an enclosing function counts as a capture: without that,
  Expensify's SequentialQueue `flush`, whose inlined `resolveIsReadyPromise()` reads the
  `resolve` of a sibling arrow (unreachable under any name), gained `closure_0` ×3 when `flush`'s
  own `closure_0` moved aside. `inlined_retry_load` passes, v98 and v99, and is off KNOWN.
- `683b823`, `329589d`: **a shared body inside a shared body.** Discord's `onload` is shared by
  `loadImage` and the retry and creates the `forEach` callback, itself shared by `onload` and
  `handleImageLoad` (hermesc inlined `handleImageLoad(false, size)` into `onload`). The retry's
  copy of `onload` copied the callback as named for `handleImageLoad`, reading `size` as
  `closure_1`. Shared bodies are now copied innermost first (`shared_order`: a shared body after
  those it creates and that do not create it back, else in id order), and each creator is
  pointed at its copies as they are made, so an outer copy copies the inner body's copy for its
  member. A copy also declares what the functions it creates write (`329589d`): CoachRX module
  1977's copied abort listener wrote a `const` the inner copy declared.

**Measured** at `c201cdc` against snapshot `7fc1f5266c97` (feat/s3 `7fc1f52`):

| | Undeclared | Copies called | Names |
|---|---|---|---|
| Equinox | 1,453 → 1,453 | 0 of 0 | unchanged |
| CoachRX 233 | 1,326 → 1,303 | 35 of 127 → 37 of 148 | 12 gone, none new |
| CoachRX 230 | 988 → 988 | 0 of 0 | unchanged |
| Expensify | 10,848 → 10,818 | 100 of 381 → 101 of 403 | 14 gone, none new |
| Discord | 5,462 → 5,431 | 350 of 757 → 351 of 758 | 16 gone, 2 fewer, none new |

Ratchets unchanged (consts written, raw machines, lost blocks, for-in). Discord module 1450's
retry prints `fn(c0, size)`; `f157107` is gone. Beyond §8's names, the nested copies clear
`iter2`/`closure_0$5` (CoachRX 177, Expensify 274, Discord 197 and 5122), `_storedError`/
`_storedError2` and `_mountSpan` (CoachRX orphan and 1239, Expensify 708 and 817), CoachRX
281's and Expensify 407's `closure_1$2` ×6, CoachRX 1979's `closure_0` ×2, Expensify 5619's
`closure_0`/`closure_1`/`closure_2$2`, and Discord's `sum` (12), `IMAGE_EDITOR` (10019) and one
`closure_0` (7271). Per-name lists lowered in `a76a86e`.

Seen while testing, not fixed: when B2 calls an original whose copy hermesc began before the
guard, a statement of the copy can stay before the call (`map.delete(e.url); handle2(false, e)`,
the delete run twice); feat/s3 prints the same.
