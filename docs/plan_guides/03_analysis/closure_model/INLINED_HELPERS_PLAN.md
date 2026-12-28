# Plan B, open part — hermesc's inlined helpers put back

> **State and latest numbers: [STATUS.md](../../STATUS.md).** The full plan, with every finished stage
> (B0, B1, B2, B3a–B3c, B4), is [done/INLINED_HELPERS_PLAN.md](done/INLINED_HELPERS_PLAN.md). Stage
> names are the same in both.

`hermesc -O` inlines small functions into their callers, and a closure made in one is then created by
every caller. Plan B prints the helper once and a call at each site. It does so for every shape
found in the five apps but these:

- **B2, guarded copies of a named original** (`callbackWrapper`, 0 of 18 and 0 of 21 called): the
  original's result is not in the copy, or the copy has another output.
- **B3a, level two (parked).** Where the helper's own outer function is inlined too, the scope two
  levels up differs between creations. It needs a factory over those slots as well, an inner creation
  passing its own. Fixtures `inlined_self_node` and `inlined_mutual_pair` (v98, v99) are the four rows
  left in `tests/env_model.rs`'s `KNOWN`. No unplaced read in the five apps has this shape.
- **Sibling blocks at a function's top level share one namespace (parked).** A fix is on
  `wip/flat-block-names` (`26f8a16`): it cures real misreads and changed four factories in CoachRX 233.
  Measured on 2026-12-22 only; much of that code has changed since.
- **B3b, helper names.** A factory for a function with no name prints as `fn31451_of`: 29 names on
  CoachRX 233, 39 on Expensify (at `fb40c22`). They are declared and correct, only unreadable.
- **Reads with no known variable,** one cause each:
  Discord 1947 (F26090, the slot holds closures of several scopes), Expensify 7875 (F83951, it also
  holds another value), 248 (F69369, the slot's own scope is not known), 6959 (F102508, a
  `setTimeout` callback).

**Kept as copies on purpose:** a slice that differs from the original in more than its inputs, or
whose effects interleave with its arguments. Never match up to "similar". `this`, `arguments` and
`new.target` bind to the caller's when inlined; such a slice is left alone.
