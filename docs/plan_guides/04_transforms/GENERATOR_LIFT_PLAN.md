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
| `try { yield 1; } finally { return "F"; }` | v96 | a `catch`; `.return()` skips it. v98/v99 stay raw |
| `try { for (const x of xs) yield* g(x); } catch (e) { … }`, or a `try`/`catch`/`finally` with an early `return` in it | v96 | `.return()` skips the close, or the `finally` |
| `function* f(a = g()) {}` | v96; v98, v99 only where the default always throws | the default runs at the first `next()`, not at the call. v96 also prints the pause after the parameters as a `yield undefined` when the default always throws |

Wrong, and visible:

| Snippet | Versions | What prints |
|---|---|---|
| `(await a) \|\| (await b)`, `(yield 1) && (yield 2)` | v98, v99 | raw: "a block reads the resume value of two entries" |
| `for (…) { try { if (…) continue; yield i; if (…) return "r"; } finally { … } }` | v98, v99 | raw: "a `.return` side runs something else" |
| `for (…) { if (…) continue; s += await i; } while (s < 9) s += await 3;` | v98, v99 | `closure_unknown_0` |

The late default is where a wrapper that steps its generator once is folded away
(`generator_wrapper_steps_once`). No app shows it: every such default that reads a property or calls is in a
function an async helper steps at once. The fix is to print the parameter's default in its list, which would also
read better in the 4,000 functions of the five apps that open with `if (a === undefined)`.

The bad-variable lists and the raw count (0) bound the visible ones. No app has one of the `finally`
ones: no generator's `catch` rethrows after a copy of the code behind its `try`, but for four async
functions, where nothing calls `.return()` (2026-12-27).

Fixed since, on `wip/generator-finally`: v96 `finally`s that hold a `yield`, are left by `continue` or
`return`, or are around a `yield*` (`env/finally_leaves`); a captured parameter's default
(`env/async_default_captured`; it was in Expensify, in Sentry's HTTP module, outside any async function);
a pattern's later elements printed as `{ value, done }` (`env/pattern_suspends`; Discord 5736).

And on `wip/generator-patterns`: on v98 and v99 a `finally` around a `yield*` (`env/delegate_finally`; the two
ways out of the `return` arm go to the machine reader, as on v96); an array pattern in a generator or async
function (`env/generator_patterns`), whose dead `try` labels left it raw; and a `.return()` at a `yield` inside
one (`env/generator_pattern_yields`), which closes the iterator. v96's own VM does not close it there.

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
