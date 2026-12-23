# Impl plan — B, putting hermesc's inlined helpers back

> **Current state and latest numbers: [STATUS.md](../../STATUS.md).** The figures below are history,
> each tagged with the date or commit it was measured on. Update STATUS.md, not this file,
> when a number changes.

Status: **proposed (2026-10-28); B0 and B1 (B1a-B1c) landed (2026-12-21); B2 landed without
Discord (2026-12-22); B3a's first two steps (2026-12-22).** Depends on
IDENTITY_PLAN.md (Plan A) through stage A3 step 5 (shared bodies by identity); starts after it.

## 1. Where things stand

`hermesc -O` inlines small functions into their callers. When the inlined function creates a
closure, every caller now creates the *same* compiled closure on an environment of its own:
one compiled function, many creators, each with its own live scope. S3.3 and S3.4 made the
decompiler print that correctly, by printing the closure's body once per creator with that
creator's names (`shared_body_variants`, `ClosureContext::shared_creations`). Correct, but it
is the compiler's inlining printed back as source, and it has three costs:

- **Size.** Discord's `dispatchOrResetSocket` callback has 187 creators and is printed 187
  times; ts-pattern's `chainable` methods are printed in each of 32 matchers (module 5745);
  Expensify's `console` wrappers once per level in F0. Shared functions with more than one
  creator: Expensify 980, Discord 1,324 (S3.3 TooMany census, after the cap was raised).
- **Readability.** The reader sees 187 near-identical blocks where the source had one helper
  and 187 calls.
- **What copies cannot express.** A shared function that creates itself (ts-pattern's
  `optional`, whose inlined `chainable` creates it again) is created on a new `pattern` each
  time. Copies would recurse without end and one declaration reads one creator's scope, so the
  decompiler declares it once per creator and its reads stay unknown (fixture
  `inlined_recursive`, KNOWN; `closure_1_0` undeclared). Only a function taking `pattern` as a
  parameter expresses it, which is what the source had.

**Often the original survives.** hermesc keeps an inlined function when it has other uses.
Discord's `dispatchOrResetSocket` is F65764, itself one of the callback's 187 creators; the
other 186 are its inlined copies. Where the original exists, putting the helper back is
replacing each inlined copy with a call to it.

## 2. Goal and non-goals

Goal: where creators of one compiled closure hold copies of one inlined function, print that
function once and a call to it at each site, with the per-site values as arguments; and give
a self-creating shared function a factory form.

Not in this plan: undoing inlining that created no closure (a plain helper inlined into its
callers leaves no shared compiled function to anchor on; out of reach without one); undoing
other optimizations hermesc applied after inlining.

## 3. The shape to recognise

An inlined copy, in a creator, is the slice of the creator's code that:

1. builds the copy's environment (`CreateFunctionEnvironment` past the creator's own, or a
   block environment: the creation scope in `shared_creations`),
2. stores the inlined function's parameters and locals into its slots (the per-site values
   are what is stored from outside the slice),
3. creates the shared closure(s) on it and leaves them as the slice's result (returned,
   stored into an object literal, passed on).

The same slice in every creator, up to its inputs, is the inlined body. After Plan A it can be
compared by identity: same operations on corresponding identities, inputs named by where they
come from.

## 4. Stages

Measured like Plan A's stages: env fixtures, the output ratchets, the module oracle (§3 of
Plan A), undeclared and placeholder counts, strings and properties per module (here a module
*should* shrink; each shrink read, as a removed copy, never a removed effect), gates, run time.

### B0 — Census (small)

- **B0a — shared functions by shape.** Per bundle: shared functions with more than one creator,
  their creators and creation scopes, and the output lines their copies take
  (`shared_body_variants`' census plus a line count per copy). Ranked by size. Log only.
- **B0b — surviving originals.** For each, whether some creator's own body is the slice (§3)
  and is called from elsewhere: the B2 candidates (Discord's F65764 is the known one). Log
  only.
- **B0c — the self-creating rest.** Families SC2c/SC3 (`creation_factory`) already turned into
  factories, and the ones they refuse, by reason: which of those B3 could reach and which only
  a matcher by value could (SC2b). Log only.

Exit: the three counts per bundle in this file; B1 started on the top of B0a's ranking.

**B0 landed (2026-12-21), Discord deferred to B2.** All three are log only, under
`RUST_LOG=planb=debug`:
- B0a is `log_shared_shapes`, in `shared_bodies.rs`, before the copies are made;
- B0b and B0c are in `transforms/inlined_slices.rs`, after W16j.

B0a counts statements, not printed lines, because the copies are only made at render.
For B0b, a creator is the original when its whole body is the stretch that touches the
creation scope and creates the closures, with only parameter copies before it and a
`return` after it, and some other body creates it. Thin wrappers whose body is only the
copy qualify too, so a helper can have several originals. B0c gives each refused SC2c
candidate the verdict of SC2a's shape check:
- B3 when every site cuts one shape;
- SC2b only when the shapes differ, in constants or more;
- no stretch when a site cuts none.

| | CoachRX 2.1.233 | Expensify 9.5.14-3 | CoachRX 2.1.230, Equinox (v96) |
|---|---|---|---|
| B0a shared functions on several scopes | 615 | 972 | 0 |
| B0a creation scopes | 2,358 | 3,573 | 0 |
| B0a statements in copies past the first | 24,835 | 43,612 | 0 |
| B0b helpers, sites | 452, 1,688 | 781, 2,847 | 0 |
| B0b helpers with an original | 129 | 284 | 0 |
| B0b copies of those, B2's reach | 271 | 751 | 0 |
| B0b sites with no stretch | 21 | 25 | 0 |
| B0c factories made, refused | 7, 17 | 8, 20 | 0 |
| B0c refused: B3 / SC2b only / no stretch | 0 / 16 / 1 | 0 / 20 / 0 | — |

- **The v96 bundles have no shared functions.** The shared-body census agrees (it is empty
  there): their hermesc inlined no function that creates a closure. So Plan B is for
  v98/v99 bundles.
- **B0a's top entry differs by bundle.** On CoachRX, the largest is F46993: 7 creators,
  56 scopes and 34 statements a copy, so 1,870 statements past the first.
  `reconcileChildFibersImpl` follows: 2 scopes in one creator, 988 statements a copy.
  B1 starts on the top of that ranking.
- **B2 has a real target.** About 30% of helpers have an original (CoachRX 129 of 452,
  Expensify 284 of 781). Turned into calls, their copies would take out 271 and 751 copies.
- **B3 reaches no self-creating family SC2c refused.** Their sites never cut one shape.
  The refusals are mostly "reads several scopes" (8 and 10) and "a slot is not filled once
  before the site" (6 and 6). So the remaining self-creating families wait on SC2b.

### B1 — Recognise the slice (medium)

- **B1a — find the slice.** In each creator, the statements from the creation scope's build to
  the shared closures' creation, by identity: those writing the scope's slots, those the
  closures read, and what they read from outside (the inputs). A slice that is not one
  contiguous stretch, or whose inputs are written inside it, is counted and left.
- **B1b — compare slices.** Two slices match when they are the same operations on
  corresponding identities, inputs abstracted (the comparison `helper_census` does with locals,
  slot owners and function ids blanked, on the slice instead of the whole stretch).
  Mismatches classified: a constant folded in, a dropped branch, partial inlining, order.
- **B1c — inputs and their order.** For a matching set, the inputs as parameters, in the
  order the slices evaluate them; `this`, `arguments` and `new.target` in a slice are a
  refusal (§6).

Exit: the share of creators whose slice matches, per bundle, with the mismatches classified.

**B1a landed (2026-12-21).** It is log only (`B1a:` under `RUST_LOG=planb=debug`, one line
per site it leaves at `planb=trace`), in `transforms/inlined_slices.rs`. For each creation
site, the slice is the stretch's statements that touch the creation scope or create the
shared closures. Statements that feed them are added, worked out backwards: through a
variable, another scope's slot, or a member store into an object the slice reads. A
statement in the stretch that shares nothing with the slice is stepped over. It is refused
when it writes what the slice uses, or when it has an effect (a call, `new`, a member store,
`delete`, `yield`, `await`) and the slice has effects both before and after it, since moving
it out would reorder them. Leaving a site has its own reasons:
- the copy has an output besides its result: something the slice writes, other than its
  scope's slots and its result, is read in the creator after the write, or anywhere in an
  enclosing loop;
- an input is written inside;
- no creation in the stretch;
- the scope is unknown.

Inputs are what the slice reads from outside, in order of first read. `this`, `arguments`
and `new.target` are counted, and B1c refuses them. A creator that builds several scopes for
the same closures (hermesc inlined the helper more than once into it) creates them on each;
only the creations on the site's own scope, by their env, count for its slice (B1b's first
run showed one slice running over the next copy's statements). CoachRX 2.1.233:

| | Sites |
|---|---|
| Creation sites | 1,714 |
| Slice found | 914 (53%): 3,250 statements, 321 of them feeders; 1,544 inputs; 66 read the caller's frame |
| The copy has an output besides its result | 411 |
| An input is written inside | 105 |
| No creation in the stretch | 105 |
| A statement in between writes what the slice uses | 87 |
| A statement in between orders an effect against the slice's | 64 |
| Scope unknown | 21 |
| No statement touches the scope | 7 |

Stepped over: 5,749 statements, in 261 slices. Some are module factories, where a few slice
statements sit spread across about 1,500 statements; B4's placement check owns those.

The checks stop at the first failure, so a reason's count depends on the checks before it.
A member store into an input object counts as a write of it, which errs toward refusing.
Discord is measured at B2.

**B1b landed (2026-12-21).** Log only (`B1b:` under `RUST_LOG=planb=debug`, the top 40
helpers by sites at debug, each helper's groups at trace), in `transforms/inlined_slices.rs`.
Sites are grouped into helpers by the set of shared closures they create. Two slices match
when their statements, stepped-over ones left out, are identical once the scope's slots are
named by slot number, the inputs by order of first read and the slice's own locals by order
of appearance, with creation envs blanked. The shared closures' ids stay. A function the
slice creates that is not one of them is the site's own (a callback the caller passed to the
inlined helper, compiled once per call site) and is numbered by order of appearance, like an
input. Per helper, the most common shape is the model when two or more slices share it, and
every other slice is classified against it: a constant folded in (equal once constants are
blanked), order (the same statements in another order), a dropped branch or partial inlining
(one flattened statement sequence a subsequence of the other, a dropped branch when the
count of nested statements differs), other. A helper where no shape has two is "no two
alike", with the ones alike once constants are blanked counted apart.

B1 exit (the share of compared sites whose slice matches its helper's model):

| | CoachRX 2.1.233 | Expensify 9.5.14-3 |
|---|---|---|
| Creation sites / slices found | 1,714 / 914 | 2,879 / 1,708 |
| Helpers compared (two or more slices) | 245 | 440 |
| Sites compared | 832 | 1,560 |
| **Matched** | **317 (38.1%)** | **568 (36.4%)** |
| Helpers whose slices all match | 46 | 94 |
| No two alike | 407 (68 alike but for constants) | 759 (117 alike but for constants) |
| Other | 89 | 199 |
| Partial inlining | 12 | 20 |
| A constant folded in | 6 | 14 |
| A dropped branch | 1 | 0 |
| Slices alone in their helper | 82 | 148 |

"No two alike" is most of the rest. Many of those helpers have two or three slices, so one
differing slice leaves no model. Others differ only in constants (`setTimeout` and
`clearTimeout` passed to one wrapper), which B1c's inputs could take as parameters. "Other"
has not been sampled yet. Discord is measured at B2.

**B1c landed (2026-12-21).** Log only (`B1c:` under `RUST_LOG=planb=debug`, next to `B1b:`;
per matching set among the top 40, its parameter list and the argument expressions each site
passes), in `transforms/inlined_slices.rs`. A sample of CoachRX's "other" mismatches showed
most were the inlined function's arguments, computed at each call site (an input at one, a
callback or a member read at another, folded constants at a third), or its result going to
another place. So B1c compares the slices again with both abstracted:
- each top-level store into a creation-scope slot fills one of the inlined function's
  parameters: its value becomes the argument `@arg{slot}`, and the statements that only
  compute such values (feeders read by nothing but slot stores and other such feeders) are
  the caller's argument computation and are left out;
- the destination of the slice's final statement is the result, `@result`, so `x = R`,
  `obj.p = R` and `return R` compare equal;
- constants, and array or object literals of constants only, are blanked: one that differs
  between copies is an argument too;
- the inputs are numbered as the remaining statements read them.

The parameters of a matching set are its slot arguments by slot number, then its free inputs
in order of first read. A matching set one of whose slices reads `this`, `arguments` or
`new.target` is refused (counted under "caller frame refused").

| | CoachRX 2.1.233 | Expensify 9.5.14-3 |
|---|---|---|
| Sites compared | 832 | 1,560 |
| Matched, B1b (as they are) | 317 (38.1%) | 568 (36.4%) |
| **Matched, B1c (arguments and result abstracted)** | **529 (63.6%)** | **980 (62.8%)** |
| Of those, refused for the caller's frame | 2 | 54 |
| Helpers whose slices all match | 116 (B1b 46) | 202 (B1b 94) |
| No two alike | 227 | 417 |
| Other | 56 | 124 |
| Partial inlining | 19 | 37 |
| A dropped branch | 1 | 2 |

Blanking every constant takes in constants that are the same in every copy as well; it can
only merge copies that differ in a constant, never split them, and B3 can still pass a
constant every site shares as itself. The sample put the rest of "other" down to genuinely
different code (F39290 against F6269, F8135), which stays as copies (§6). Discord is measured at B2.

### B2 — Call the surviving original (medium)

- **B2a — the original's parameters.** Map the slice's inputs onto the original's parameters
  (its own slots filled from them at entry); refuse when an input matches no parameter.
- **B2b — replace the copies.** Each matching slice becomes `original(args)` at the slice's
  position; the creator's copy of the shared closures goes, and so do the shared-body copies
  `shared_body_variants` made for that creator.
- **B2c — the original stays reachable.** The call needs the original's binding in the
  creator's scope (a module-level function, an import): refuse otherwise, or hoist it under
  the relocation check (A3.0b).

Exit: Discord's `dispatchOrResetSocket` printed once and called at 186 sites; the env fixtures
for shared bodies still pass; output smaller, nothing else lost.

**B2 landed without Discord (2026-12-22).** `transforms/call_originals.rs`, after SC2c and
before W16g; the census is `B2:` under `RUST_LOG=planb=debug`, a line per helper at debug and
each refusal at trace. It is the first Plan B stage that changes output.
- **B2a — the original.** A creator whose whole body is the copy (B0b's test, on its own scope
  or a block it builds), created exactly once and not in a loop, not async or a generator, not
  itself shared or block-created. Its slice is compared with each copy's after both are
  normalized alike:
  - each slot it fills from a parameter (directly or through the local it copied the
    parameter into) is an argument, `@arg{slot}`; the slots it fills with anything else are
    its body and compared as they are;
  - its reads of a parameter are inputs, so a copy's read of the site's variable there is that
    parameter's argument;
  - a local that only aliases another variable is read as that variable, and a variable stored
    into a slot and not written again is read as the slot: hermesc's later passes left one or
    the other in different copies.

  Its result is its last statement's whole value when its `return` returns it. In the copy it
  is the expression of the last statement that renames to the same thing, wherever it sits
  (`[box("x"), box("y")]`). An original that returns nothing of the slice's (nothing, a
  constant, a parameter) has its call put in as a statement.
- **B2b — the call.** The copy's statements go, but for the caller's argument computations
  (B1c's left-out feeders), which stay where they were; the result's place takes the call. Refused:
  - an argument that could run code (a call, `new`; a member read is let through);
  - a statement left between a fill and the call that writes what the fill read;
  - an effect of the copy that would move past one of the creator's;
  - a creator that still uses the copy's scope anywhere once the call is in (checked on the
    rewritten body, which is put back otherwise).

  The copy's scope stops being a creation scope of the closures (`shared_creations`). Where the
  closures' body was stamped against a scope that is now gone, it is restamped to the
  original's, under the original's names for the slots, and the original becomes their parent
  (`parent_function`, `shared_parents`): the render reads the body as named there and declares
  the slots the closures write in the original.
- **B2c — reachable.** The call names the original by its creation expression. W16g, which runs
  next, sees it created in several places and declares it once where they meet, under its own
  capture checks (`const createNotifyManager2 = function createNotifyManager() {…}` at the
  module, read by the export and the call).

| | CoachRX 2.1.233 | Expensify 9.5.14-3 |
|---|---|---|
| Helpers with a qualifying original | 72 | 175 |
| Their copies with a slice | 123 | 384 |
| **Copies called** | **31** | **83** |
| Statements the copies took | 64 | 189 |
| Lines of output | 649,431 → 648,830 | 2,714,437 → 2,712,438 |
| Undeclared (undeclared.mjs) | 650 → 651 | 2,662 → 2,655 |

Left, by reason, CoachRX / Expensify: the copy differs from the original 42 / 127; an output
besides its result 16 / 77; a statement between writes what the slice uses 11 / 34; the
original's result not in the copy 8 / 25; an input written inside 2 / 11; another variable read
4 / 10. Originals refused: "created on a block, or shared" 8 / 30, `this`/`arguments` 10 / 19,
"returns a value the copy computes" 9 / 12, an output besides its result 10 / 14.

- **Expensify loses seven undeclared names** (`login` 2, `setDraft` 1, `__DEV__` 4): copies that
  read a name their creator did not bind are gone. CoachRX gains one: d3-interpolate's `hue`
  declares the inlined `linear`'s slot `diff1` in both branches of an `if` (`let diff1` twice,
  read after); that bug is there before B2, and B2's other calls in the module change only
  which name the count meets first.
- **"Differs from the original"** is mostly real: hermesc folded a constant into the copy
  (`OAUTH_PROVIDER.APPLE` where the original reads its parameter), or optimized the copy's
  control flow differently. Those wait for B3, which synthesizes the helper from the copies.
- **Fixtures:** `inlined_original_called` (results in an array literal, a member store and a
  map callback, a self-writing closure pair) and `inlined_original_map` (a copy that filled two
  slots from one argument, printed wrong before B2: it read the original's slot) pass, as do all
  shared-body fixtures. Discord's `dispatchOrResetSocket` is measured with the Discord run.

**Discord 350.8 (2026-12-22).** The ratchet holds at every ceiling (raw 23, lost 5,462, for-in
4). B2 calls 137 of 752 copies (218 helpers, 303 statements taken). **The plan's exit case is
not met:** `dispatchOrResetSocket` (F65764) is the original of its 184-creator family, but 3 of
its 186 copies are called. The run logged the census, not each copy's reason; across Discord
"an argument could run code" is 176 of the copies left, and with 183 of this family's left it
was confirmed by a `planb=trace` run: 158 of the 183 were refused for an argument that could run
code, and that argument was the action literal the copy dispatches (`{ type: "GUILD_UNAVAILABLE",
guildId: guild.id }`), which `is_quiet` turned down as an object literal.

**The object-literal fix (2026-12-22).** An object or array literal whose keys and values are
quiet is a quiet argument; a spread or a call inside still refuses. Discord: 279 copies called
(137 before), 728 statements taken (303), 1,174 lines fewer; undeclared unchanged (2,571).
`dispatchOrResetSocket` is called at 144 of its 186 copies. The 42 left: differs 18, an argument
that could run code 17 (a call inside the literal, `channel: closure_6(module_109(...))`),
reads another variable 3, a statement between 3, an input written 1. The exit case is still
short by those 42; the 17 are the next for B2, letting a call through when nothing the copy
removes runs between where it was computed and the call, as B1c's argument feeders already are.
CoachRX 2.1.233 31 -> 32 copies called, Expensify 83 -> 84.

**Running arguments and arguments built on (2026-12-22).** Two more kinds of copy are called:
- **An argument that runs code** moves into the call when nothing B2 leaves in place sits
  between where the copy computed it and the call, nothing the call removes but slot fills runs
  before it, and the arguments are computed in parameter order (`running_args_hold`).
- **An argument the caller goes on building after the copy stored it** (`obj.nonce = …`,
  destructuring into it, `Object.assign(obj, …)`): the shortest run of statements after the
  fills that, left to the caller, makes the copy the original stays where it is; the fill
  becomes `const obj = {…}` and the call passes `obj` (`built_after`). Nothing moves.

Discord: 331 copies called (279), 840 statements taken (728), undeclared 2,481;
`dispatchOrResetSocket` is called at 177 of its 186 copies. Expensify 84 -> 86 copies,
per-module undeclared 11,204 -> 11,174; CoachRX unchanged. All ratchets hold, Discord's
included. **The 9 left:** another variable read 3, a statement between writing what the slice
uses 3, still different 2 (a copy wrapped in `if (s0 != null)`, one keeping the `.catch(…)`
result in a local), an input written inside 1.

**The exit's last copies (2026-12-22).** Eight of the nine are calls:
- **A local copy of an outer slot** (`const tmp = closure_1_1` hoisted above two copies) reads
  the same variable as the original when it is that local's only store and nothing else stores
  into the slot (`alias_of`).
- **A store into a fresh object the slice holds** (`obj.userIgnored = tmp` after the action
  `{ …, relationship: obj }` is built) is stepped over: the slice holds the object, not what is
  in it, so long as nothing in the slice reads a property of it (`store_into_fresh`).
- **A result nothing reads** (`catchPromise = dispatchResult.catch(…)`) is the original's
  effect, tried only when the copy as it stands does not match (CoachRX's `flushValue` keeps
  its own `const item1 = set.forEach(…)`).
- **Operators that convert nothing** (`===`, `!==`, `&&`, `||`, `??`, `!`, `typeof`, `void`,
  `?:`) over quiet operands are quiet arguments (`shouldNotify: true === action.should_notify`).
- **`FORUM_UNREADS` read `threads` before it was set**, a wrong output older than Plan B: F15
  had made a destructuring out of a placeholder fill, and the fill folding then moved
  `obj.threads = threads.map(…)` above it, since neither saw a destructuring's targets. A store
  that fills a literal's placeholder is no destructuring slot now, and destructuring targets
  count as definitions and uses. Placeholder objects across the bundles now print as one literal.

Discord: `dispatchOrResetSocket` is called at 185 of its 186 copies, 339 copies called (331),
872 statements taken (840); undeclared 2,481 -> 2,489, all from one name already undeclared
(`item10010`) whose one destructuring became twelve member reads. Expensify 86 -> 98 copies,
per-module undeclared 11,174 -> 11,169; CoachRX 32 -> 33 copies, 1,501 -> 1,493. **Left:** the
`pinot` copy, whose scope Hermes creates inside `if (null != …)` while its fill sits before the
`if`; calling it needs B2 to localize the fill and work on the `if`'s own list.
**Called since (GUARDED_COPY_PLAN.md):** B2 plans such a copy on the then-branch with its fill
given from the local, so `dispatchOrResetSocket` is called at all 186 of its copies.

### B3 — Synthesize the helper (medium to large)

- **B3a — the synthetic function.** Reuse SC2c's machinery: an id from the factory range, its
  parameters named through `param_names` (header-less arity), its body the slice with inputs
  turned into parameter reads, the result what the slice yields.
- **B3b — naming.** From the closure it creates or the property it is stored under, as the
  naming passes would; distinct from every binding where it is declared.
- **B3c — self-creating families.** Where the slice contains its own creation, the helper
  calls itself (SC2c's factory is the special case whose slice is only the creation): this
  is where B3 meets SC2b, and only for slices B1b matched.

Exit: `inlined_recursive` and `inlined_recursive_deep` still pass; ts-pattern's matchers each
call one `chainable`.

**B3's targets in the env suite (2026-12-21, from PARENT_CYCLES_PLAN.md).** Five fixtures model
the self-creating families in small. All fail today and are on `env_model.rs`'s `KNOWN`, so
each one B3 fixes fails that list until it is taken off, which is the measure B3 wants:
- `inlined_family_array_optional`, the smallest family (`arrayChainable` inlined into its own
  `optional`): a second `.optional()` wraps the first's pattern. **Silently wrong**, the worst
  of the five, so start here;
- `inlined_family_tspattern`, ts-pattern's shape (Discord module 5745): `tag2` undeclared;
- `inlined_retry_async`, CoachRX `handleUpload`'s shape (an async retry starter inlined into
  its own error callback): the callback reads the outer copy's attempt, and the retry never
  stops;
- `inlined_self_node` (`node` inlined into its own `next`): `closure_unknown_0`, where the
  environment walked through a slot is also Plan A's left-over `closure_unknown` case;
- `inlined_mutual_pair`, two functions creating each other through each other's inlined
  helper: `closure_unknown_0`, and a TDZ read.

`tspattern_optional_stays_one_copy_per_creator`, in `env_model.rs`, pins today's form:
`function optional(` printed 7 times, once per creator. B3 lowers that count on purpose, to
one helper the matchers call, so B3 updates the test, and the fixture's run has to pass by
then. The test exists for the parent-cycle fix of PARENT_CYCLES_PLAN.md: that fix lowered the
count to 2 by hoisting one copy to the module, which was wrong.

**B3a, first step (2026-12-22): self-creating functions reach SC2c's factory.** The smallest
families were not wrong for want of a synthesized helper: the factory over the creation block
(SC2c) is that helper for them, and it never saw them.
- **A function created once outside and again by itself is shared.** The scope graph leaves a
  function's creations of itself out of its creation set (its chain would run through its own
  scope), so `optional`, created by `array` and by its own inlined `arrayChainable`, had one
  creation scope and was printed once, reading the first pattern in every creation. S3.3 in
  `ir_gen.rs` now counts a function among the shared ones when it creates itself, whatever
  the graph's set says; SC2c then gives it `optional_of(pattern)`.
- **A site passes what the creator filled the slot from.** Where the creator copies a local
  into the block (`closure_130_0 = obj`), the factory call passes the local: the creator's
  render drops the copy and names the slot like another local (`optional_of(obj2)`, a
  different object).
- **A block every outside creator sits in is outer.** SC2c's outer variables were function
  scopes only, so a callback reading `run`'s block (`limit`) beside its creation block was
  "reads several scopes". A block on the chain of every outside creator (`scope_parents`,
  `block_parents`) is outer as its function would be.

`inlined_family_array_optional` and `inlined_retry_async` pass and are off `KNOWN`. SC2c's
factories: CoachRX 2.1.233 7 → 11, Expensify 8 → 24 (undeclared unchanged, 651 and 2,655); the
sampled changes are recursive callbacks that read the outer creation's values at every depth
before (a route walk's `combined` prefix, React DevTools' `recordMount` walk, CoachRX's upload
retry, `handleUpload`'s shape) and now read their own.

**B3a, second step (2026-12-22): ts-pattern's family.** `inlined_family_tspattern` passes and
is off `KNOWN`:
- **A read two levels up through a function that creates itself** (the matcher symbol `M`
  and `chainable`, in the module's scope) is what every creator from outside the family
  reaches there. S3.4's `chain_answer` already checked that the creators agree, then walked on
  from the function itself, which keeps no parent: the walk broke and the level model put the
  read on `select`'s scope (`tag2`).
- **SC2c's outside creators leave out the family**: a creator the function creates in turn
  (`select`, made by `optional` and making it) sits below it. A function that creates itself
  sits where all its other creators sit (`ancestors_of`).
- **A family with several outside holders** is let through when each member's factory can see
  the ones it calls: members that create each other both ways still need one holder; one that
  only creates another needs that one's factory where its own holders all sit
  (`family_placement`). Each factory is declared where its outside sites meet.
- **Names:** factories are distinct (`optional_of`, `optional_of2`: array chainable's
  `optional` calls chainable's), and a factory's function renames its own slots that would hide
  an outer variable it now reads by name (its block's `closure_0` hid the module's `closure_0`,
  the matcher symbol), through `rename_slots`.

`tspattern_optional_stays_one_copy_per_creator` becomes `tspattern_optional_is_one_factory_per_function`:
two declarations, one per compiled `optional`, each in its factory. SC2c's factories: CoachRX
2.1.233 11 → 13, Expensify 24 → 26; undeclared 651 → 634 and 2,655 → 2,632, only
`closure_N_M` placeholders going.

Left: `inlined_self_node` and `inlined_mutual_pair`, where the helper's outer function (`make`,
`outer`) is inlined twice into `global`, so the level-2 scope (`t`) differs between creations.
They need a factory over the level-2 slots too, an inner creation passing its own, and the
shared-body copies renaming level-2 reads per creation scope. Reading a self-creating
function's creation scope as its first one gave `self_node` its `next_of` but broke
ts-pattern's declaration order (`optional_of2 is not defined`), and was taken back.

**Level two, investigated (2026-12-22).** In `inlined_self_node` the two inlined `make`s give
four sibling blocks in `global`, and three findings came out of it:
- **A naming collision:** `allocate_slot_names` named the second `make`'s `t` and the first
  copy's `n` both `c02`, since sibling blocks only share a namespace when reached off their
  chain. W13 then moved `c02 = 5` above `obj.next()` as if it were one variable. A fix (blocks
  written by a statement at their function's top level share one namespace) is parked on the
  local branch `wip/flat-block-names`: it passes the gate and fixes real misreads (CoachRX's
  `c0("Failed to set gesture state")` read another copy's variable), but it changes SC2c's
  outcome for CoachRX F39459–62, whose functions then read an undeclared `obj3`; per-module
  undeclared CoachRX 1,501 -> 1,504, Expensify 11,204 -> 11,211.
- **Those four factories are already broken:** `fn39459_of`…`fn39462_of` are referenced and
  never declared, in every build since S3 (8 undeclared references in CoachRX).
- **The level-two reads are not worth their machinery yet.** Stamping the reads the creations
  disagree on with the first creation scope's answer, so SC2c could make them parameters, finds
  no such read in CoachRX or Expensify (12 and 15 reads stay explicit unknowns), and alone it
  makes the fixture print `12 10` silently where it used to fail loudly. Taken back. A full fix
  needs the factory over both scopes and the shared-body copies renaming level-two reads per
  creation scope, which only these two fixtures would use.

**Tried and taken back:** a cycle-tolerant scope graph (a way up that comes back to a chain
being computed adds nothing) resolves the chains of functions that create each other, and
with them ts-pattern's `optional` to one parent: printed twice, hoisted, wrong
(`tspattern_optional_stays_one_copy_per_creator`). The three fixtures left
(`inlined_family_tspattern`'s `tag2`, `inlined_mutual_pair`, `inlined_self_node`'s
`closure_unknown_0`) need their level-2 reads placed per creator, not one chain.

### B4 — Placement and order (medium)

- **B4a — where it is declared.** The nearest scope every creator sees, never above a
  binding it reads (W16g's common scope, under the relocation check).
- **B4b — evaluation order.** A call evaluates its arguments first; a slice that interleaves
  an input's evaluation with its own effects stays as copies, counted.
- **B4c — TDZ and hoisting.** No read moved above its `let`; the module oracle and the
  undeclared counts are the check.

Exit: no new undeclared or TDZ reads (module oracle), the fixtures pass.

## 5. Order and size

Plan A to A3 step 5 → B0 → B1 → B2 → B3 → B4. B2 is the cheap win where originals survive
and can land before B3. B3 and B4 are the larger part. Each sub-stage is one commit with its
counts; B0's are log only, B1a-B1c change no output, B2b, B3 and B4 are the ones that do.
(2026-12-20: A3 step 5 is done, so B0 can start; SC2c and SC3 already built B3a's synthetic
function and placement for the self-creating case.)

## 6. Risks

- **Not a copy after all.** hermesc optimizes the inlined body in its new context (constant
  arguments folded, branches dropped). A slice that differs is left as copies; matching up to
  inputs only, never up to "similar".
- **Effects and order.** A call evaluates its arguments before the body; the inlined slice may
  interleave them. B4 checks order and leaves what it cannot prove.
- **`this`, `arguments`, `new.target`.** Inlining binds these to the caller's; a synthesized
  function must take them as parameters or the slice is left alone.
- **Hoisting and TDZ.** A function declaration placed above a `let` it reads, or a call moved
  across one, changes what runs; the module oracle is the check.
- **Debugging the output.** A reader comparing with stack traces or the bytecode sees calls
  where the bytecode has none; say so in a comment at the synthesized function.
