# Passes that move code, and the rule each one uses

Read on 2026-12-29 at `915ed9f`. A pass that puts a value elsewhere may only do so when nothing it passes can
change the value, and nothing it passes sees the value's effect. Each pass below decides that for itself.

## The rules in use

| Pass | Where | What it moves | Its rule | Holds? |
|---|---|---|---|---|
| Inliners (F7, W13) | `inline/eval_order.rs`, used by `inline/mod.rs`, `inline_named.rs` | a value read once, to its use | the full model: property reads and writes, captured slots, called code, order within the statement | yes |
| Chain access (F19) | `chain_access/mod.rs` | a property read, to its use | the model above, and `FreshObjects` for stores | yes |
| Literals moved down (W16i) | `objects/sink.rs` | a literal, to its last fill | its own `Info`: writes, barriers, heap reads, fresh literals. Counts a captured slot's read as safe past a call | no sample fails |
| Object folds (F12) | `objects/mod.rs` | `o.a = v`, up into `o = {}` | stops at a call, and at a register `v` reads. **A store into another object is not seen** | **no** |
| Shape fills (F12, W16i) | `objects/slot_fills.rs` | `o[N] = v`, `o.a = v`, up into the literal | the same, and `Passed` for fills left below. **A store is not seen** | **no** |
| Property fold before JSX (W16a3, W16e) | `patterns/jsx/fold.rs` | `o.a = v`, up into the literal | its own `Seen`: variables, properties, effects. **A store is not an effect** | **no** |
| String joins (F9) | `data_flow/concat_propagate.rs` | `"a" + o.x`, into every later read | only the registers it reads. **No store, call or slot write ends it** | **no** |
| Spread (F14) | `spread_rest.rs`, `spread_rest/named.rs` | a spread, up into the array | what it passes calls nothing. **That the iterator runs code is not seen** | **no** |
| Copy propagation (F3) | `propagate/mod.rs` | a copy, to its reads | calls and slot writes end it; values are bindings, not property reads | yes |
| Following stores (W16, W16i) | `inline/folding.rs` | stores that follow the literal directly | nothing in between | yes |
| Constant literals (F12) | `objects/inline_literals.rs` | a literal of constants and registers | nothing in it can change | yes |
| Babel array patterns | `destructuring/babel.rs` | `t[n]`, up to the helper's call | the array is new and nothing else reads it | yes |
| Put-back calls (W16j) | `call_originals/one_use.rs`, `uninline.rs` | an argument, or a copied stretch | `has_effect` and the bindings it reads | not tested here |
| Creations (W16g) | `creation_factory/lowered.rs`, `hoist_closures.rs` | a function's creation | nothing on the way runs code | not tested here |
| Private statics | `codegen/class_statics.rs` | a write, up into the class | passes only `C.prototype` reads | by reading |
| Imports, exports | `module_hoist/`, `codegen/esm_order.rs` | `require` to the top, exports down | by design; an export used while loading stays | read (STATUS.md, statement order) |

## What fails

`env/moves_keep_values` has 24 cases, and is on the `KNOWN` list. Eight print a wrong value on v96, v98 and v99, and one more on v96:

- object folds and fills: `o = {}; p.x = 6; o.a = p.x` prints `{ a: p.x }` above the store (`fillAfterStore`, `litStoreBetween`,
  `litIndexStore`, `callFill`);
- string joins: `s = "b" + p.x; p.x = 11; return s` reads `p.x` after the store (`strStore`, `strStoreOnce`, `strCall`; on v96 `strSlotStore`);
- spread: `r = p.x; b = [...it]`, where the iterator changes `p.x` (`spreadRead`).

## In the apps

A temporary counter at each of these folds, but for the spread, ran on BlueWallet, Rocket.Chat, CoachRX 233 and Equinox. No case with a changed
value was found:

- string joins past a call or store: all 42 read; none touches the property;
- a fill that reads a property a named store before it sets: 2, both right;
- fills past an indexed store: 355, counted, not read. By their shape most fill another literal;
- a fill that reads another property than the named store sets: 134, counted, not read;
- a value with a call that moves past a store: 148, counted, not read.

Expensify and Discord are not measured.

## Next

1. Take `eval_order.rs`'s `Nature` out as the shared rule, with `FreshObjects`, and one question: may this value pass these statements?
2. One pass a commit: string joins, object folds and fills, the JSX fold, the spread; then the literals moved down.
   Each change in an app's output is a bug fixed or a rule too strict.
3. Close the literals `d0ea51c` left open with the same rule.
