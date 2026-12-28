# Open part — generators, async functions and structuring

> **State and latest numbers: [STATUS.md](../STATUS.md).** The full plan, with G0 to G3 and what each
> measured, is [done/GENERATOR_LIFT_PLAN.md](done/GENERATOR_LIFT_PLAN.md); the v96 stages L3 and L4 are
> in [done/LATER_FIXES_PLAN.md](done/LATER_FIXES_PLAN.md). Stage names are the same.

> **Ownership.** *Owns* turning generator and async machines back into `function*` and
> `async function`, and the structure recovery it shares with them. *Delegates* names to
> [plan A](../03_analysis/closure_model/IDENTITY_PLAN.md).

No machine is left raw by the ratchet's count on any of the five apps.

## Wrong output

- **v96: `.return()` skips the `finally` around a `for...of`.**
  `function* g() { try { for (var x of [1, 2, 3]) yield x; } finally { print("fin"); } }` never
  prints `fin` when it is stopped early. Checked 2026-12-27 on `fb40c22`. A plain `try`/`finally`
  is right since L3; here the return side also closes the iterator (L5).
- **v98, v99: the same function stays a raw machine,** which tests the iterator for `undefined`. An
  array's iterator never becomes that in JavaScript, so the loop does not run right. Pinned as it is in
  `tests/fixtures/machinery/raw_machines.js` (L5). The close can be taken as the loop's own only once
  a lifted machine's loop prints as a `for...of`.
- **A generator that never yields** prints as `HermesBuiltin.createGenerator(function _loop2 …)`, which
  exists nowhere, so calling it throws. One place in the four apps other than Discord: Expensify's
  `_loop2`, at `fb40c22`.
- **`--show-offsets` on a v96 generator** prints reads of undeclared temporaries. The generator pass
  (`generator_cfg.rs`) wants the yield marker last in its block, and the offset comment comes after it.
  Only with that flag.

## Harder to read, still right

- **A `finally` left through a labelled block around the `try`** prints as a catch with copies and a
  flag (CoachRX 233 1805).
- **`decompile --function`** does not see who awaits a machine, so one lifted for that reason stays raw
  (CoachRX 233 F46701).
- **Lost blocks (G3, 4), parked.** 12 on the five apps. One is a real jump, in zlib's `inflate_fast`
  (Expensify F60260); the other 11 print right or cannot run.

## Cleanup

- **G5 — one lifter.** Two still run: the statement lifter (`state_machine_v98.rs`) and the CFG lifter
  (`machine_cfg.rs`), which takes what the first refuses. Run both on every machine, read each
  difference, and drop the first one's case parsing where the CFG lifter is as good or better.
- **G6 — bodies after a lift** keep results in temporaries and do not inline loader calls. Not counted
  since it was written (2026-10-29); count before starting.

**The rule.** A wrong lift is worse than a raw machine, which is long but runs as the bytecode does.
Lift only what was read completely.
