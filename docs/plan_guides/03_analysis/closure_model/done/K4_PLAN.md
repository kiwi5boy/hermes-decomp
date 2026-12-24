# K4, staged — captures keep their identity to codegen

Status: **closed (2026-10-30); the open stages moved into [IDENTITY_PLAN.md](../IDENTITY_PLAN.md)
(plan A).** K4.0–K4.4 and K4.5.1–K4.5.2 shipped here.

> Compacted 2026-12-24. The full text (design notes, per-class tables, the K4.4b safety work)
> is in git at `f7a701d`: `git show f7a701d:docs/plan_guides/03_analysis/closure_model/K4_PLAN.md`.

Expanded phase K4 of [PLAN.md](../PLAN.md) ("carry `ClosureVar` to codegen") into shippable
stages after K1–K3 shipped and K4-small did not (PLAN.md C9, C10). Measured on Equinox 11.43.0
(v96).

## Where the open stages went

| K4 stage | Plan A | Note |
|---|---|---|
| K4.2b stamps walk environments | superseded by A2b | every access the scope graph placed is stamped from its recorded scope (Discord: 1,309,425 of 1,318,481 W6 stamps); the walk answers only the unplaced 9,056 |
| K4.5.3 inherit by stamp, K4.5.4 `capture_sync` by stamp | A3 step 5a | re-measured first, on A2b's stamps |
| K4.6 `rename_slot` | A3 step 5a | |
| K4.6b late renamers | A3 step 5a2 | |
| K4.R relocation checks | A3.0b | |
| K4.7 enforce I1/I2 | A4d2 | |
| K4.8 retire the spelling | A4d3 | |

## The problem and the design

After W6 a captured variable's identity (slot `S` of scope `O`) existed only as text, re-derived
from the spelling or from `ClosureContext.baked_captures`, which went stale as soon as a pass
renamed a body. Result: two variables printed as one (C9, `genMethod`), one variable printed as
two (C10, `resolveThenable`), and context and IR disagreeing about a slot's name.

Design: keep the name, attach the identity. `Binding::Variable(Var)` with
`Var { name, slot: Option<SlotRef> }`, `SlotRef { owner, slot }` (owner: function or
block-scope id). Invariants checked by `check_slot_identity`: **I1** one slot, one name;
**I2** two slots in one rendered scope, two names; **I3** declarations match ownership
(own slots declared, captures never declared, no declaration nothing reads).

## What shipped

- **K4.0** harness and baseline (`scripts/measure/`).
- **K4.1** `Var { name, slot }`, byte-identical (`ef4b771`).
- **K4.2** stamp at the bake in `resolve_closures`, byte-identical (`d3e5a9f`); stamp survival
  counted behind `RUST_LOG=slots=debug`.
- **K4.3** the identity checker, `analysis/closure/identity.rs`.
- **K4.4a** declare every own slot the body uses (I3 undeclared, 1,270 on Equinox, mostly module
  factories; the real defects were reads-before-writes and names spelled like an ancestor's slot).
- **K4.4b** never declare a capture (I3 306): the store stays an assignment; making that safe
  meant giving each such store a real binding instead of codegen's module-level text `let`.
- **K4.4c** drop declarations nothing reads as this binding (I3 217): hoisted `let x;` for
  own slots took names from stale lists.
- **K4.5.1** metro: one resolver, `phases::slot_write_target`, by stamp or by
  `ClosureContext::slot_owner` (block scopes included).
- **K4.5.2** W10, narrowed: phase 1 and `owner_var` by stamp when the spelling means one slot.
- K4.2b (stamps walk environments) was written and unit-tested but changed far too much on v98
  (Discord 58,875 lines, 16 more unparsable chunks); A2b replaced it.

## What K4.1–K4.3 measured (Equinox 11.43.0, v96)

Stamped references: 311,458 captures after W6, 161,779 at codegen; drops were artifacts
(W11a folds, inlining, hoisting moves captures to own). Identity violations:

| | end of naming | at codegen |
|---|---|---|
| I1 one slot, several names | 828 | 2,294 |
| I2 two slots, one name | 62 | 37 |
| I2 capture beside a local | 3,798 | 1,873 |
| I2 capture beside a parameter | — | 110 |
| I2 capture shadowed by an intermediate scope | 73 | 167 |
| I3 own slot undeclared | — | 1,270 |
| I3 capture declared as a local | — | 306 |
| I3 declaration nothing reads | — | 217 |

What it taught: I1 nearly triples between naming and codegen, so the late per-body renamers are
a source of their own (K4.6b, now A3 step 5a2). Risks that still apply to plan A: stamp loss
(a stage reading stamps must say what it does for an unstamped `Var`), I2 must be checked where
codegen places code, and resolvers interact (one per commit, each measured against the last).
