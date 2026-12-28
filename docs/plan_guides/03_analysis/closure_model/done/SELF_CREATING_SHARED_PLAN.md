# Impl plan — shared functions that create themselves

> **Archived 2026-12-27.** The full plan, with every finished stage. What is still open (SC1, SC2b) is in
> [../SELF_CREATING_SHARED_PLAN.md](../SELF_CREATING_SHARED_PLAN.md).
> Figures below are history, each with its date or commit; current ones are in [STATUS.md](../../../STATUS.md).

Status: **SC0, SC2a, SC2c, SC3 landed (2026-12-18 to 2026-12-21). Open: SC1 (blocked) and SC2b
(research).** Split out of IDENTITY_PLAN.md A2c (Expensify F71548).

> Compacted 2026-12-24. The full text (the jQuery listing, per-stage numbers) is in git at
> `f7a701d`: `git show f7a701d:docs/plan_guides/03_analysis/closure_model/SELF_CREATING_SHARED_PLAN.md`.

## 1. The case

jQuery's `inspectPrefiltersOrTransports` (Expensify F71548): `hermesc -O` inlines `inspect`
twice, so F71548 builds two block environments, each with its own `selected`, and creates the
`each` callback (F107458) in both; the callback calls `inspect` again, also inlined, so F107458
creates itself. Its `selected = …` writes whichever block it runs under. The output had one
body with one parent (none installed for a self-creator), an undeclared `closure_130_0`, and
shared-body copies skipped the function (a copy would have to create a copy of itself).

## 2. Stages

- **SC0 census** (landed 2026-12-18, `3e1e333`): `ir_gen.rs` logs `shared, creates itself:
  a/b/c/d` (a: several scopes of one creator; b: several creators, mostly mutual pairs; c: only
  its own scope beyond one creator; d: other) and a `SC0 F..` trace line per function.
- **SC1 the parent for (c): blocked (checked 2026-12-19).** Installing the single outside
  creation scope as parent would be right only for a function that reads level 2 and up. Every
  (c) function in CoachRX 233 (14) and Expensify (14) also reads level 1, its creation block,
  filled just before it creates itself (d3-ease's `elastic`); one declaration would turn today's
  undeclared `closure_1 * closure_2_1` into a silent wrong value. None reads only level 2+.
- **SC2 copies that recurse: not finite and exact as written.** A copy for an inner creation
  must be declared inside its creator and itself builds the block again, so it needs a copy of
  its own without end; mapping the inner site onto "the copy itself" is wrong from depth three.
  The exact finite form is the source's helper, which hermesc deleted.
- **SC2a census for rebuilding the helper** (landed 2026-12-19, `helper_census.rs`,
  `RUST_LOG=helper_census=trace`): CoachRX 24 families / 80 sites, Expensify 28 / 88; the copies
  are not one body with different arguments (hermesc optimised each against its call), so a
  syntactic `generalise` cannot rebuild them.
- **SC2b — open, research.** Take the copy inside the function itself as the helper's body and
  prove every other site an instance of it, up to constant folding and copy propagation: a
  matcher by value, not syntax. Then a synthetic function in the scope every creation block
  hangs from, the family's closures moved into it, each site replaced by the call. Until then
  the failure stays loud (undeclared names), preferred to a copy silently wrong past depth two.
  Also SC2b's since BINDING_MODEL.md step 3 (2026-12-24): self-creating families read on several
  scopes keep the old refusal (renaming them per stamp traded names in Discord's
  `notifyEventProcessors` and module 849).
- **SC2c a factory over the creation scope** (landed 2026-12-20, `transforms/creation_factory.rs`,
  after W16f, before W16g). For a family that only reads its creation scope's slots, and whose
  slots nothing writes after the creation: one synthetic declaration
  `function optional_of(pattern) { return function optional() { … optional_of(obj) … }; }`
  (ids from `0x3000_0000`), slot reads turned into parameters, every site `optional_of(obj)`.
  `inlined_recursive` passes on v98/v99; corpus snippet `inlined_recursive_deep` round-trips on
  v96/v98/v99. Refused and left loud: "reads several scopes", "a slot is not filled once before
  the site", "writes a captured slot".
- **SC3 (b) and mutual families** (landed 2026-12-21): functions that create each other are one
  family (each member gets its factory or none does; a site calls the partner's factory by name);
  a scope above every outside creator is read as itself; "filled before the site" goes by path;
  a factory parameter is never a placeholder (`{name}Env`). Corpus snippet
  `mutual_recursive_inlined` round-trips. Factories: CoachRX 233 7, Expensify 8, Equinox 0. Still
  refused then: slots written after the creation (7 / 6), families reading several creation
  scopes (8 / 10). Plan B B3a later gave ts-pattern's family its factory.
- **SC4 two more shapes** (landed 2026-12-27, `creation_factory/filled.rs`, `creation_factory/lowered.rs`): a slot the
  function writes only under `if (!slot)`, handed over full to the inner creation (lodash's `merge`; fixture
  `self_creating_fills_stack`), and a function made ahead of the slots it reads, moved down to its first use when
  nothing on the way runs code, the slot holding it a `const` of the factory (`createHybrid`; fixture
  `self_creating_before_its_slots`). Neither proof holding, it stays loud.

## 3. Not in scope

The level cap (`MAX_LEVEL`, blocks sharing builder level 255): IDENTITY_PLAN.md A2c.
