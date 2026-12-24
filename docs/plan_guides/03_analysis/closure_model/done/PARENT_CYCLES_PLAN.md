# Impl plan — cycles in `parent_function`, and the Discord regression a fix caused

Status: **done, merged at `89eb505` (2026-12-24, `wip/parent-cycles2`).** §8 and §8.1: the
cycle break on BINDING_MODEL.md step 3, B2 calling a guarded whole-body copy by name, and the
retry printed at its site naming its own slots apart from its captures. `inlined_retry_stall`
and `inlined_retry_load` pass; no bundle gains an undeclared name. One older bug found here
was fixed after it (end of §8.1).

> Compacted 2026-12-24. The full text (the first attempt's evidence, five-form `handleUpload`
> experiments, per-module name lists) is in git at `f7a701d`:
> `git show f7a701d:docs/plan_guides/03_analysis/closure_model/PARENT_CYCLES_PLAN.md`.

## 1. The problem

`ClosureContext::parent_function` records the scope each function was created in. Functions
that create each other (hermesc inlining a helper that creates its caller: regenerator
callbacks, the self-creating families of SELF_CREATING_SHARED_PLAN.md) record each other, so
every walk up (`ancestors_of`, `ancestor_at`) loops and stops on `seen` without reaching an
outer scope: the capture is left unplaced. Measured after W6: CoachRX 15 unplaced captures,
Expensify 27 of 242; `handleUpload` cleared an undefined `timeout`, an `onTTFB` copy lost
`whenReady` and `metric`.

## 2. The first attempt (2026-12-21, dropped)

`set_parent` refused an edge that would close a cycle and kept the last acyclic creator. It
fixed the small bundles (unplaced CoachRX 129 → 114, Expensify 242 → 215). Kept from it: W16h
skips a handler passed to `new Proxy` (`module_hoist/lazy.rs`).

## 3. The regression

Discord consts written rose to 1 in module 5745 (ts-pattern). The chainable `optional` (F92276)
is a shared function with about 40 creators, including itself. The old cycles left it printed
per creator, which was right; `set_parent` picked one parent ending at the module factory, so
`optional` was hoisted to module level and its inlined `and`/`or`/`select` read the module's
`obj19` and wrote an undeclared `merged2`. Check kept for any attempt: Discord consts written 0,
module 5745 one `optional` per creator (now pinned by
`tspattern_optional_is_one_factory_per_function` in `env_model.rs`), Expensify module 863 keeps
its imports.

## 4. Decision

Dropped from the 5c second-round commit; the unplaced fixes went with it.

## 5. Options for a next attempt (as written 2026-12-21)

1. Refuse cycles only for a function with one outside creator (chosen, §7).
2. Leave `parent_function` alone and teach the walks to step out through a single outside
   creator.
3. Let Plan B's synthesized helpers (B3) and SC2b give these families a real home.

## 6. Fixtures

Five env fixtures model the families (v98, v99). State at `89eb505`:
`inlined_family_tspattern`, `inlined_family_array_optional` and `inlined_retry_async` pass
(B3a, SC2c's factories); **`inlined_self_node` and `inlined_mutual_pair` stay on KNOWN**: their
captures are unplaced because hermesc inlined `outer` into the top level, not because of the
cycle (Plan B B3a level two). Added later: `inlined_retry_stall` (§7–§8) and `inlined_retry_load`
(§8.1), both passing.

## 7. The second attempt (2026-12-23)

`ClosureContext::break_parent_cycles` (`analysis/closure/context/mod.rs`) runs once every parent
edge is in (after the context build and after `reanalyze_all`'s first pass). Each (creator,
scope) seen is recorded (`creators_seen`). A loop is left only when its members have exactly one
outside (member, creator, scope) and that member has no graph answer; the member takes that
scope as its parent. Several outside creators keep the loop (§3); one outside creator making
several members keeps it too (`mutual_recursive_inlined`, CoachRX `dropUndefinedKeys`). Unit
test `creators_of_each_other_with_one_outside_creator_leave_the_loop`.

Result then: Discord module 5745 unchanged; Expensify 863 loads modules through imports;
CoachRX `handleUpload`'s error callback reads `startUploadTask`'s own variables. Left: the
stall timer named against the retry copy's scope (`c32`, `uploadBytesResumableResult2`), because
`shared_body_variants` took the copy's scope as the family's `rep`. BINDING_MODEL.md step 3
removed `rep`.

## 8. Onto step 3 (2026-12-24, `wip/parent-cycles2`)

On `7fc1f52` (BINDING_MODEL step 3).
- `145acfa`: §7's cycle break, cherry-picked (was `ad3dd74`).
- `0df0154`: the outside creator's siblings leave the loop with the member; W16g leaves a loop
  member made at one site at that site (without it CoachRX gains `obj2` in module 3033).
- `30a43c7`, `b71996e`: **B2 named calls.** hermesc guards an inlined call with
  `if (typeof start !== "function") throw new TypeError(…)` and the copy is `start`'s whole body.
  When no original qualifies as a slice, one whose whole body is the copy and that is stored in a
  variable is tried whole; only a copy behind the guard on that variable is replaced, by a call
  through it, and the guard goes with the copy. Unguarded sites are not counted as copies.
  `inlined_retry_stall` passes (`start(attempt + 1, tmp3)`). CoachRX's own `startUploadTask` is
  rightly not called: hermesc folded its one real call into the body, so it ignores arguments.

The first measurement traded one name on Discord (module 1450 gained `closure_1`, lost
`f157107`); §8.1 fixed it.

### 8.1 The retry's naming (2026-12-24)

- `74db29f`, `c201cdc`: **own slots apart from captures** (`separate_own_slots_from_captures`,
  beside `separate_same_spelled_slot_stores`). A body reading an enclosing function's slot and one
  of its own slots under one spelling (I2 `TwoSlots`) renames the own one `{name}_{k}`. Only a
  slot of an enclosing function counts as a capture (without that limit Expensify's
  SequentialQueue `flush` gained `closure_0` ×3). `inlined_retry_load` passes.
- `683b823`, `329589d`: **a shared body inside a shared body.** Shared bodies are copied
  innermost first (`shared_order`), and each creator is pointed at its copies as they are made;
  a copy also declares what the functions it creates write (CoachRX module 1977's `const`).

Measured at `c201cdc` against snapshot `7fc1f5266c97`:

| | Undeclared | Copies called | Names |
|---|---|---|---|
| Equinox | 1,453 → 1,453 | 0 of 0 | unchanged |
| CoachRX 233 | 1,326 → 1,303 | 35 of 127 → 37 of 148 | 12 gone, none new |
| CoachRX 230 | 988 → 988 | 0 of 0 | unchanged |
| Expensify | 10,848 → 10,818 | 100 of 381 → 101 of 403 | 14 gone, none new |
| Discord | 5,462 → 5,431 | 350 of 757 → 351 of 758 | 16 gone, 2 fewer, none new |

New copies called: `handleEntries` in each bundle (a named call) and CoachRX's
`shopify_PlayerTs3`; totals also grow by guarded copies B2 still refuses (`callbackWrapper`,
0/18 and 0/21). Per-name lists lowered in `a76a86e`.

**Effects run twice (found here, predates the branch; fixed on `wip/b2-double-delete`).**
`find_slice_on` steps over a statement that touches no slot of the scope and feeds nothing, in
the original as in its copy. The two matched, the call ran the statement again, and the copy's
stayed in front of it (`map.delete(e.url); handle2(false, e)`). `with_stepped_effects` now brings
the original's stepped-over statements into its slice, with their feeders, when running them again
repeats an effect; a copy is compared with its own brought in, so they go with the call, or differ
and the copy stays. What repeats (`repeats_effect`): a dropped call or `new`, a store through a
member, a store into a scope that outlives the call (`n = n + 1`), `delete`, `throw`. What does
not: a statement that only computes a local, or fills a scope the function builds afresh on each
call (Discord's `defaultCommandBucketing`, module 11746, whose copy read an undeclared
`closure_0_2` while such stores counted). A getter or an effectful call behind a kept result is
still not seen. Fixtures `inlined_effect_between`, `inlined_store_between`; sample Discord 11746.
