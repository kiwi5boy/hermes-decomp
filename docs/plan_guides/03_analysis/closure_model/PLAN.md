# Impl plan — the closure / env-slot model

> **Current state and latest numbers: [STATUS.md](../../STATUS.md).** The figures below are history.

**Open here:** C10's remainder (the declaration pass refuses `closure_N$K`), and P1b, debug names in
the output, which waits on plan A. Both are at the end of their lists below.

Status: **K1, K2, K3 shipped (2026-10); K4 staged in [done/K4_PLAN.md](done/K4_PLAN.md), whose open
stages moved to [IDENTITY_PLAN.md](IDENTITY_PLAN.md) (plan A) on 2026-10-30.** The root plan of
this folder: it found the problem plans A and B work on.

> Compacted 2026-12-24. The full text (the naming ladder, §2 measurements, C9's probe, K4-small's
> six variants, §8's commands to re-derive every number) is in git at `f7a701d`:
> `git show f7a701d:docs/plan_guides/03_analysis/closure_model/PLAN.md`.

> **Ownership.** Split out of `../../01_read/unmodeled_regions/PLAN.md` P1b, which is blocked on
> it. *Owns* the decompiler's closure / environment-slot model: how a capture is represented,
> named and rendered. *Delegates* the debug section's format and emitting it to that plan.

## The finding

P1b ("put the recovered debug names in the decompiler") read as "the read side is coupled to the
write side". The coupling is elsewhere: one **structured** fact, "this value is environment slot
`S`, `L` levels up", was rendered into a **string** at once and then parsed back out at 25 sites
in 15 files. Debug info is one more producer with nowhere to plug in. The fix: **keep the slot
structured until codegen, and give a slot a name with a provenance instead of a name.**

## Findings (C1–C10)

- **C1** the debug slot→name map (`build_variable_map`, keyed by environment slot) is consumed
  as a register→name map by `rename_registers`. Stands; P1b's to fix.
- **C2** two spellings of one slot (`closure_5` vs `closure_0_5`). Fixed by K2.
- **C3** 33,651 placeholders excluded from naming by their spelling (`is_closure_name`). Fixed
  upstream (`8ab1537`).
- **C4** the parent chain derived twice (closure context vs debug scopes) and joined nowhere.
  Stands for P1b; the context side is now plan A's scope graph.
- **C5** `h` (does `F` create its own environment?) is measurable; the crate guessed it. Retired
  by K1's exact levels.
- **C6** `ClosureSlotValue` had no room for a better source of truth. K3's `SlotName { text,
  source }` / `NameSource`, as far as the code allowed.
- **C7** codegen has a context mechanism (`with_imports`, `with_inline_bodies`, …); the node
  carrying the slot was what was missing. Answered by `Var { name, slot }` (K4.1).
- **C8** the ordering constraints of `resolve_all_closures` are load-bearing and undertested.
  Plan A's identity guard checks them.
- **C9** two captured variables printed as one name (a function's own slot `N` and an enclosing
  slot `N` both `closure_N`). Fixed by allocation (K1/K2) for the paths found.
- **C10 the late renamers resolve by text — open in part.** Closed for W10/W11 (2026-12-21):
  context-only renames go through `rename_slots` (`carry_context_renames`, IDENTITY_PLAN.md 5c
  second round) and `is_closure_name` lets `closure_N$K` through (`resolveThenable`,
  `useAnimatedPropsLifecycleWithPrevNodeRef` correct). **Still open:** the declaration pass's
  env-slot test refuses the `$` form, which would make every `const closure_N$K` a `let`. Root
  cause recorded: `update_slot_variable` changes what the context calls a slot while the IR keeps
  the name it was baked with. K4-small (keep context and IR names together after each
  allocation) was tried in six variants; none was a clean win, and "pin only, once after naming"
  still changed 1,868 hunks, so agreement is not a local repair: it is K4 proper.

## Phases

- **K1** record `has_own_environment` (C5): shipped as exact levels; no bit needed.
- **K2** one spelling, one predicate (C2, C3): shipped; level ≥ 1 placeholders 7,796 → 374.
- **K3** `SlotName { text, source }` (C6): shipped as far as the code allows; `ir::placeholder`
  holds the spellings, the one parser and the predicates.
- **K4** carry the capture's identity to codegen (C7, C8): revised to `SlotRef` on `Var`, staged
  in done/K4_PLAN.md, open stages now plan A's (A3 step 5a, 5a2, A3.0b, A4d2, A4d3).
- **P1b, afterwards:** fix `variable_map_for_function`'s key space (C1), join the debug scope
  chain to the context (C4), insert one `SlotName` per named slot with `NameSource::Debug` as the
  top rung. Small payoff; waits on the closure model (STATUS.md).

Non-goals: changing which names are chosen (that is naming's, W10/W11/IPA); unparsable chunks
(the parse check's).
