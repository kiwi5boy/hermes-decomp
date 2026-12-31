# closure_model — index

The closure / environment-slot model: how a capture is represented, named and rendered. State, numbers
and the order of work: [STATUS.md](../../STATUS.md). The files here hold only what is open; finished
stages are in `done/`, under the same names.

## The invariant

1. **Every name a function reads resolves to a declaration** in that function or in a scope that
   creates it, up the lexical chain to the module.
2. **Each binding has one identity,** and one identity prints under one name wherever it is read. Two
   identities never print under one name where both are visible.

Breaking the first gives an undeclared name, which throws. Breaking the second is silent: the output
parses, runs and reads the wrong variable. Why fixes kept breaking it:
[done/BINDING_MODEL.md](done/BINDING_MODEL.md).

## Open

| Doc | What is open |
|---|---|
| [IDENTITY_PLAN.md](IDENTITY_PLAN.md) (plan A) | accesses the graph can't place (A2c3), the rest of A3, names and declarations chosen at codegen (A4), leftovers of the binding design pass |
| [INLINED_HELPERS_PLAN.md](INLINED_HELPERS_PLAN.md) (plan B) | guarded named copies, level two (parked), top-level sibling blocks (parked), helper names, four unplaced reads |
| [SELF_CREATING_SHARED_PLAN.md](SELF_CREATING_SHARED_PLAN.md) | SC1 (blocked), SC2b (research) |
| [PLAN.md](PLAN.md) | the root plan: C10's remainder, then debug names in the output (P1b) |

## Done (`done/`)

| Doc | Purpose | Closed |
|---|---|---|
| [LOG.md](done/LOG.md) | Every finished fix, by date | – |
| [IDENTITY_PLAN.md](done/IDENTITY_PLAN.md) | Plan A in full: A0–A3, A4a, A4d-i to v | open part above |
| [INLINED_HELPERS_PLAN.md](done/INLINED_HELPERS_PLAN.md) | Plan B in full: B0–B4 | open part above |
| [SELF_CREATING_SHARED_PLAN.md](done/SELF_CREATING_SHARED_PLAN.md) | SC0–SC4 in full | open part above |
| [BINDING_MODEL.md](done/BINDING_MODEL.md) | Why naming fixes kept making naming bugs; name ranks for parameters (§9) | 2026-12-24; leftovers to plan A |
| [K4_PLAN.md](done/K4_PLAN.md) | The capture's identity carried to codegen | 2026-10-30; rest to plan A |
| [V98_ENV_PLAN.md](done/V98_ENV_PLAN.md) | v98 environment shapes | 2026-10-30; rest to plan A |
| [S3_PARKED_ENV_PLAN.md](done/S3_PARKED_ENV_PLAN.md) | Environments parked in slots | 2026-10-30; rest to plan A |
| [EARLY_STAMPS_PLAN.md](done/EARLY_STAMPS_PLAN.md) | Stamps set before W6 | 2026-10-30 |
| [GUARDED_COPY_PLAN.md](done/GUARDED_COPY_PLAN.md) | A copy created inside an `if` | 2026-12-22 |
| [PARENT_CYCLES_PLAN.md](done/PARENT_CYCLES_PLAN.md) | Functions that create each other | 2026-12-24 |

Most were shortened on 2026-12-24; each says at its top how to read the longer text in git.
