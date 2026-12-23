# Impl plan — shared functions that create themselves

> **Current state and latest numbers: [STATUS.md](../../STATUS.md).** The figures below are history,
> each tagged with the date or commit it was measured on. Update STATUS.md, not this file,
> when a number changes.

Status: **proposed (2026-10-30); placed 2026-11-03.** Split out of IDENTITY_PLAN.md A2c, whose
exit names the case (Expensify F71548). A2c1 built every block scope by its creation site; this
is the half A2c cannot close by itself.

**Where it sits** (the overall order in `../../04_transforms/LATER_FIXES_PLAN.md`): SC0 and SC1
right after IDENTITY_PLAN.md A3 step 3, before L5. SC2 and SC3 are done inside A3 step 5b
(shared bodies by identity), not before it: SC2's change is the shared-body rename table going
per creation site, and 5b rewrites that table by identity; built on today's name-based copies it
would be built twice. Today's failure is loud (an undeclared `closure_130_0`, a store to a
placeholder), not a silent wrong value, so waiting costs little. The `inlined_recursive` env
fixture, KNOWN today, is the acceptance test of SC2 and 5b both.

## 1. The case

jQuery's `inspectPrefiltersOrTransports` (Expensify F71548):

```js
function inspectPrefiltersOrTransports(structure, options, originalOptions, jqXHR) {
  var inspected = {}, seekingTransport = structure === transports;
  function inspect(dataType) {
    var selected;
    inspected[dataType] = true;
    jQuery.each(structure[dataType] || [], function (_, prefilterOrFactory) {
      var dataTypeOrTransport = prefilterOrFactory(options, originalOptions, jqXHR);
      if (typeof dataTypeOrTransport === "string" && !seekingTransport && !inspected[dataTypeOrTransport]) {
        options.dataTypes.unshift(dataTypeOrTransport);
        inspect(dataTypeOrTransport);
        return false;
      } else if (seekingTransport) {
        return !(selected = dataTypeOrTransport);
      }
    });
    return selected;
  }
  return inspect(options.dataTypes[0]) || !inspected["*"] && inspect("*");
}
```

`hermesc -O` inlines `inspect` twice into F71548, so F71548 builds two block environments,
each holding its own `selected`, and creates the `each` callback (F107458) in both. The
callback calls `inspect` again, which the compiler also inlined into the callback, so F107458
creates itself as well. Its store `selected = dataTypeOrTransport` writes level 1: the block
of whichever creation it runs under.

What the output gets wrong today:

- F107458 has one body and one parent. The scope graph gives it three creation scopes (two
  blocks of F71548, its own block); `plan_env_levels` sees a creator at or below itself
  (`creates_itself`) and installs **no** parent, so its slot reads take the level model's
  walk, and its store `selected = ...` prints as `closure_0$2 = tmp2`.
- Shared-body copies (S3.3, `shared_bodies.rs`) render one copy per creation scope, renamed
  onto that scope's slots. They skip a function that creates itself: the copy would have
  to create a copy of itself, and the rename table is per (creator, scope).
- Since A2c1 both blocks of F71548 exist, so the second copy's read of `selected` is a slot
  of a real scope, but nothing writes it under that name: it still prints as the undeclared
  `closure_130_0`.

Scale: Expensify has 29 shared functions that create themselves (`shared: functions that
create themselves` in the scope-graph census); Discord and v96 are to be counted.

## 2. Stages

- **SC0 — census.** Per bundle: self-creating shared functions, split by (a) created on
  several scopes of one creator (copies, like F71548), (b) on scopes of several creators,
  (c) only on its own scope beyond one creator (plain recursion through an inlined helper).
  Count the undeclared names and `closure_L_S` placeholders each one's family prints. A
  function in (c) with one outside creation scope needs no copy at all: the outside scope is
  its parent and the inner creation reads the same chain.
  *Landed 2026-12-18 (3e1e333):* `ir_gen.rs` logs `shared, creates itself: a/b/c/d` and a
  `SC0 F..` trace line per function; inner creators include mutual recursion. Expensify,
  before that refinement: a 4, b 23, c 1, d 1 (b is mostly mutual pairs). The output is
  unchanged (it is a census). SC1 not started.
- **SC1 — the parent for (c).** Install the single outside creation scope as the parent
  where every inner creation reaches the same scope one level up. Exit: (c) reads by scope,
  not by the level walk; undeclared not rising on any bundle.
  *Checked 2026-12-19, not done:* the condition holds (the inner block is created on
  `closure2`, the outside scope's parent), but every (c) function in CoachRX 2.1.233 (14) and
  Expensify (14) also reads level 1, its creation block, which the function itself fills
  before creating itself on it (d3-ease's `elastic`: `custom` inlined into `amplitude` and
  `period`). One declaration with the outside scope as parent reads the outside block from the
  inner creations too: today's undeclared `closure_1 * closure_2_1` would become a silent
  wrong value. A (c) function that reads only level 2 and up is safe with SC1; none was found.
  The rest are SC2 (copies that recurse).
- **SC2 — copies that recurse.** A copy of F107458 for block B creates, inside itself, the
  copy for its own block (the inlined `inspect` builds a fresh block per call, so the inner
  creation is the function's own scope, not B). The rename table becomes per creation site
  (A2c1's key): the outer creation sites in F71548 map to the two copies, the inner site in
  the callback maps to the copy itself. Exit: F71548 prints two callbacks, each writing its
  own block's `selected`, with no `closure_130_0`; a round-trip snippet of the jQuery shape
  added to the corpus and passing on v96 and v98.
  *Re-read 2026-12-19: as written, SC2 cannot be both finite and exact.* An inner creation
  reads the block its creator just built (every (c) function reads level 1, see SC1). A copy
  for it must be declared inside the creator to see that block, and the copy itself builds
  the block again (it contains the inlined helper), so it needs a copy of its own, without
  end. Mapping the inner site onto "the copy itself" stops the regress but reads the
  enclosing creation's block from the second recursion on: `inlined_recursive` goes two
  deep (`.optional().optional()`) and would pass while a third call reads the second's
  `pattern`. The exact finite form is the source's: the helper hermesc inlined and deleted
  (`chainable`, d3-ease's `custom`), called at each site; it has no function id left.
- **SC2a — census for rebuilding the helper. Landed 2026-12-19.** `helper_census.rs`, log
  only (`RUST_LOG=helper_census=trace`, after W16j): per self-creating family, the stretch
  of each creator that touches the creation block's slots, compared with locals, slot owners
  and function ids blanked, and again with constants blanked. CoachRX 2.1.233: 24 families,
  80 sites, 1 family of one shape, none more with constants blanked; Expensify 28 families,
  88 sites, none. The copies are not one body with different arguments: hermesc optimised
  each against its call (d3-ease's module site folds `custom(amplitude, period)` into
  `Math.max(1, 1)` and `0.3 / tau`; the copy in `amplitude` keeps them symbolic, and copy
  propagation keeps a different set of statements in each). `uninline.rs`'s syntactic
  `generalise` cannot rebuild these.
- **SC2b — open, research.** The copy inside the function itself is the general one (its
  inputs are parameters and slot reads, not constants). Taking it as the helper's body and
  proving every other site an instance of it, up to constant folding and copy propagation,
  needs a matcher by value, not by syntax. Then: a synthetic function declared in the scope
  every creation block hangs from (the SC1 condition), the family's closures moved into it
  and their slot references re-homed onto its scope, and each site's region replaced by the
  call. Until then the failure stays loud (undeclared names), which this plan prefers to a
  copy that is silently wrong past depth two.
- **SC2c — landed 2026-12-20: a factory over the creation scope.** A finite,
  exact form that needs no helper rebuilt, for a family that only reads its creation scope's
  slots, and whose slots nothing writes after the creation (the creator fills the block, then
  creates; checked per slot by the creator's stores after the site, the family's stores, and
  every other closure created on the block). Then the family is one synthetic declaration
  `function optional_of(pattern) { return function optional() { … optional_of(obj) … }; }`
  in the scope every creation block hangs from (the SC1 condition), its slot reads turned into
  reads of the parameters, and every site, outer or inner, becomes `optional_of(obj)`: each
  creation reads its own block's values at any depth. A family that writes a slot, or whose
  slot a later store changes, stays as today (loud). Re-checked 2026-12-20 (after 5b): the
  `inlined_recursive` output is unchanged, `optional` declared once in `global` reading an
  outer `let tag` nothing assigns.
  *Landed:* `transforms/creation_factory.rs`, after W16f and before W16g, which then declares
  the factory once where its sites meet. The factory is a synthetic function (ids from
  `0x3000_0000`) whose parameters are the slots read; `params_from_names` takes a header-less
  function's arity from its names. `inlined_recursive` passes on v98 and v99 (off KNOWN), and
  the corpus snippet `inlined_recursive_deep` (three calls deep, which today's single
  declaration printed silently wrong) round-trips on v96, v98 and v99. Bundles: CoachRX 233
  and Expensify make one factory each; I3 91 -> 85 and 75 -> 69, I2 557 -> 553 and 931 -> 927,
  I1, imports and every ceiling unchanged. Refused, and left as they were: "reads several
  scopes" (16 / 18: created by several functions, mutual pairs, SC3), "a slot is not filled
  once before the site" (7 / 8: written again, or in the statement that creates it, so the
  value is not fixed at the creation), "writes a captured slot" (0 / 1).
- **SC3 — (b) and mutual families. Landed 2026-12-21** in `creation_factory.rs`:
  - functions that create each other (an inlined `wire` whose `ok` and `fail` create each
    other) are one family: each member gets its factory or none does, and inside the family a
    site calls the partner's factory by name. The SC2c commit had made one member of such a
    pair a factory alone, `fn32177_of = (…) => fn32177` with `fn32177` undeclared; now the
    pair is refused together and prints as before SC2c;
  - a scope above every outside creator (the module's) is read as itself, not as a
    parameter. A creator's own function scope is read as itself only where that creator
    writes the slot: one it never touches is the creation scope behind an imprecise stamp
    (`inlined_recursive`'s `optional` reads each call's `pattern` as global's slot 0, and
    taking that for an outer variable left it no creation read at all). Regenerator's
    `invoke` callbacks fall on that line: they read `resolve` as the executor's slot 0, which
    the executor never writes (its `let closure_2_0;`, a defect from before), so the family
    stays refused rather than reading `resolve` from the outermost creation;
  - "filled before the site" goes by path through nested statements (a write in the `else`
    that also holds the creation), not by top-level index;
  - a factory parameter is never a placeholder (`closure_0` became `arg0` in the signature
    while the reads kept `closure_0`, an outer variable's): `{name}Env` instead.
  Corpus snippet `mutual_recursive_inlined` round-trips on v96, v98 and v99 (printed
  `closure_1_0` undeclared before). Factories made: CoachRX 233 1 -> 7, Expensify 1 -> 8,
  Equinox 0; I1, I2 (Expensify +1), imports and ceilings unchanged; I3 85 -> 91 and 69 -> 75,
  all the refused pair's copies (`let closure_2_5` unused), the price of not printing the
  broken factory. Still refused: slots written after the creation (7 / 6), families reading
  several creation scopes (8 / 10).

## 3. Not in scope

The level cap (`MAX_LEVEL`, many blocks of one function sharing builder level 255) is
A2c's: addressed by creation site there, not here.
