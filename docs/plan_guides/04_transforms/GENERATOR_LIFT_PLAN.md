# Open part — generators, async functions and structuring

> **State and latest numbers: [STATUS.md](../STATUS.md).** The full plan, with G0 to G3 and what each
> measured, is [done/GENERATOR_LIFT_PLAN.md](done/GENERATOR_LIFT_PLAN.md); the v96 stages L3 and L4 are
> in [done/LATER_FIXES_PLAN.md](done/LATER_FIXES_PLAN.md). Stage names are the same.

> **Ownership.** *Owns* turning generator and async machines back into `function*` and
> `async function`, and the structure recovery it shares with them. *Delegates* names to
> [plan A](../03_analysis/closure_model/IDENTITY_PLAN.md).

No machine is left raw by the ratchet's count on any of the five apps.

## Wrong output

- **A generator that never yields** prints as `HermesBuiltin.createGenerator(function _loop2 …)`, which
  exists nowhere, so calling it throws. One place in the four apps other than Discord: Expensify's
  `_loop2`, at `fb40c22`.
- **`--show-offsets` on a v96 generator** prints reads of undeclared temporaries. The generator pass
  (`generator_cfg.rs`) wants the yield marker last in its block, and the offset comment comes after it.
  Only with that flag.

### Found by the syntax sweep (2026-12-27, `4e1e76a`)

49 snippets of generator and async syntax, each run on v96, v98 and v99 against its bytecode, after
reading `genGeneratorFunction` (v96), `genResumeGenerator` (v96) and the head of
`LowerGeneratorFunction.cpp` (v99). What is not listed here ran right.

Wrong, and nothing in the output says so:

| Snippet | Versions | What prints |
|---|---|---|
| `async function f(x = 2) { const g = () => x; return g(); }` | v98, v99 | `g` reads a variable nothing sets. 0 in CoachRX 233, Expensify, Discord (`never.mjs` rows in an async function) |
| `try { yield 1; } finally { return "F"; }` | v96 | a `catch`; `.return()` skips it. v98/v99 stay raw |
| `try { try { yield 1; } finally { yield 2; } } finally { … }` | v96 | catches; `.return()` skips both |
| `for (…) { try { if (…) continue; yield i; if (…) return "r"; } finally { … } }` | v96 | a catch; `.return()` skips it. v98/v99 stay raw |
| `try { yield* [1, 2]; } finally { … }` | all | a catch; `.return()` skips it. With a generator as the inner one it is right |
| `[o.x, o.y] = yield 1` | v98, v99 | wrong values |
| `function* f(a = g()) {}` | v96; v98, v99 only where the default always throws | the default runs at the first `next()`, not at the call. v96 also prints the pause after the parameters as a `yield undefined` when the default always throws |

Wrong, and visible:

| Snippet | Versions | What prints |
|---|---|---|
| `(await a) \|\| (await b)`, `(yield 1) && (yield 2)` | v98, v99 | raw: "a block reads the resume value of two entries" |
| `const [a, b = 5] = yield 1; const { c, d: { e } = {} } = yield 2;` | v98, v99 | raw: "not one catch chain" |
| `for (…) { if (…) continue; s += await i; } while (s < 9) s += await 3;` | v98, v99 | `closure_unknown_0` |

The bad-variable lists and the raw count (0) bound the visible ones. The v96 and `yield*` ones are not
counted in the apps.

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
