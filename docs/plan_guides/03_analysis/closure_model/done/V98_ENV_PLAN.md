# Impl plan — the v98+ environment model

Status: **closed (2026-10-30).** E0–E4 landed. [S3_PARKED_ENV_PLAN.md](S3_PARKED_ENV_PLAN.md)
took the parked environments; [IDENTITY_PLAN.md](../IDENTITY_PLAN.md) (plan A) owns what is left:
naming, stamps and `rename_slot` (from [K4_PLAN.md](K4_PLAN.md)), and the accesses the graph still
cannot place (A2c3).

> Compacted 2026-12-24. The full text (census, E1 fixture list, E2/E3 design detail) is in git at
> `f7a701d`: `git show f7a701d:docs/plan_guides/03_analysis/closure_model/V98_ENV_PLAN.md`.

Owned how the IR builder and the closure context decide which scope an environment access
reaches on HBC v98+, never what a slot is called.

## 1. The problem

The model was built on v96, where `GetEnvironment rD, N` walks `N` function hops and every
environment is a function's own. v98 reaches environments in ways the level arithmetic had no
word for:

| # | Shape (v98) | What the model did |
|---|---|---|
| S1 | An async wrapper with no environment creates its generator body on its parent's (`CreateGenerator r, rParent`) | counted function hops, so the body's closures named the wrapper as owner |
| S2 | A block environment built on an outer one (`CreateEnvironment r8, r7, 3`, `r7 = GetParentEnvironment 1`) | gave every block scope the running environment as parent |
| S3 | Environments parked in slots and reloaded (`LoadFromEnvironment r5, r1, 1`) | treated each reload as a block scope keyed by slot number alone |
| S4 | Three-operand `GetEnvironment dst, start, N` from an arbitrary register | added `N` to a stale level |
| S5 | Generator states out of order (`CreateClosure` before the `CreateEnvironment` it uses) | linear scan, parent not yet known |

Each fix taught the arithmetic one more case. Goal instead: track **environments as values**
(a scope plus a parent, storable in a slot), derive "level `L` of `f` is scope `X`" from the
chain, and count and name an access the model cannot resolve instead of guessing level 0.

## 2. Phases (all landed)

- **E0** measurement that can see it: JSX parsed in `undeclared.mjs`, so JSX modules stop
  counting as unparsed.
- **E1** ground truth from source: small fixtures per shape, compiled at v96/v98/v99 with the
  on-disk hermesc, run against hvm.
- **E2** environments as values in the builder, replacing `EnvRegMap`'s per-register integers.
- **E3** whole-program scope graph: scopes as nodes, parents as edges, `InSlot(E, s)` resolved
  to what was stored there.
- **E4** switch-over (first cut 2026-10-23): each resolved access gets the level that reaches
  its scope (`EnvPlan`), parent chains follow the graph (`scope_parents`, `block_parents`), the
  level model stays as fallback; a block scope's creator is kept apart from its parent
  (`block_function`). Against `330e329`: v96 byte-identical; Expensify undeclared 72,902 →
  70,229, Discord 123,882 → 106,283; `async_closures.v98` (S1) passes, so K4.2b was dropped.

## 3. Where the follow-ups went (2026-10-30)

- K4.2b never landed; A2b stamps every placed access from its recorded scope. K4.5.3, K4.5.4,
  K4.6 are plan A A3 step 5a.
- `TooMany` raised to 1024 (S3_PARKED_ENV_PLAN.md). TwoSlots among sibling blocks of one
  function (names allocated per owner, siblings not deconflicted) is plan A A4's allocator.
- A second `CreateFunctionEnvironment` is its own created scope, keyed by site since A2c1.
- `GetClosureEnvironment` is still `Env::Unknown`; with disagreeing paths and nesting past the
  bound it is the `unknown` kind (606 Expensify, 3,981 Discord accesses as of 2026-10-30):
  plan A A2c3.
- Lowercase JSX tags: 0 on v96, Expensify and Discord.
