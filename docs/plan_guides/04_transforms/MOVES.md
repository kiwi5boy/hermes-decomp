# Passes that move code, and the rule each one uses

Read on 2026-12-29 at `915ed9f`. A pass that puts a value elsewhere may only do so when nothing it passes can
change the value, and nothing it passes sees the value's effect. Each pass below decides that for itself.

## The rules in use

| Pass | Where | What it moves | Its rule | Holds? |
|---|---|---|---|---|
| Inliners (F7, W13) | `inline/eval_order.rs`, used by `inline/mod.rs`, `inline_named/` | a value read once, to its use | the full model: property reads and writes, captured slots, called code, order within the statement | yes |
| Chain access (F19) | `chain_access/mod.rs` | a property read, to its use | the model above, and `FreshObjects` for stores | yes |
| Literals moved down (W16i) | `objects/sink.rs` | a literal, to its last fill | the shared rule: `nature_of` for each statement it passes; not past one that may leave the list, nor past a function made there if anything runs before the last fill | yes |
| Object folds (F12) | `objects/mod.rs` | `o.a = v`, up into `o = {}` | stops at a call and at a register `v` reads; `Crossed` for what stays below | yes |
| Inner literals (W16i) | `objects/inner.rs` | a literal, or an object read for its method, into the store right after it | the full model (`mark_written_out`) | yes |
| Shape fills (F12, W16i) | `objects/slot_fills.rs` | `o[N] = v`, `o.a = v`, up into the literal | the same, and `passes_later`; a literal that moves down instead asks `lets_down` | yes |
| Property fold before JSX (W16a3, W16e) | `patterns/jsx/fold.rs` | `o.a = v`, up into the literal | the shared rule, through `Ran` (when each kind of thing was last done) and `passes_later` | yes |
| String joins (F9) | `data_flow/concat_propagate.rs` | `"a" + o.x`, into every later read | `copy_holds`: the full model, statement by statement | yes |
| Spread (F14) | `spread_rest.rs`, `spread_rest/named.rs` | a spread, up into the array | what it passes calls nothing. **That the iterator runs code is not seen** | **no** |
| Copy propagation (F3) | `propagate/mod.rs` | a copy, to its reads | calls and slot writes end it; values are bindings, not property reads | yes |
| Following stores (W16, W16i) | `inline/folding.rs` | stores that follow the literal directly | nothing in between, and `passes_later` for the properties already there | yes |
| Constant literals (F12) | `objects/inline_literals.rs` | a literal of constants and registers | nothing in it can change | yes |
| Babel array patterns | `destructuring/babel.rs` | `t[n]`, up to the helper's call | the array is new and nothing else reads it | yes |
| Put-back calls (W16j) | `call_originals/one_use.rs`, `uninline.rs` | an argument, or a copied stretch | `has_effect` and the bindings it reads | no sample fails (`env/moves_put_back`) |
| Creations (W16g) | `creation_factory/lowered.rs`, `hoist_closures.rs` | a function's creation | nothing on the way runs code | no sample fails (`env/moves_put_back`) |
| Private statics | `codegen/class_statics.rs` | a write, up into the class | passes only `C.prototype` reads | by reading |
| Imports, exports | `module_hoist/`, `codegen/esm_order.rs` | `require` to the top, exports down | by design; one a factory loads only in a `try` or behind a branch stays, and so does an export used while loading | read (STATUS.md, statement order) |

## The shared rule

`inline/eval_order.rs` holds it: what a value and a statement read, write and run (`Nature`), and whether two of them
may change places. Five ways to ask:

- `mark_written_out`: which waiting values a statement ends (the inliners);
- `Crossed`: a value goes up past statements that stay (`lets`), or a literal goes down past them (`lets_down`). A store
  into a literal nothing else has seen yet does not count. The two differ in one thing: a call may go down past the
  first store of a captured variable, never up;
- `copy_holds`: whether a copied value is still right in a statement, and after it;
- `passes_later`: whether a value put into an earlier property may pass the values of the later ones;
- `Ran`: the same question as `Crossed`, by step, for a pass that looks back over many statements.

Every pass that has the closure model gives the rule the captured variables a call may change (`may_change`); without
it (one function alone, `pipeline/mod.rs`) all of them count as changing.

One name can also stand for two values: a temporary, and a captured variable it was copied to or from.
`analysis/closure/apart/together.rs` keeps one name only while both hold the same value wherever either is read.

## What was wrong

`env/moves_keep_values` has 24 cases. Eight printed a wrong value on v96, v98 and v99, and one more on v96. One is left, and is on
the `KNOWN` list: `r = p.x; b = [...it]`, where the iterator itself changes `p.x` (`spreadRead`). Holding every property
read back from a spread opened hundreds of plain spreads in the apps (`items.push(...xs)`), so that is not done.

In the apps, the string joins were wrong: `s += "x"; return s`, with `s` used by a callback too, printed the join twice,
and so added `"x"` twice (`env/captured_text`; four places: Reanimated's `convertAnimationObjectToKeyframes` in Equinox 649 and Discord 1714, `encodeQR` in BlueWallet 2634, `LRUCache` in Discord 1457). The first
count, which read 42 joins past a call or store and found none wrong, missed it.

`env/moves_literals_down` (42 cases, 12 wrong before on v98 and v99, 10 on v96) and `env/copy_then_change` (28 cases, 10 wrong before, 9 on v96):
literals and copies that passed a call changing the captured variable they read, among them a save and restore whose
restore was gone. `env/moves_put_back` (16 cases): two wrong before, one on v96.

In the apps: React Native's image `srcset` reader (Equinox 374, BlueWallet 390, Rocket.Chat 376) set its flag to `false` for every
scale instead of only for `1x`, and React's scheduler (CoachRX 4470) compared the root after the call instead of before it.

A property read copied into a captured variable and read again later is read once (`env/read_once`): written out late, it
goes in front of the copy (`copy_reads` in `inline_named/block.rs`), where the read used to be printed twice.

## Next

The literals `d0ea51c` left open: one literal inside another, between two calls. They print the right values; what is left is how they read.
