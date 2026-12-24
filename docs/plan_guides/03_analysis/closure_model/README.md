# closure_model — index

The closure / environment-slot model: how a capture is represented, named and rendered. Current
numbers and the order of work: [STATUS.md](../../STATUS.md). Each doc was compacted on 2026-12-24;
its full text is in git at `f7a701d` (`git show f7a701d:docs/plan_guides/03_analysis/closure_model/<NAME>.md`,
without `done/`).

## Open plans

| Doc | Purpose | Status | Open items |
|---|---|---|---|
| [PLAN.md](PLAN.md) | The root plan: one structured slot fact rendered to a string and parsed back; findings C1–C10, phases K1–K4 | K1–K3 shipped, K4 handed to plan A | C10's remainder (`const closure_N$K` refused by the declaration pass); P1b afterwards |
| [IDENTITY_PLAN.md](IDENTITY_PLAN.md) | Plan A: every access names its scope, every variable has an identity, names chosen once | A0–A2, A3 steps 1–5a2 done; 5b done but one patch | A2c3, A2d (→ A4d), A3 step 5c, A3 exit, A4 |
| [BINDING_MODEL.md](BINDING_MODEL.md) | Why closure fixes kept making naming bugs; the invariant and option (c) | steps 1–3 done (`93dedbe`, `900055d`, `7fc1f52`); step 4 built on `wip/name-ranks`, not merged | step 4's merge (§9), step 5 (A4a shadow allocator); class-method bodies; `closure_N` slot/slot pairs; Discord's 4 style attributes |
| [INLINED_HELPERS_PLAN.md](INLINED_HELPERS_PLAN.md) | Plan B: print hermesc's inlined helpers once and call them | B0, B1, B2 landed; B3a steps 1–2 | B2 double delete, B2 guarded named copies; B3a level two (parked, `wip/flat-block-names`, `fn39459_of`); B3b, B3c, B4; d3 `hue` |
| [SELF_CREATING_SHARED_PLAN.md](SELF_CREATING_SHARED_PLAN.md) | Shared functions that create themselves (jQuery's shape, ts-pattern's `optional`) | SC0, SC2a, SC2c, SC3 landed | SC1 (blocked), SC2b (research) |

## Done (`done/`)

| Doc | Purpose | Closed | Went where |
|---|---|---|---|
| [done/K4_PLAN.md](done/K4_PLAN.md) | Carry the capture's identity to codegen (`Var { name, slot }`, I1/I2/I3) | 2026-10-30 | open stages to IDENTITY_PLAN.md (A3.0b, 5a, 5a2, A4d2, A4d3) |
| [done/V98_ENV_PLAN.md](done/V98_ENV_PLAN.md) | v98 environment shapes S1–S5, stages E0–E4 | 2026-10-30 | follow-ups to S3_PARKED_ENV_PLAN.md, then IDENTITY_PLAN.md A2c3 |
| [done/S3_PARKED_ENV_PLAN.md](done/S3_PARKED_ENV_PLAN.md) | Parked environments, shared bodies per creator (S3.0–S3.4) | 2026-10-30 | A2c2, A2c3, A2e, A3 step 4b; BINDING_MODEL.md step 4 (placeholders) |
| [done/EARLY_STAMPS_PLAN.md](done/EARLY_STAMPS_PLAN.md) | Stamps set before W6 (E0, E2, E3) | 2026-10-30 | – |
| [done/GUARDED_COPY_PLAN.md](done/GUARDED_COPY_PLAN.md) | B2's guarded copy (`pinot`, `plan_guarded`) | 2026-12-22, `f653baf` | – |
| [done/PARENT_CYCLES_PLAN.md](done/PARENT_CYCLES_PLAN.md) | Functions creating each other: parent cycles on step 3, B2 named calls, retry naming | 2026-12-24, `89eb505` | B2 double delete to STATUS.md |
