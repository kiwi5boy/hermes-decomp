# Impl plan — cycles in `parent_function`, and the Discord regression a fix caused

Status: **parked (2026-12-21).** Split out of IDENTITY_PLAN.md A3 step 5c, second round. A fix
was built and measured, and then dropped before commit because it broke Discord module 5745
(ts-pattern). This file records the problem, the attempt and why it failed, so the next attempt
starts from the evidence.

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
