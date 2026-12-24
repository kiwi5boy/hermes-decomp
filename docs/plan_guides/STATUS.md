# Status: what is open, and where its numbers come from

One page for every open item across the plan docs. Plan docs hold the design and the history;
this file holds the state, and the latest number with the commit it was measured on. When an
item changes state or gets a new number, update its row here. Don't add a running total to the
plan doc.

Last updated 2026-12-23, `feat/s3` at `f653baf`.

## Process rules

- **One branch at a time per subsystem.** The closure naming code is one subsystem: the closure
  context, `call_originals`, `shared_bodies` / `shared_body_variants`, `inlined_slices`,
  `creation_factory`, the naming passes W6–W12 and the declaration pass. Fixes there interact
  even when their merges are clean, as `wip/item-name` and `wip/parent-cycles` did in
  `shared_bodies.rs`. Branches in different subsystems may run in parallel: generators and
  structuring, output defects, the write path, tooling.
- **Every comparison is against the latest `feat/s3` snapshot**, and every number names the
  commit it was measured on. A number taken against an older build says "as of <commit>" and
  isn't used to attribute a change.
- **A new undeclared name counts, even when the total falls.** A fix that removes some names
  and adds others is a trade. Read the added names before merging (`wip/parent-cycles`'s first
  round removed some and added `c32` and `c02`).
- **The gate tooling** (docs/GATES.md): the per-name undeclared check runs in every ratchet
  (`scripts/build/undeclared_names.sh check|lower|accept`); `snapshot.sh` records a `feat/s3`
  baseline (latest: `C:/src/hd-snapshots/52e0d88239ba`, same decompiler code as `f653baf`);
  `compare_snapshot.sh` diffs a branch against it; `gates.sh --sample` checks 14 sample
  modules. Large runs take the lock in `scripts/measure/large_lock.sh`.

  Until they land, the rules above are kept by hand.

## Order of work (decided 2026-12-23)

Closure naming is one subsystem, so these run one after another. Plan B depends on Plan A
through A3 step 5 (shared bodies by identity). That step's 5b was never finished, and B3 was
started ahead of it. BINDING_MODEL.md option (c) steps 1–3 finish it, so they come before the
rest of B3.

1. **Done:** the gate tooling (merged 2026-12-23). `wip/parent-cycles` (`66baf57`) is rebased onto step 3 as `wip/parent-cycles2` (`42d49f4`), not merged: one Discord name traded (PARENT_CYCLES_PLAN.md §8)
   below and re-measure.
2. **BINDING_MODEL.md §5 steps 1–3:**
   - the log-only census of `x = x` drops between different identities (done, §6);
   - keep those stores, and split the names, one drop site per commit (done on
     `wip/binding-step2`, §7; class-method bodies still drop by spelling);
   - each shared-body copy names its slots from its own creator's references (A3 step 5b;
     acceptance is the stall-timer case from `ad3dd74`) (done on `wip/binding-step3`, §8: the
     stall timer writes `startUploadTask`'s own `stalled`; `inlined_retry_stall` still fails on
     the parent cycle, which `wip/parent-cycles` now rebases onto).
3. **The rest of B3** (INLINED_HELPERS_PLAN.md):
   - B3c and the parked level-two factories, measured against the four B3 fixtures still on
     `KNOWN`;
   - B3b naming, through identities, not a new naming pass.

   The exit: ts-pattern's matchers call one `chainable`.
4. **B4:** placement, evaluation order, TDZ.
5. **BINDING_MODEL.md §5 steps 4–5:** ranks for parameter and local names, then A4a's shadow
   allocator, before deciding on A4b–A4e.

## Gate state at `f653baf`

- Full gate: passed, on `RATCHET_JOBS=1 bash scripts/build/gates.sh --nextest`, without the
  large bundles.
- Round trip: 262 pass, and its one failure is on the known list.
- Discord and Expensify ratchets: last run on each branch before it merged (`4d63ff2`,
  `58eb7cb`). Both were at every ceiling.

Ratchet ceilings (`scripts/build/output_baseline.tsv`):

| Bundle | Unparsable | Consts written | Raw machines | Lost blocks | Unrecovered for-in |
|---|---|---|---|---|---|
| Equinox 11.48.0 | 0 | 1 | 0 | 4,759 | 1 |
| CoachRX 2.1.233 | 0 | 1 | 2 | 1,812 | 0 |
| CoachRX 2.1.230 | 0 | 0 | 0 | 1,553 | 1 |
| Expensify 9.5.14-3 | 0 | 1 | 10 | 7,483 | 1 |
| Discord 350.8 | 0 | 0 | 23 | 5,462 | 4 |

Undeclared names, the nearest measurements. No run of `f653baf` as a whole has been made yet;
the first `snapshot.sh` run will replace these:

| Bundle | Count | Measured on |
|---|---|---|
| Discord (whole file) | 2,461 | `58eb7cb` (`item10010` fix; 2,481 on its base `eb5ca2a`) |
| Discord (whole file) | 2,489 | `4d63ff2` (guarded copy, based on `cb69934`) |
| Expensify (per module) | 11,169 | `cb69934` |
| CoachRX 2.1.233 (per module) | 1,493 | `cb69934` |

## Open items

States: **in progress** (on the named branch), **open** (planned, nobody on it), **parked**
(tried, with the reason recorded), **research** (needs a design before code).

### Closure model and naming (one subsystem: one branch at a time)

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| Functions creating each other: placing the one outside creator, then naming the shared body against that creator's scope | [PARENT_CYCLES_PLAN.md](03_analysis/closure_model/PARENT_CYCLES_PLAN.md) §7 | on `wip/parent-cycles2` (`42d49f4`), not merged: §8. The placement is on step 3, and B2 calls a guarded whole-body copy by name (`inlined_retry_stall` passes, off KNOWN); one trade left: the retry printed at its site names its locals and its copies' reads against what it captures (`inlined_retry_load` on KNOWN) | as of `42d49f4` against `7fc1f52`: undeclared CoachRX 1,326 → 1,321, Expensify 10,848 → 10,841, Discord 5,462 → 5,449 with `closure_1` ×1 new in module 1450 (`f157107` gone); copies called up by `handleEntries` in each. |
| The design pass on name binding | [BINDING_MODEL.md](03_analysis/closure_model/BINDING_MODEL.md) | adopted 2026-12-23: option (c); step 1 done (BINDING_MODEL.md §6, `wip/binding-census`): about 200–250 silent merges a bundle are worth stopping, against 30k–70k merges on purpose; step 2 done (§7, `wip/binding-step2`): a same-spelled store is kept, and the local named apart, unless the merge provably reads the same; fixture `two_locals_one_spelling`; step 3 done (§8, `wip/binding-step3`): shared-body copies named per stamp from each creator, no representative scope; CoachRX 233 undeclared 1,477 → 1,326, Expensify 11,100 → 10,848, Discord 5,726 → 5,462, no new names; step 4 next | at `52e0d88239ba`: codegen drops between two identities Equinox 52 / CoachRX 96 / Expensify 143 / Discord 192 distinct pairs |
| Shared bodies by identity: the rest of 5b (`separate_copy_names`, the rename half of `shared_body_variants`) | [IDENTITY_PLAN.md](03_analysis/closure_model/IDENTITY_PLAN.md) A3 step 5b | done in the main (2026-12-24, BINDING_MODEL.md §8): no representative scope; left: `separate_copy_names` (copies in one creator), self-creating families read on several scopes (SC2b) | I1 at codegen, as of 2026-12-20: Equinox 45, CoachRX 233 39, Expensify 53 |
| Unplaced captures after W6 | IDENTITY_PLAN.md A3 step 5c, second round | open | as of 2026-12-21: Equinox 397 / CoachRX 129 / Expensify 242 |
| … `closure_unknown_N` (environments in a parent's slots 0 and 1) | IDENTITY_PLAN.md 5c; INLINED_HELPERS_PLAN.md B3 | open | CoachRX 114, as of 2026-12-21 |
| … Equinox's generator wrappers whose creator is lifted away | IDENTITY_PLAN.md 5c | open | Equinox 397, as of 2026-12-21 |
| A3 exit: the identity guard at 0 at every checkpoint from W6 on | IDENTITY_PLAN.md A3 exit | open | gated on the three rows above |
| Accesses the scope graph doesn't place | IDENTITY_PLAN.md A2c3 | open | level model answers Expensify 559 / Discord 429 accesses, as of 2026-10-30 |
| The shared-parent install out of the tree | IDENTITY_PLAN.md A2d | open, moved to A4d | as of 2026-10-30 |
| Names at codegen: A4a shadow allocator, A4b slots, A4c locals, A4d declarations, A4d2 I1/I2, A4d3 retire the spelling, A4e | IDENTITY_PLAN.md A4 | open, not started | none |
| C10: late renamers by text; `closure_N$K` refused by the declaration pass | [PLAN.md](03_analysis/closure_model/PLAN.md) C10; IDENTITY_PLAN.md 5a | open | experiment numbers in IDENTITY_PLAN.md 5a, 2026-12-21 |
| Placeholder names passed along as real ones (`itemNNNNN` from for-of; member-based guesses like `guildId` and `userId`) | [S3_PARKED_ENV_PLAN.md](03_analysis/closure_model/S3_PARKED_ENV_PLAN.md) S3.3 (paragraph of `58eb7cb`) | open | the `is_generic_name` change tried on `58eb7cb` gave a worse name and was reverted |
| Plan B, B3a level two: factories over level-2 slots (`inlined_self_node`, `inlined_mutual_pair`, both on KNOWN) | [INLINED_HELPERS_PLAN.md](03_analysis/closure_model/INLINED_HELPERS_PLAN.md) B3a | parked | 12 / 15 level-2 reads stay unknown in CoachRX / Expensify, as of 2026-12-22 |
| Plan B, B3b naming, B3c self-creating families, B4 placement and order | INLINED_HELPERS_PLAN.md B3b, B3c, B4 | open | none |
| Sibling blocks at a function's top level share one namespace | INLINED_HELPERS_PLAN.md B3a ("Level two, investigated") | parked, branch `wip/flat-block-names` (`26f8a16`) | as of 2026-12-22: CoachRX per-module undeclared 1,501 → 1,504, Expensify 11,204 → 11,211; needs re-measuring |
| `fn39459_of` … `fn39462_of` referenced and never declared | INLINED_HELPERS_PLAN.md B3a | open | 8 references in CoachRX, every build since S3 |
| d3-interpolate `hue`: `let diff1` declared in both branches | INLINED_HELPERS_PLAN.md B2 | open | CoachRX 1 name |
| SC1: the parent for plain recursion through a helper | [SELF_CREATING_SHARED_PLAN.md](03_analysis/closure_model/SELF_CREATING_SHARED_PLAN.md) SC1 | blocked: every case also reads level 1 | as of 2026-12-19 |
| SC2b: a helper rebuilt by value | SELF_CREATING_SHARED_PLAN.md SC2b | research | none |
| `capture_vs_local` (v96): a capture beside a local of one name | `scripts/build/roundtrip_known_failures.tsv`; IDENTITY_PLAN.md A4d2 | open, waits for A4 | the one known round-trip failure |

### Generators and structuring

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| Machines still raw: F147365 (`.return` side runs through a shared block); F155695 and F155437 (`for...of` in `try`/`finally`) | [LATER_FIXES_PLAN.md](04_transforms/LATER_FIXES_PLAN.md) L5 | open | raw ceilings 0 / 2 / 0 / 10 / 23 at `f653baf` |
| The rest of G3b: a `finally` with a branch or a `yield`, CFG-lift refusals | [GENERATOR_LIFT_PLAN.md](04_transforms/GENERATOR_LIFT_PLAN.md) G3 open items 1 | open, re-count before planning | counts there are from 2026-11-01 |
| Short-circuit shapes left from G3d (`(a && b \|\| c) && d`, the same in a loop) | GENERATOR_LIFT_PLAN.md G3 open items 3 | open, needs snippets | none |
| Lost blocks (a trend) | GENERATOR_LIFT_PLAN.md G3 open items 4 | ratchet | ceilings in the table above |
| A raw `for...of` over an array tests the iterator for `undefined` | LATER_FIXES_PLAN.md L5; `tests/fixtures/machinery/raw_machines.js` | open | pinned as is |

### Output defects outside the environment model

| Item | Plan doc | State | Latest numbers |
|---|---|---|---|
| `env_model.rs` KNOWN `other:` rows: `lang_async_iteration` 98/99, `lang_class_private` 98/99 (static brand), `lang_destructuring` 96/98/99, `lang_object_literals` 98/99 (`super`), `class_super` 98/99 | [OUTPUT_DEFECTS_PLAN.md](04_transforms/OUTPUT_DEFECTS_PLAN.md) | open | 11 rows at `f653baf` |
| Consts written | OUTPUT_DEFECTS_PLAN.md; IDENTITY_PLAN.md A4 exit | open | 1 / 1 / 0 / 1 / 0 at `f653baf` |
| `nested_destr` on v59, v60, v62, v71 | LATER_FIXES_PLAN.md "No plan needed here" | skipped unless those versions matter | 4 rows not checked |

### Read and write path

These are unchanged in this session. Their state lives in each plan's own status line; see the
table in [README.md](README.md) § The lineage.

| Item | Plan doc | State |
|---|---|---|
| String packing P3, P4 | [06_write/string_packing/PLAN.md](06_write/string_packing/PLAN.md) | open |
| Relocation P3 | [06_write/relocation/PLAN.md](06_write/relocation/PLAN.md) | waits on a named trigger |
| Unmodeled regions P1b, P4, P6 | [01_read/unmodeled_regions/PLAN.md](01_read/unmodeled_regions/PLAN.md) | open; P1b waits on the closure model |

### Tooling

| Item | Where | State |
|---|---|---|
| Per-name undeclared gate, `snapshot.sh`, compare, sample modules | docs/GATES.md | done 2026-12-23; a quick tier for Discord/Expensify isn't possible (whole-program analysis is 50 of Discord's 58 minutes) |

## Done, most recent first

- **Guarded copy** (`4d63ff2`, merged at `f653baf`): `dispatchOrResetSocket` is called at 186 of
  186 copies, and Discord copies called reach 344. See GUARDED_COPY_PLAN.md.
- **`item10010`** (`58eb7cb`, merged at `41dd734`): a shared body reads the creator's parameter
  that filled its slot. Discord undeclared 2,481 → 2,461 on that branch.
- **Plan B, B2** (`cb69934`, merged at `0a6f095`): originals called. Copies called: Discord 339,
  Expensify 98, CoachRX 33, as of `cb69934`.
- **Plan B, B0, B1a–B1c, B3a steps 1–2** (2026-12-21/22).
- **IDENTITY_PLAN A3**: steps 1–3, 4.0–4d, 5a, 5a2 and part of 5b (2026-11-03 to 2026-12-20);
  5c first and second rounds (2026-12-21).
- **SELF_CREATING_SHARED_PLAN**: SC0, SC2a, SC2c, SC3.
- **LATER_FIXES_PLAN**: item 1, L1, L2, L3, L4, L5's `gen_delegate` and
  `gen_try_catch_finally`.
- **GENERATOR_LIFT_PLAN**: G0, G1, G2, G3a, G3c, G3d (most of it).

## Closed plans

Each is marked closed at its top, and its open items moved to the plan named there. They stay
where they are because many documents link to them.

- [K4_PLAN.md](03_analysis/closure_model/K4_PLAN.md) → IDENTITY_PLAN.md (2026-10-30)
- [V98_ENV_PLAN.md](03_analysis/closure_model/V98_ENV_PLAN.md) → IDENTITY_PLAN.md (2026-10-30)
- [S3_PARKED_ENV_PLAN.md](03_analysis/closure_model/S3_PARKED_ENV_PLAN.md) → IDENTITY_PLAN.md
  (2026-10-30). Its S3.3 placeholder-naming note is a row above.
- [EARLY_STAMPS_PLAN.md](03_analysis/closure_model/EARLY_STAMPS_PLAN.md): done (2026-10-30)
- [GUARDED_COPY_PLAN.md](03_analysis/closure_model/GUARDED_COPY_PLAN.md): done (2026-12-22)
