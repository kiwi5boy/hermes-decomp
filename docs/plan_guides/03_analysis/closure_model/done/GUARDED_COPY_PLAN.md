# A copy whose scope is created inside the `if` its fill guards

Status: **done (2026-12-22), merged at `f653baf` (`4d63ff2`).** INLINED_HELPERS_PLAN.md B2 had
called 185 of Discord's 186 `dispatchOrResetSocket` copies; this was the one left.

> Compacted 2026-12-24. The full text (bytecode listing, unit-test notes) is in git at
> `f7a701d`: `git show f7a701d:docs/plan_guides/03_analysis/closure_model/GUARDED_COPY_PLAN.md`.

**The case.** Discord F146058: `const pinotReadyAction = getPinotReadyAction(data); if (null !=
pinotReadyAction) dispatchOrResetSocket(pinotReadyAction);`. hermesc inlines the helper and
creates and fills its scope inside the `if`. W6 names the slot after its filling local, W13
drops `pinotReadyAction = pinotReadyAction` as a self-assignment (by design a slot and a local
of one spelling are one variable), so the slot's write moved before the `if` and B2's
`region_on` saw fill + `if` as one stretch: "differs from the original".

**The fix** (`plan_guarded` in `call_originals.rs`): when the stretch is a fill and then an
`if` with no else whose then-branch holds every creation, and the test reads the filled slots
only through their values, plan the copy on `[slot = local (synthetic), ...then_body]`; the
fills before the `if` become plain locals (`Unslot`), and the edit applies to the then-branch.
Conditions: nothing between fill and `if`; the scope created only in the then-branch; the slot
written nowhere else. Output is the source's: `if (null != pinotReadyAction) {
dispatchOrResetSocket(pinotReadyAction); }`. Covers `x != null && helper(x)` with `x` a local.

**Fixture** `tests/fixtures/env/inlined_guarded_copy.js` (4 of 4 copies called at v98/v99, was
2 of 4); unit test `a_copy_guarded_by_its_filled_local_is_called_in_the_branch` (an `if` with
an else is still refused).

**Results:** Discord `dispatchOrResetSocket` 186 of 186, copies called 339 → 344, undeclared
unchanged (2,489); CoachRX 233 byte-identical. Note: `plan_guarded`'s synthetic fill is a
restamped-style merge; BINDING_MODEL.md steps 2–3 left it in place.
