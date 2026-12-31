# Log: closure model and naming

Finished work, most recent first, moved here from [STATUS.md](../../../STATUS.md) on 2026-12-31. Each entry is as it was
written then: "above", "below" and the numbers are of its own date.

## Settled: read, nothing to fix

- **A `let` read as `x()` or `x.y` that nothing sets:** the 13 left are right. lodash's `createHybrid` (10, two an app), URI.js and
  RTK's `removeAll` were inlined with an argument the app leaves out, and each read is behind a check of it.
- **A4e, cleanup:** closed 2026-12-29. Two passes were removed, the rest still do work and stay (IDENTITY_PLAN.md A4e).

## 2026-12-31

- **Locals named like an outer variable are apart before inlining** (`wip/names-apart-early`): inlining took the two for one and dropped a store.
  CoachRX 230's d3 scales (4622, 4624), Expensify's (6384) and its suggestion text in 11 languages, and flags or `null` checks in Discord 7444,
  8806 and 10566 are right again. A local keeps the outer name only where one variable prints the same (`merged_locals.rs`). 8 new rows accepted:
  3 count the tests of an array pattern, 2 are the same `getEnumType` calls inside a list, 3 are a repeated `self = this` no longer printed.
  17 rows went. Left: Expensify 911's default parameter prints in the body.

## 2026-12-30

- **Mattermost 3382's two undeclared names** (same branch): `let id` in both arms of an `if`, read only by a `delete`, and a pattern that dropped the
  variable its own target reads. The rows of 570 and `obj` in 3382 are the app's own test of a variable's first `undefined`. Fixture `names_read_by_targets`.
- **Modules of one name with ids over 32 bits** (`wip/esm-fixes`) were taken for one module, so a name read the wrong one: 93 names in
  Expensify, 35 in Rocket.Chat. An unused import beside `export *` from the same module is gone (359 in CoachRX 233).

## 2026-12-29

- **Reads nothing sets, and `x++` on a BigInt** (`wip/never-set`): an import named like a function of the module is numbered
  (`downloadAsync2`), where it stayed `closure_3` and a method read nothing (CoachRX 233's asset download, Sentry's
  `captureEnvelope`); a BigInt counts by `1n` (BlueWallet's descriptor checksum and curve code threw); `x--` prints `x - 1`.
- **A4e closed** (`wip/known-inline-gap`): two passes that changed nothing are gone; a v96 fixture for a redeclared `async` parameter;
  RxJS's `mergeInternals` inlined into itself is on the `KNOWN` list.
- **Two new apps, the rest** (`wip/two-apps-never`): a function that returns nothing is called again, or built again, from its
  inlined copies (RxJS's `retry`, `mergeInternals`, `combineLatest`, `timeout`; React's scheduler); a module read is not hidden by
  a local of the same name; a local does not take the name of a global the function reads (`self = self || globalThis.self` was
  dropped from 21 UMD headers in Equinox); a function made at several places finds its module through each creator. Both apps are
  in the full gate, with every row left read (`wip/two-apps-gate`).

## 2026-12-28

- **Two new apps, `tick` and three more** (`wip/two-apps-tick`): a self-creating function inlined into both arms of an `if`
  gets its factory; a slot named after a reserved word is told from a local of that name (`_else`); two variables of one name,
  one of them captured under an `if`, are told apart; a rebuilt helper is given the object it only stores into (React's hook
  caches, Sentry's `setCause`).
- **Two new apps, variables** (`wip/two-apps-vars`): what a shared function makes is declared above every creator; a scope and
  the slot it was saved in are one where two paths meet; a parameter is told apart from what a shared callback two levels down
  reads; a slot or local used as a JSX tag is named as a component; `Object.keys(module)` is not named after the module (the
  default export was overwritten); a slot is not named after a loop's variable stored in it later (valibot).
- **Two new apps, names** (`wip/two-apps-names`): a shared helper is declared in the module that makes its users, not in the
  global function; a module loaded again keeps its import's name (no `X_mod` and late local `X`).
- **A parameter that clashes** (`wip/param-names`) prints its name with a number (`event2`), not `arg0`.
- **The recount** (`wip/recount`, `--log slots=debug`) builds its lookups once: CoachRX 230 276 s to 28 s. A4b closed,
  A4d merged into A4e.
- **Variables read before they are set** (`wip/hidden-check`): `scripts/measure/hidden.mjs` counts them, and the gate
  has a limit on it. It found 41 modules that threw as they loaded (`let Icon; Icon.x; … Icon = Icon_mod;`,
  Equinox 22, Discord 16, Expensify 3), and caches hidden behind a `let` of the function that reads them
  (Discord 15424's bundled modules ran again on each call, Expensify 2362, htmlparser's text buffer, Discord 2015's
  callback). Two copies of a helper could take one name for their slots. Fixtures `helper_own_cache`, `lazy_modules`.
- **A loop's item and a slot holding `NaN`** (`wip/loop-item-nan`): `for (x of xs)` whose body stores `x` again
  printed a second `let x` in the body on v98 and v99, so the body read `undefined` (Expensify 7 loops, Discord 3).
  A captured variable set to `NaN` or `Infinity` took that as its name (`closestIndexTo`). Both were
  found by reading the `lost` lists. Fixtures `loop_item_reassigned`, `slot_holds_nan`.
- **A `var` a closure reads before it is set** (`wip/early-var`, `02eb618`) is declared above the call. Only what the called
  function reads itself counts, and calls known to defer are skipped.
- **A loop's variables stay in the loop** (`wip/loop-scope-names`, `1e8046a`) where the closure it makes is also made by
  another function: React DevTools' console override (Expensify 248) kept one method for all three. No row in the lists.
- **Nor is a captured local or `this`** (`wip/captured-locals`, `200978c`): a caught error is `error`, `this` is `_self`,
  the rest `obj`. A module's own variable, and one that walks the field (`sibling`), keep the name. Such names left:
  Equinox 49 to 11, CoachRX 233 80 to 27, CoachRX 230 31 to 16, Expensify 547 to 60, Discord 717 to 147, mostly imports
  and list walks.
- **A captured parameter is not named after a field read off it** (`wip/captured-params`, `11e7c13`): `channelId.channelId`
  is `obj.channelId`; Equinox 167 to 18, CoachRX 233 197 to 8, CoachRX 230 167 to 21, Expensify 278 to 25, Discord 655
  to 11. Those left that were read mostly walk a list (`sibling`).
- **The last rows that printed wrong code** (`wip/last-wrong-rows`): two classes of a module under one name (Discord
  4502); a helper made of a function that makes itself again (zustand's `toThenable`, Discord 4990; React Native's
  `Animated.parallel` is one helper, not five copies); a generator that never yields (Expensify's `_loop2`). Also a
  value lost by a copied function on v98 and v99, in none of the five apps. Fixtures `two_supers`, `to_thenable`,
  `never_yields`, `inlined_thunk_extra`.
- **Two variables under one name** (`e960ae7`, `wip/a4b-hidden-names`): a local that hides an outer variable, and
  variables sharing one `let`, take names of their own; a `for…of` that picks an item no longer overwrites it (wrong on
  v96, v98 and v99). 9 rows gone, 7 of them wrong. Fixtures `hidden_outer_thunk`, `hidden_outer_list`,
  `loop_local_beside_slot`.
- **A bundle inside a module** (`8f96282`, `wip/inner-module-exports`): its functions take `require` and `exports` from
  their own parameters, not the outer module's. About 205 functions: Discord 4790, 10939, Expensify 248, Equinox
  7844. 2 rows gone. Fixture `inner_bundle`.
- **Ten wrong names** (`wip/bad-rows`): a `catch` reads what its `try` set (Metro's `guardedLoadModule`, jQuery's
  `matchesSelector`); no `closure_unknown_N` left in Expensify 6959, 7875 and Discord 1947; joi's `Set` names itself; a
  copied block keeps its `try` (React's `shim$1()`, and React Native's `reportException`, which had lost a `finally`).

## 2026-12-27

- **A slot its creator reads** (`wip/inlined-copy-vars`): a factory takes `(value) => { selected = value; }`
  where the function only stores the slot (Expensify 2143, jQuery's `inspect`).
- **Variables nothing placed** (`wip/a4d-unplaced`): Discord 4790, 1351, 5966, Expensify 2471, CoachRX 233 1977
  and its `e`. On the way: React Navigation's group `options` lost (CoachRX 233, Expensify, Discord), a filter of
  a filter in d3's `timeInterval`, Redux Toolkit's `pause` always rejecting; spare `finally` copies not printed.
- **Closures made in a loop** (`wip/repeated-names`): each round has its own variable again (Redux's `bindActionCreators`).
- **The last `for-in` loops** (`wip/repeated-names`): over a global, and in generators; `__forInKeys` is 0 on all five apps.
- **Globals a module declares again** (`wip/repeated-names`) print as `globalThis.X`. 87 → 59 rows.
- **Helpers called above their definition** (`wip/early-closure-reads`): Discord 17334, 7 names. `early_calls.mjs` is in the gate.
- **Small fixes, second batch** (`wip/small-undeclared-2`): inlined calls inside copies put back, and six more. 112 → 87 rows.
- **Small fixes** (`wip/small-undeclared`): slots of one owner never share a name; Discord 17450 compiles. 131 → 112 rows.
- **An outer variable stored in one branch only** (`wip/conditional-stores`): d3-timer's list head. 134 → 131 rows.
- **Two more factories for functions that create themselves** (`wip/self-creating`): lodash's `merge`, `createHybrid`. 166 → 134 rows.
- **One name per slot over its shared bodies** (`wip/shared-slot-names`): Expensify 2471, 508 → 7 references. 173 → 166 rows.
- **Host globals** (`wip/host-globals`) and **captures from an enclosing block** (`wip/captured-in-blocks`): 211 → 173 rows.
- **A4d-i to iv, and most of v** (`wip/a4d-declarations`, `wip/a4d-writes`): 761 → 211 rows, out of order 617 → 500.

## 2026-12-26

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
- **Unplaced captures** (`969b57c`): functions shared by several creators are placed in every scope.

## 2026-12-25

- **Two variables of one name** (`wip/module-branch-values`, `wip/own-name-clash`): wrong-variable
  references 16,480 → 11,736. 25 rows accepted.

## 2026-12-24

- **Parameter names** (`wip/name-ranks`, `wip/param-names`): one order of evidence. BINDING_MODEL.md §9.
- **Wrong-variable check** (`wip/binding-check`).
- **BINDING_MODEL step 3** (`7fc1f52`).

## 2026-12-23 and earlier

- **BINDING_MODEL steps 1 and 2** (`93dedbe`, `900055d`), option (c) adopted (`0751829`); gate tooling (`6597808`).
- **Guarded copy** (`f653baf`) and **`item10010`** (`41dd734`).
- **Plan B:** B0, B1a–B1c, B3a steps 1–2, B2 (`0a6f095`).
- **IDENTITY_PLAN A3:** steps 1–3, 4.0–4d, 5a, 5a2, 5b; 5c rounds one and two.
- **SELF_CREATING_SHARED_PLAN:** SC0, SC2a, SC2c, SC3.
