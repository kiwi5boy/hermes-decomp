# Plan A, open part — scope and variable identity

> **State and latest numbers: [STATUS.md](../../STATUS.md).** The full plan, with every finished stage
> (A0, A1, most of A2, A3 steps 1–5b, A4a, A4d-i to iii) and what each measured, is
> [done/IDENTITY_PLAN.md](done/IDENTITY_PLAN.md). Stage names are the same in both; code comments
> that name a stage not listed here mean that file.

**Goal.** Every environment access names its scope, and every variable has an identity from the
moment it exists to codegen; names are chosen once, at the end, from identities. The invariant this
serves is in [README.md](README.md).

**The rule for every step.** Identity may *narrow* a decision where the narrower answer needs no new
name. It must not *split* one printed name into two variables until names come from identities (A4).
Where an identity is missing, the decision falls back to the name.

## A2c3 — accesses the scope graph does not place

`GetClosureEnvironment` is placed. Left, for the level model to answer (Expensify / Discord,
2026-10-30): the closure is unresolved and the chain broken (354 / 350), paths disagree or nest too
deep (146 / 39), resolved but not on the chain (59 / 40). Counted again at `b78aee5`: CoachRX 233
1,932 closures unresolved, 201 off the chain and 7 others; Equinox and CoachRX 230 none unresolved. Exit: every bucket counted by cause, and
the level model answering only what is counted.

## A3 — an identity for every variable, what is left

- **5b, `separate_copy_names`:** one creator holding several live copies needs their names apart.
- **5c, passes that still rename by spelling.** Exit: the guard (`slots=debug`, `--no-cache`) reads 0
  at every checkpoint from W6 on. At `b78aee5` it reads 0 after W6 in Equinox, CoachRX 230 and
  CoachRX 233 (it was 397 in Equinox and 129 in 233). Later checkpoints do not: Equinox 14 after W16h
  and 2,311 at codegen, CoachRX 230 13 and 1,854, CoachRX 233 30,882 after W16g and 81 at codegen.
  Expensify 9 after W6 (242 on 2026-12-21) and 96 at codegen; Discord 5 and 28 (`0f68365`).
- **A3 exit:** the guard and the dropped-stamp census at 0, I1 at the shared-body floor, a passing
  fixture for the defect class of each patch deleted.

## A4 — names at codegen

Naming passes stop renaming text and record candidate names per identity, with their rank. One
allocator assigns final names per scope after the shared-body copies exist: a name visible in a
nested scope is reserved there, and two identities never get one name. The shadow allocator (A4a,
`closure/bindings/shadow.rs`) runs today and only logs. On 2026-12-27 it said, of 761 bad rows then:
236 need a name, 250 a declaration, 154 are undeclared slots or registers, 121 have no known
variable. Most have been fixed since by A4d and small fixes.

**Measured again 2026-12-28: 46 rows, each read in the output.** 26 are harmless: two variables of one
value (imports copied twice, SheetJS's `last3`), the wrapper named `global`, `throw __exception` after a
call that always throws. 20 print wrong code:

| Cause | Rows | Where |
|---|---|---|
| Fixed (`pipeline/context/hidden_names.rs`): two variables under one name | 7 | CoachRX 233 1894 (redux-thunk's extra argument), 1977 `closure_3` (abort reason), 3679 `items`; Expensify 2471 `emit` (2), 6774 `item10616`; Discord 5940 |
| Fixed: two slots under one `let` at a module's top level | 1 | Discord 4502 `_createSuperInternal` |
| Fixed: every copy of a function that makes itself called the first one's callback | 1 | Discord 4990 (zustand `persist`) |
| Fixed: a slot nothing places (`closure_unknown_N`) | 5 | Expensify 6959 (2), 7875; Discord 1947 (2) |
| Fixed: a `catch` reads a register its `try` or the code before it set | 3 | Metro's `guardedLoadModule` (CoachRX 233, Expensify), jQuery's `matchesSelector` (Expensify 2143) |
| Fixed: a closure counted in an arm that is not printed | 1 | Discord 10939, joi's class read as `closure_1_0` |
| Fixed: a copied block without its `try` | 1 | Discord 117, React's `captureCommitPhaseError` |
| Fixed: a generator that never yields, left raw | 1 | Expensify 10988 `_loop2` |

- **A4b — slots named by the allocator: closed, not built (2026-12-28).** The shadow allocator, run on the
  output at `7e37896`, would change almost nothing; what it was for has been fixed since. Variables:

  | | Equinox | CoachRX 233 | CoachRX 230 | Expensify | Discord |
  |---|---|---|---|---|---|
  | all | 434,585 | 255,189 | 230,628 | 926,486 | 1,308,439 |
  | two under one name (`clash`, `homeless`) | 0 | 2 | 1 | 6 | 7 |
  | several names (`split`) | 1 | 6 | 0 | 4 | 1 |
  | better evidence for the slot (`weaker`) | 28 | 7 | 18 | 57 | 81 |
  | right today (`taken`) | 9 | 63 | 4 | 163 | 99 |
- **A4c — parameters that clash.** Reduced: no allocator. A parameter whose name a capture, local or slot
  has prints `arg<i>` today (Equinox 87, CoachRX 233 87, CoachRX 230 58 parameters at `b78aee5`); it now
  takes its own name with a number (`value2`), done 2026-12-28. Names dropped for weak evidence stay dropped.
- **A4e — cleanup: closed 2026-12-29.** A4d (declarations by identity) is merged into this step: its i to iii are done, and
  most of iv and v. No output defect waits for any of it. Left:
  - functions that create themselves: no bad row left (2026-12-28). All 242 (54 CoachRX 233, 87 Expensify,
    101 Discord, none on v96) are created on scopes of the same size at every site. The 11 whose sites
    store different slots are read: all are right, four of them (33215, 39842, 80162, 107458) after a fix.
    Circles of more than two functions (40, up to 9 in Discord) have no bad row;
  - the passes it replaces. `split_capture_and_local` and the outer `written_first_vars` changed nothing
    any more and are gone (2026-12-28). Switched off one at a time, the others still do work:
    `drop_slot_lets_of_params` (18 `let`s that redeclare a parameter, CoachRX 230 14 and Equinox 4: v96
    `async` functions), `copy_writes` / `relax_written_consts` (`const`s a shared body's copy assigns;
    18 lines in CoachRX 233, and a fixture fails), `extra_writes_from_nested_bodies` (1,000 to 1,700
    lines an app: every `let` a closure assigns). They go when the declaration is decided by identity.
    `shared_parents` was not tried: it is a table many passes read, not a pass.
  - **measured 2026-12-29** (`0e15b11`): 31 switches over the naming and declaration passes, each turned off
    alone on Equinox and both CoachRX versions; the 13 that changed under 40 lines on Equinox and CoachRX
    233 also on BlueWallet, Rocket.Chat and Expensify. Three change no line in any of the seven apps,
    together. Two of them are gone: `separate_same_spelled_slot_stores` and the W16b call of
    `repair_switch_clobbers` (the render call does the work). The third, `bind_parked_slots`, stays: it
    declares the slots of a machine left raw, and no app has one today. The others all still change
    output and stay. `drop_slot_lets_of_params` had no test; the fixture `async_param_kept` (v96) is one.
  - I1 and I2 are not enforced (was A4d2). At codegen I1 is 0 or 1 and I2 58 to 138 in the four apps
    counted (Equinox, CoachRX 233, BlueWallet, Rocket.Chat). About ten rows were read in the output and
    all are right. They compare names per function; the wrong-variable check (`bindings.rs`, gated by
    `scripts/build/bad_variables/`) resolves each printed reference, and lists none of them. Use that one.
  - retire the spelling (was A4d3). The placeholder parsers are no longer asked where a `Var` has an
    identity; debug names (P1b, [PLAN.md](PLAN.md)) become a candidate like any other.
  - the remaining patches: `stamp_merged`, the hoister's `stay_at_sites`.

Exit: those patches deleted, consts written and unparsable modules 0, I1 and I2 at their floors with
the remaining rows explained.

## Left over from the binding design pass

Background is in [done/BINDING_MODEL.md](done/BINDING_MODEL.md), by section.

- **Class method bodies (§7)** are built at IR generation and no visitor walks them, so their stores
  between two variables of one spelling are still dropped.
- **`closure_N` pairs (§6, §7):** two environments' slots both print `closure_N`, and the store
  between them is lost at render.
- **Discord's style attributes (§7):** `transform`, `transformOrigin`, `fontVariant` and
  `aspectRatio` share one name with no store joining them. Cause unknown.
- **About 1,200 good parameter names stay lost (§9),** by estimate from a sample: nothing tried tells
  them from the wrong ones.

## Risks

- **Churn.** Names change across whole bundles. Judge by counts and the module oracle, and read the
  changes by class; on v96 every change is a class with a reason.
- **Half-converted passes.** A pass that builds a `Var` by name only brings the bug back; the guard
  is the check.
- **The cache.** Bump `CACHE_VERSION` at each step that changes `Var` or `ClosureContext`.
- **Single-function decompilation** has no closure context and keeps levels; it must keep working.
