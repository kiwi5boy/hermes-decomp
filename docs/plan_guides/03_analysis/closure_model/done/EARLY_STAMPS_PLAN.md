# Impl plan — stamps baked before W6

Status: **done (2026-10-30): E0, E2 and E3 landed; E1 was not needed.** Found in
[IDENTITY_PLAN.md](../IDENTITY_PLAN.md) A2c1.

> Compacted 2026-12-24. The full text (first diagnosis, lodash probe) is in git at `f7a701d`:
> `git show f7a701d:docs/plan_guides/03_analysis/closure_model/EARLY_STAMPS_PLAN.md`.

## What was found

A2c1 keyed block scopes by creation site, so their ids became stable. Keeping them stable lost
names on Discord (undeclared 6,558 → 6,651: lodash's `regex4`, `regex5`, `fn7_2`); renumbering
restored them. The first diagnosis blamed stamps baked at F26 in the creator's view. **E0's
census showed the stamps were right and renumbering made them wrong**: with renumbering, a
stamp kept the id it was baked with, and after W6's rescan that number belonged to a block of
an unrelated function. What really refused `regex4` was E3's gate: `owner_binding_if_follows`
counted every class-statement reference as unreachable by a rename, though codegen prints a
method from its function's own renamed body.

## Stages

- **E0 census** (`stamps::class_body_stamps`, under `slots=debug`): Discord 46,261 class-body
  references, 0 off the method's chain. Kept as a diagnostic.
- **E1 class bodies in their own view:** not needed (`fetch_body` already uses the method's id).
- **E2 stable ids:** `reanalyze_all` keeps block ids.
- **E3 the gate on stamps:** `class_method_refs` leaves out a method that has a body of its own.

Results against A2c1 (`b3914ba`): v96 undeclared 1,485 (=), Expensify 12,052 → 12,039, Discord
6,553 → 6,567; Discord I1 7,524 → 7,374 at codegen; `regex4` and `regex5` named. Discord's +14 was
one name, `fn7_2` (moment.js's inlined `addRegexToken`), a closure reading a parameter's copy
under a name the owner refused (I1). That case went to IDENTITY_PLAN.md A3 step 5a.
