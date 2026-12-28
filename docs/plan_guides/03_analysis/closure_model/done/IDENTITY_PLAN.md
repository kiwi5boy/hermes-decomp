# Impl plan — A, scope and variable identity

> **Archived 2026-12-27.** The full plan, with every finished stage and its numbers. What is still open is in
> [../IDENTITY_PLAN.md](../IDENTITY_PLAN.md), under the same stage names.
> Figures below are history, each with its date or commit; current ones are in [STATUS.md](../../../STATUS.md).

Status: **A0, A1, A2 (but A2c3's remainder and A2d's last part) and A3 steps 1–5a2 done; 5b done
but `separate_copy_names` (BINDING_MODEL.md step 3 removed the representative, 2026-12-24).
Open: A2c3, A2d (moved to A4d), A3 step 5c's remainder, the A3 exit, A4.** Follows
S3_PARKED_ENV_PLAN.md and K4_PLAN.md, whose open stages it absorbed on 2026-10-30 (K4.R
as A3.0b, K4.5.3/K4.5.4 and K4.6 in A3 step 5a, K4.6b as 5a2, K4.7 and K4.8 as A4d2 and A4d3;
K4.2b superseded by A2b), and the leftovers of V98_ENV_PLAN.md and S3_PARKED_ENV_PLAN.md
(A2c2, A2c3, A2e, A3 step 4b). Plan B (INLINED_HELPERS_PLAN.md) depended on A3 step 5. How names
bind, and the order of what is left: BINDING_MODEL.md.

> Compacted 2026-12-24. The full text (per-stage measurements, the module oracle's findings,
> every census table) is in git at `f7a701d`:
> `git show f7a701d:docs/plan_guides/03_analysis/closure_model/IDENTITY_PLAN.md`.

## 1. Where things stood (2026-10-28)

**A variable was its spelling.** `Var { name, slot }` compared, ordered and hashed by `name`;
`slot` was optional and dropped by passes; locals had no identity past their name. Wrong both ways:
- **two variables under one name:** `slot = value` printed `x = x` and `cleanup_noise` dropped
  the store (`inlined_counter`); a capture and a temporary sharing `obj`; an async wrapper's
  parameter and its slot copy sharing `url`; Discord's `_fireSurveyAction` slot named
  `action_type` after its key, the copy dropped, the module unparsable;
- **one variable under two names:** shared-body copies renamed per creator
  (`separate_copy_names`, `shared_body_variants`); a slot read under two names is I1;
- **decisions keyed by name:** nested writes counted per name (`extra_writes_from_nested_bodies`);
  a `const` chosen before the copies that write it exist (`relax_written_consts`).

**An environment access was a level, not a scope.** `ClosureVar { level, slot }` remapped so a
walk up `parent_function` lands on the scope the graph resolved. It leaked: a fake scope keyed by
slot number (`NESTED_ENV_LEVEL_BASE + slot`, `reg_source_slot`); the chain doubling as the tree (a
representative parent in `scope_parents`, hence the hoister's shared and self-creating
exceptions); raw machines re-stamped by hand (`STEP_ENV_SLOTS`, gone with S3.2b; stamped `let`s
still inserted by `keep_raw_machines`, `adopt_collapsed_machines`, `bind_parked_slots`).

**Patches this pays for** (each goes when identity exists): `separate_copy_names`, the rename half
of `shared_body_variants`, `copy_writes` / `relax_written_consts`, `stamp_merged`,
`split_capture_and_local`, `written_first_vars` in the outer set, `drop_slot_lets_of_params`,
`separate_step_env_names` (gone, 4d), the `STEP_ENV_SLOTS` re-stamping (gone),
`NESTED_ENV_LEVEL_BASE + slot` and `reg_source_slot` (gone, A2c2), the shared-parent install and
its self-creating exception, the hoister's `stay_at_sites`.

## 2. Goal and non-goals

Goal: every environment access names its scope, and every variable has an identity from the
moment it exists to codegen; names are chosen once, at the end, from identities. Not here:
inlined helpers (Plan B); output defects with other causes (structuring, class reconstruction, the
KNOWN `other:` fixtures); performance beyond keeping run time flat.

## 3. Prerequisite: an oracle that sees wrong values (done 2026-10-29)

- **Ratchets:** `scripts/build/output_ratchets.sh`, ceilings in `output_baseline.tsv` (consts
  written via `const_assign.mjs`, unparsable modules), run by `gates.sh`.
- **One env fixture per defect class:** `capture_local`, `block_writer`, `param_slot` (guard the
  S3.4 fixes), `loop_reassign` (now passing), beside `shared_creators`, `inlined_copies`,
  `inlined_counter`, `inlined_recursive`.
- **The module oracle:** `scripts/measure/module_oracle.py`. hvm runs one module (the bundle's
  closing `__r(entry)` patched through `hermes-decomp asm` to throw the exports' type and keys);
  the decompiled side is `hermes-decomp extract` under node. Values not compared yet. Getting it
  to run fixed two defects (large v96 functions' exception tables dropped:
  `FunctionHeader::info_start`; Babel's `interopRequireDefault` module printed empty), and its
  passes fixed three more (method receivers through copies, `keep_method_receivers`; object-key
  slot renames reaching readers; local interop helpers kept when named). Equinox 200-module
  sample: 108 runnable, 53 matching at first; decompiled throws 7 → 3 after the second pass.
  Next for the harness: a JSX transform, descriptor-based value snapshots, v98 bundles.

## 4. Stages

Each stage measured like an S3 stage: v96 byte-identical unless the stage says otherwise (then
every changed class read), v98 I1/I2/I3 and the census, undeclared and placeholder counts, consts
written, unparsable modules, strings and properties per module, env fixtures, gates, run time.

### A0 — A checker that can be trusted (done)

A named function expression's own name counted as a local beside the capture (1,740 of v96's
2,284 I2 rows). Only declarations bind in the enclosing scope now; ceilings re-recorded.

### A1 — The builder addresses scopes (done 2026-10-29)

The plan's scope for each access reaches the builder instead of a level; W6 stamps it directly.
- **A1a1, the plan records scopes** (`access_scopes`, a `ScopeRef`: block ids are reissued on
  each reanalysis, so an id named the neighbouring block, 122,992 disagreements on Expensify).
- **A1a2, the builder emits the scope** (`Binding::ClosureVar` gains `scope`); **A1a3** W6 stamps
  from it; **A1b1** names by scope; **A1b2** naming per scope (landed with A2b).
- **A1b3, the `slot_owner` callers read the stamp** (`baked_owners`, `ClosureContext::baked_owner`).
- Found on the way, all fixed: v98 output not deterministic (`separate_locals_from_captures` in
  hash order); loops whose header is a switch structured as the header alone (now
  `label: while (true)`); class reconstruction dropping nested statements (lodash's
  `runInContext`; Discord −403,687 lines, all copies); a loop whose body's `try/catch` rejoins it
  not found (landed as A2e4, `e04f27d`).

### A2 — Retire the level machinery (done but A2c3's remainder and A2d's last part)

- **A2a — the four A1 counts at 0**, each row traced to its cause (lost code or a context change
  after W6, `rehome_block_scopes`).
- **A2b — the walk no longer consulted for a placed access** (done 2026-10-30), then A1b2: W6's
  `bake` stamps a placed access with its recorded scope and names it from that scope's table.
- **A2c — `block_scopes` keyed by creation site.**
  - **A2c1 (done 2026-10-30):** a block's identity is `(creator, creation site)`, the graph's
    `Scope::Created`; `(function, builder level)` is only an index (`block_index`).
  - **A2c2 — slot-held environments by identity (done 2026-10-30):** no
    `NESTED_ENV_LEVEL_BASE + slot`; an environment loaded out of a slot has no level of its own
    (`UNKNOWN_ENV_LEVEL`); one the graph cannot place stays an explicit unknown.
  - **A2c3 — the accesses the graph does not place: open.** `GetClosureEnvironment` placed
    (2026-10-31: per slot, the graph keeps (scope, slot) → the environment stored with the closure;
    `unknown` kind 606 / 3,981 → 146 / 39 on Expensify / Discord) and `CLOSURE_ENV_SITE` gone.
    **Left:** the level model still answers 559 / 429 accesses (Expensify / Discord, 2026-10-30),
    all counted: closure unresolved with the chain broken (354 / 350), the `unknown` kind
    (disagreeing paths, nesting bound: 146 / 39), resolved but not on the chain (59 / 40). Explicit
    unknowns: creators disagree 69 / 97, slot-held / up from a slot 18 / 39, 44 / 70. Exit: every
    bucket counted by cause and the level model answering only what is counted. A3's identities
    are only as good as these.
- **A2d — the shared-parent install goes. Done in part (2026-10-30); the rest moved to A4d.**
  Landed: `scope_parents` holds the graph's single answers only; the representative lives in
  `shared_parents`; a store into an ancestor's slot lands where it was placed (`walk::Deferred`).
  **Not landed:** dropping the representative from the tree. Measured: undeclared Expensify
  12,161 → 12,149, Discord 6,573 → 6,611, I2 1,320 → 2,114 / 2,368 → 3,552. A function created by
  several scopes has no single lexical parent, and declaration placement needs one until
  declarations are placed per identity (A4d). The hoister's exceptions keep their own reasons.
- **A2e — raw machines** (`parked_scopes`; `STEP_ENV_SLOTS` gone).
  - **A2e1 — one name per parked slot (done 2026-10-31):** split slots Expensify 62 → 0, Discord
    421 → 0.
  - **A2e2 — `separate_step_env_names` keyed by slot (done 2026-10-31).**
  - **A2e3 — the dispatch may be a loop:** A2e3a (`find_dispatch_in_loop`, done) and A2e3b
    (closed 2026-11-03: the CFG lift of GENERATOR_LIFT_PLAN.md G2 takes these machines).
  - **A2e4 — the catch-loop fix (done 2026-11-02, `e04f27d`).**

Exit: no `NESTED_ENV_LEVEL_BASE` slot identity and no `rehomed_block_scopes`; raw machines and
`parked_scopes` measured.

### A3 — An identity for every variable

`Var` gains an identity: a slot's is its `(scope, slot)`; a local's is assigned where registers
become variables (F23) and kept by every pass (`LocalRef`, with `param` and `made` ranges).
Equality and hashing move to the identity, pass family by pass family.

**A3.0 — the guard (done 2026-11-03).** `ir::identity_guard` counts each `Var` made without an
identity, per stage (`slots=debug`, `--no-cache`). Its counts are what each step brings to zero.

**A3.0b — the relocation check** (was K4.R). Step 1 done (2026-10-30): `stamps::out_of_reach`,
logged with every stamp census; 0 on Expensify and Discord, v96's 11 fixed by step 4a. A move is
correct only if every slot the moved statements name is visible at the destination and the
destination binds no other thing under that name (`check_relocation`). Step 2 (refusing a move)
had nothing to refuse; the check stays as the guard.

**Step 1 — cleanup (done 2026-11-03).** `Var.local` (`LocalRef { function, reg }`) set at F23;
`Var::identity()` gives the slot, else the register. `cleanup_noise` stops merging two identities;
`stamp_merged` kept by identity (its deletion is A4e's).

**The rule step 1 taught, for steps 2–4.** Identity may **narrow** a decision where a narrower
answer needs no new name, and must not **split** one printed name into two variables until names
come from identities. A patch whose job is to split (`stamp_merged`, `split_capture_and_local`,
`drop_slot_lets_of_params`, `separate_step_env_names`) keeps its output and is deleted in A4.
Where an identity is missing, the decision falls back to the name.

#### Step 2 — declarations (done)

- **2.0 — identity reaches W17 (done 2026-11-03):** census `at W17 declare`; made identities for
  pass-made bindings.
- **2.0b — parameters get an identity (done 2026-11-03):** `LocalRef::param(function, i)`.
- **2a — nested writes by identity (done 2026-11-03):** `extra_writes_from_nested_bodies_of`; a
  descendant's write no longer counts against the parent when the name is the descendant's own.
- **2b — the `outer` set by identity (done 2026-12-18, `1527b43`).**
- **2c — what the splitting patches select, by identity (done 2026-12-18, `e69aac7`).**

#### Step 3 — inlining and object folding (done 2026-12-18, `1527b43`, `e69aac7`)

- **3a — `inline_named_variables` by identity**; **3b — `slot_fills`**; **3c — `hoist_closures`.**
  Measured as one batch with 2b/2c on five bundles: ratchets unchanged, every diff hunk a rename
  where two variables had shared a spelling.

#### Step 4 — the generator and async machinery (done 2026-12-20)

- **4.0 — checkpoints and characterisation:** `after W16b-raw` and the other checkpoints, dropped
  census per function id.
- **4a — moves keep identities:** W15 re-owns the unwrapped body's scopes as W16b does; out of
  reach after W15 11 → 0 on Equinox.
- **4b — the async parameter and its slot copy are two identities:** fixture
  `env/async_param_slot.js`; `drop_slot_lets_of_params` tells the copy by identity. The I2
  `CaptureAndParam` rows were parameters named from what callers pass, hiding an enclosing
  variable (fixed with 5a's refusals).
- **4c — W16c reconstruction keeps identities:** 0 dropped across W16c on every bundle.
- **4d — `separate_step_env_names` goes:** removed, output byte-identical on CoachRX 233 and
  Expensify; Discord unparsable 0, raw machines 23 without it.

#### Step 5 — naming and shared bodies

- **5a — renaming by identity** (absorbs K4.5.3, K4.5.4, K4.6). **Done in part (2026-12-20),
  rest 2026-12-21.** `rename::rename_slots` renames a slot where its stamp is, in every body and
  the context, refusing a name another variable holds where the slot is seen; every post-W6
  `update_slot_variable` caller goes through it. Context-only renames (W7b, W9, W12) go through
  `carry_context_renames` (2026-12-21), with C10's `closure_N$K` let through W10/W11.
- **5a2 — the late renamers by identity** (was K4.6b). **Done (2026-12-20).** No IR stage from
  W12 to W16h raises I1; `sanitize_slot_names` gives each unprintable slot its printable form
  through `rename_slots`. I1 at codegen Equinox 223 → 45, CoachRX 233 43 → 42, Expensify 142 → 57.
- **5b — shared bodies by identity.** A copy maps identities per creator scope (keyed per
  creation site). **Done but `separate_copy_names`:** SC2 landed as SC2c (`inlined_recursive`
  passes; `inlined_recursive_deep` round-trips on v96, v98, v99); SC3 done; the representative
  creator is gone (BINDING_MODEL.md §8, 2026-12-24). **Open:** `separate_copy_names` (one
  creator holding several copies), SC2b (SELF_CREATING_SHARED_PLAN.md).
- **5c — the leftovers. Open.** Every pass still renaming by spelling, from the guard's counts,
  each converted or shown to rename only locals it created. Exit: the guard reads 0 at every
  checkpoint from W6 on and 0 per F stage.
  - **First round (2026-12-21):** `HD_GUARD_SITES=<stage>,…` logs the sites of identity-less
    `Var`s; `Var::free` for names that bind nothing; `in_function`; W17's `let`s take the identity
    they declare. F1, F5a, W8, W16j, W17 declare and codegen → 0.
  - **Second round (2026-12-21):** W16h's loader is the factory's parameter; class references get
    an identity (`class_var`, `Statement::declared_var`); F11 → 0.
  - **Left after W6** (Equinox 397 / CoachRX 129 / Expensify 242 at 2026-12-21): functions
    creating each other (PARENT_CYCLES_PLAN.md, merged `89eb505`: re-measure);
    `closure_unknown_N` (CoachRX 114: environments in a parent's slots 0 and 1, v99 F41815,
    Plan B's inlined helpers); Equinox's 397: closures of 29 generator wrappers whose creator
    expression was lifted away before the context scans it (the lifting should re-point those
    edges).

#### A3 exit (open)

During the transition the guard reports every `Var` made without an identity, per pass; the count
must reach zero before A4. Exit: the dropped-stamp census (`stamps::report`) at zero; I1 at the
shared-body floor; each deleted patch's defect class covered by a passing fixture; v96 changes
only where a name-based merge was wrong, each read.

### A4 — Names at codegen (open)

Naming passes stop renaming text and record candidate names per identity, with their evidence
rank (`NameSource`). One allocator assigns final names per scope, after the shared-body copies
exist: an identity visible in a nested scope reserves its name there, so a local never shadows a
capture beside it, and different identities get different names. Declarations and their kinds come
from writes per identity across every body that renders it, copies included. Staged so no step
changes names before it is measured in the dark (BINDING_MODEL.md §5 step 5 starts here):

- **A4a — shadow allocator.** Candidates recorded per identity beside today's renames; the
  allocator runs after the copies and its names are compared, not applied. Counts: differences by
  class (a capture shadowed, two identities under one name, a weaker name chosen).
  **Built 2026-12-26** (`closure/bindings/shadow.rs`, `RUST_LOG=alloc=debug`, docs/GATES.md), over
  the wrong-variable check's walk of the printed bodies rather than the naming passes: today's name
  and the slot's value are its only candidates, so it does not yet say what names the passes threw
  away. Its scopes are functions, not blocks. Variables, a shared body's copies counted each:

  | | CoachRX 233 | Equinox | Expensify | Discord |
  |---|---|---|---|---|
  | variables | 255,951 | 448,817 | 945,234 | 1,360,481 |
  | same name as today | 233,537 | 428,664 | 910,503 | 1,295,063 |
  | module parameters, import temporaries (`module`) | 20,193 | 19,842 | 32,355 | 63,723 |
  | clash, a name of its own is enough (`clash`) | 148 | 49 | 175 | 307 |
  | clash, nothing declares it (`homeless`) | 1,735 | 70 | 1,023 | 432 |
  | a reference nothing declares (`undeclared`) | 69 | 18 | 110 | 421 |
  | several names today (`split`) | 11 | 13 | 17 | 126 |
  | the slot has better evidence (`weaker`) | 7 | 34 | 65 | 86 |
  | shares a name across blocks, right today (`taken`) | 248 | 127 | 981 | 321 |
  | used outside the function that declares it | 114 | 22 | 291 | 521 |
  | references to no variable (A4c's question) | 2,619 | 297 | 1,689 | 5,147 |

  The chosen names clash nowhere. Bad-variable rows by what would fix them (rows/references):

  | | a name | a declaration | already undeclared | no variable known |
  |---|---|---|---|---|
  | CoachRX 233 | 118 / 370 | 627 / 3,126 | 72 / 161 | 129 / 633 |
  | Equinox | 49 / 121 | 70 / 246 | 7 / 11 | 170 / 766 |
  | Expensify | 142 / 1,288 | 842 / 2,714 | 105 / 228 | 498 / 1,700 |
  | Discord | 273 / 1,268 | 383 / 1,357 | 60 / 335 | 403 / 2,464 |

  **Reading:** naming alone (A4b, A4c) reaches 582 of these rows; 1,922 need a declaration that is
  not printed. On CoachRX 233 nearly all of those (1,636 of about 1,780 variables) are one shape: a
  function that creates several scopes, each with its own `c0`, `c1`, …, printed with one set of
  declarations and stores (module 2670 `useGestureHandler`: four worklets, only the last one's
  values are stored).

  **Traced and fixed** (`wip/several-scopes`): `allocate_slot_names` let sibling scopes share generated
  names, as if each printed in a JS block of its own; the stores of all but the last were then
  dropped as overwritten. Clashes after it (`clash` / `homeless`): CoachRX 233 101 / 126, Equinox
  49 / 70, Expensify 129 / 823, Discord 276 / 325, CoachRX 230 32 / 74. Of Expensify's, about 520 are two
  modules' imports under one name (3864, 3633).

  **After `wip/one-import-name`** (`9b5364e`), clashes `clash` / `homeless`: CoachRX 233 51 / 56, Equinox
  34 / 12, Expensify 92 / 174, Discord 101 / 89, CoachRX 230 14 / 7. The 2,179 bad-variable rows of the five
  apps by what would fix them (rows / references):

  | | a name | a declaration | already undeclared | no variable known | other |
  |---|---|---|---|---|---|
  | CoachRX 233 | 50 / 224 | 55 / 239 | 59 / 131 | 132 / 652 | 16 / 38 |
  | Equinox | 34 / 100 | 12 / 53 | 2 / 2 | 170 / 766 | 5 / 9 |
  | CoachRX 230 | 14 / 68 | 7 / 26 | 2 / 3 | 141 / 551 | 8 / 18 |
  | Expensify | 83 / 1,067 | 109 / 664 | 77 / 183 | 523 / 1,771 | 43 / 754 |
  | Discord | 86 / 300 | 85 / 316 | 43 / 304 | 405 / 2,474 | 18 / 27 |

  **Measured again 2026-12-27** (`d0838c9`), rows / references by what would fix them:

  | | a name | a declaration | undeclared slot, register or parameter | no variable known (globals) | all |
  |---|---|---|---|---|---|
  | Equinox | 33 / 92 | 12 / 53 | 3 / 3 | 20 / 106 | 68 / 254 |
  | CoachRX 233 | 35 / 124 | 51 / 230 | 55 / 183 | 5 / 22 | 146 / 559 |
  | CoachRX 230 | 13 / 66 | 7 / 26 | 7 / 18 | 22 / 45 | 49 / 155 |
  | Expensify | 79 / 1,543 | 98 / 380 | 63 / 213 | 24 / 51 | 264 / 2,187 |
  | Discord | 76 / 244 | 82 / 301 | 26 / 207 | 50 / 90 | 234 / 842 |
  | all | 236 / 2,069 | 250 / 990 | 154 / 624 | 121 / 314 | 761 / 3,997 |

  **Reading, and the order (A4d first, the user's decision 2026-12-27).** Most of the declaration rows do
  print one: a `let` a late pass adds for a name nothing declares, tied to no variable. So the fault
  is before it. The wrong-variable rows (595, as the check prints them) by the reader's scope: found
  386, not found 165, in a circle of functions that create each other 44. A scope not found is
  guessed by level, and the guess can be a scope too small to have the slot (177 reads slot 6 of a scope
  of 2). A wrong scope can also go unseen by the check, which compares names with these identities.
- **A4b — slots named by the allocator.** Locals keep theirs. Unparsable and undeclared counts
  must not rise on any bundle.
- **A4c — locals named by the allocator.** Needs every local reference at codegen to carry an
  identity (5c's exit), else the allocator falls back to the spelling. Measure first in A4a.
  **Parameters are included:** step 4 of BINDING_MODEL.md prints `arg<i>` where a parameter's name
  clashes with another variable; the allocator takes the next candidate or renames the other.
  Names dropped for weak evidence (§9 there) stay candidates at the lowest rank, used only when
  nothing better exists.
- **A4d — declarations by identity** (also retires `shared_parents`, A2d's representative parent,
  and the self-creating exception). Writes counted per identity decide `let`/`const` and where;
  `copy_writes` / `relax_written_consts`, `extra_writes_from_nested_bodies`,
  `split_capture_and_local`, `drop_slot_lets_of_params` and the outer `written_first_vars` go,
  each with its fixture (`capture_local`, `param_slot`, `loop_reassign`, `shared_creators`,
  `inlined_counter`) passing and the codegen-side duplicate converted with it.
  Steps (2026-12-27), scopes before declarations, since a declaration follows its variable:
  - **A4d-i — a scope the graph finds is kept (`711e39a`).** An access above a closure's own scope was
    resolved and then left to the level walk. Sample `above_a_closure`.
  - **A4d-ii — functions that create each other (done, `c7e5c06`; sample `mutual_callbacks_above`):** the parent every way out of the circle agrees on
    (177). SELF_CREATING_SHARED_PLAN.md SC1 is the part of this that reads its own creation scope.
  - **A4d-iii — no guess (done, `b174f36`; sample `timer_from_generator`).** Measured after i and ii (log
    target `guess`): one access of the five apps was left to a scope too small for its slot, Sentry's
    time-to-display timer, a callback made one up from a block its generator parks (CoachRX 233 1563,
    and by the same fix Expensify 1279 and Discord 1064). It is placed now, and none is too small. The
    guesses left (CoachRX 233 82, Expensify 121, Discord 158) reach a scope that has the slot, but three
    of Expensify's, whose size is not known; on CoachRX 233 nearly all are in a function several
    creators share, which the render copies per creator. So no size rule was added.
  - **A4d-iv — the late `let` carries its variable,** which also clears slots nothing ever stores (an
    inlined call given fewer arguments: `undefined` is right there; 1677, 2366). Done in part: the slots
    nothing stores (`c801da7`, sample `argument_left_out`), for the copies of a shared body too
    (`8658240`, `18c388e`; samples `argument_left_out_block`, `_umd`, `_wrapper`). The other half,
    a bare `let` whose slot is stored under another name (done but for the case under v): a slot its
    owner never says has one name in every body (`8fe46c9`, sample `set_by_one_read_by_another`), a name
    freed after it was refused is asked for again (`7fe883f`), and a `let` made by name for an unset slot
    carries the slot (`9c082ea`).
  - **Names found on the way (`197cb54`, `7d42b08`):** a factory's partner calls take the names given
    earlier; a block's slot of the owner's name moves aside. Module 4073 of CoachRX 233,
    where the reader kept `closure_1_3`, was a name refused for a slot that gave it up right after (iv).
    **Measured again (2026-12-27, build `b174f36`, 591 rows / 3,344 references on the five apps):** a
    bare `let` whose slot is stored elsewhere is 44 of the lates' 52 (207 before A4d): 23 stored by other
    functions, 18 in a block's scope, 3 by the owner under another name. Never stored: 8.
  - **A4d-v — declarations from writes per identity,** and the passes above go. First case: a store to an
    enclosing scope's slot printed as a declaration of the storing function's own. A Promise executor
    prints `let closure_52 = arg0`, and the `closure_52(undefined)` around it calls nothing (CoachRX 233
    `tee`, F48280, slot 5 of the block F40507@661).
    **Done so far (2026-12-27, `4e5f91f` to the end of `wip/a4d-writes`):** the first case; what a pattern
    assigns is seen by every pass that collects names or slots (`131f803`, `5cf360b`, `0f841cd`); names
    of blocks and functions that print in one body stay apart (`8609c18`, `cc9e5c2`, `62ecb5c`); a module's
    variable and a method's result do not take one name (`d86afbd`, `192f4b7`).
    **Left:** functions that create themselves and read their own scope (Expensify 1690, 15 rows; CoachRX 233
    2366), slots nothing places, and host globals read off `globalThis` (STATUS.md).
- **A4d2 — enforce I1/I2** (was K4.7). A closing pass; the identity check's counts go to zero and
  its ceiling becomes zero. With the allocator in place it is the invariant's proof, not a repair.
- **A4d3 — retire the spelling** (was K4.8). The placeholder parsers are no longer consulted where
  a `Var` has an identity; PLAN.md C8's ordering prose reviewed; P1b's `NameSource::Debug` becomes
  a candidate like any other.
- **A4e — the rest of §1's patches:** `stamp_merged`, the hoister's `stay_at_sites` (with A2d's
  re-check), each deleted with its defect class's fixture passing.

Exit: the patches listed in §1 deleted; consts written 0 and unparsable modules 0 (Discord's
`_fireSurveyAction` included); I1 and I2 at their floors with the remaining rows explained; v96 and
v98 measured.

## 5. Order and size

§3 → A0 → A1 → A2 → A3 → A4. A4 depends on A3 being complete for the passes that name. Plan B
could start once A3 step 5 was done (it did, 2026-12-21).

## 6. Risks

- **Churn.** A2–A4 change names across whole bundles; judge by counts and the oracle, read changes
  by class.
- **Half-converted passes.** A pass that builds a `Var` by name only reintroduces the bug; the
  guard is the check.
- **v96.** From A3 on, every v96 change is a read class with a reason.
- **The cache.** Bump `CACHE_VERSION` at each step that changes `Var` or `ClosureContext`.
- **Run time.** Identities add a field to every variable and the allocator is whole-program; keep
  the Discord run flat or record why not.
- **Planless paths.** Single-function decompilation has no closure context; it keeps levels until
  A3 gives it identities of its own, and must keep working throughout.
