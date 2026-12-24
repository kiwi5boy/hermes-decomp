# Impl plan — S3, environments parked in slots (finishing it)

Status: **closed (2026-10-30); what is left moved to [IDENTITY_PLAN.md](../IDENTITY_PLAN.md)
(plan A).** S3.0, S3.1, S3.2 (as S3.2b) and S3.4 landed; S3.3's item 1 (`TooMany`) landed and
item 2 is served by the per-creator copies and S3.4's chain answer. Left, and where it went:
- the builder side of the slot-held identity (`reg_source_slot`, `NESTED_ENV_LEVEL_BASE + slot`
  as the raw level the plan overrides): plan A **A2c2**;
- S3.3 item 3 and the rest the graph does not place (the `unknown` kind, slot-held and
  up-from-a-slot accesses printed `closure_unknown_N`, chains that break): plan A **A2c3**;
- raw machines that stay raw: plan A **A2e** and GENERATOR_LIFT_PLAN.md;
- Discord's last unparsable module (7466, `_fireSurveyAction`): plan A **A3 step 4b**, A4's exit;
- placeholder names passed along as real ones (the S3.3 note below): BINDING_MODEL.md §5 step 4.

> Compacted 2026-12-24. The full text (per-stage numbers, the tried-and-dropped merges) is in
> git at `f7a701d`: `git show f7a701d:docs/plan_guides/03_analysis/closure_model/S3_PARKED_ENV_PLAN.md`.

Followed [V98_ENV_PLAN.md](V98_ENV_PLAN.md) (shape S3) and OUTPUT_DEFECTS_PLAN.md §9.

## 1. The shape

A function stores an environment in a slot and a later run loads it back; a raw generator
machine does it on its first step (`GetParentEnvironment r5, 1; StoreToEnvironment r1, 1, r5;
CreateTopLevelEnvironment r8, 1; StoreToEnvironment r1, 0, r8`, then later steps
`LoadFromEnvironment r5, r1, 0`). V98_ENV E2–E4 already resolved most accesses (Discord 28,562
of 28,601 slot-held, 6,714 of 6,784 up-from-a-slot); S3 finished the rest.

## 2. Stages

- **S3.0 measure** (done 2026-10-25): the census splits resolved accesses by kind and classes
  every parking store by the reads through what it parks.
- **S3.1 stop printing the parking** (done 2026-10-26): `EnvPlan.drop_stores` drops a parking
  store when every read through it resolved (or nothing reads it). The resolved-only condition
  is the safety argument.
- **S3.2 the machine's scope from the graph** (done differently, as S3.2b): a block scope's slots
  are declared where it is built, which for a machine is inside the step, so the scope is
  rehomed to the wrapper and its slots stamped as the wrapper's own (`STEP_ENV_SLOTS` went on
  2026-10-29; `rehome_block_scopes`, `parked_scopes`).
- **S3.3 the remainder, by size:** item 1 `TooMany` raised to 1024 and collapsed where parents
  agree; item 2 creators that disagree, served by per-creator copies and S3.4's chain answer;
  item 3 `unknown` → plan A A2c3. Also landed here: W16g never hoists a function created on a
  block environment; a literal holding a closure moves down to its last fill; a slot the creator
  filled from its parameter takes the parameter's printed name (`param_name`, 2026-12-22,
  fixture `shared_body_param_slot`; Discord undeclared 2,481 → 2,461).
- **S3.4 retire the fallback identity** (closure part done 2026-10-28): a shared function gets
  its first creation scope as its parent in `scope_parents` (the chain answer); slot-held and
  up-from-a-slot `NESTED_ENV_LEVEL_BASE + slot` / `reg_source_slot` remain (plan A A2c2).

## 3. S3.3 note: placeholder names passed along (open, now BINDING_MODEL.md step 4)

Discord's VoiceStateStore inlined `mergeVoiceState(guildId, item10010)` into a `reduce`
callback. After the `param_name` fix the copy reads the callback's parameter, but that
parameter's own name comes from a call site's for-of item, `item10010`. Treating `itemNNN` as a
placeholder there only uncovers a worse guess (`userId`, from `vs.userId` passed on), so it stays
until parameter naming stops reading a member's object as the member. The `is_generic_name`
change tried on `58eb7cb` gave the worse name and was reverted.

## 4. S3.3's remainder, counted (2026-10-28, Expensify / Discord)

| unresolved closure access | in a shared body | elsewhere |
|---|---|---|
| creators that reach different scopes | 2,272 / 2,478 | 2 / 2 |
| a created scope whose parent is unresolved | 114 / 154 | 31 / 14 |
| a function no fact creates | 0 / 0 | 149 / 189 |
| created with too many scopes (`TooMany`) | 0 / 0 | 89 / 98 |

Reads two levels up in a shared body (the 114 / 154) were the silent wrong answer
`inlined_nested_reads` recorded; later fixed by plan A's per-creator naming.

Risks that still apply: shared functions (981 on Expensify, 1,326 on Discord) can park different
environments per creator; re-check per parked slot before dropping a store.
