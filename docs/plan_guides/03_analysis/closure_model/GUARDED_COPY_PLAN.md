# A copy whose scope is created inside the `if` its fill guards

Status: **done (2026-12-22).** INLINED_HELPERS_PLAN.md B2 called 185 of Discord's 186
`dispatchOrResetSocket` copies. This is the one that was left: what B2 saw, why it refused,
the fix (`plan_guarded` in `call_originals.rs`), and its fixture. Results at the end.

## The case

Discord 350.8, F146058 (the `READY` handler's tail), at the source:

```js
const pinotReadyAction = getPinotReadyAction(data);
if (null != pinotReadyAction) dispatchOrResetSocket(pinotReadyAction);
```

hermesc inlines `dispatchOrResetSocket` at the call, as it does at its other copies. The
bytecode creates the helper's scope inside the `if`, after the test, and fills it there:

```
Call2 r8, r8, r9, r6            ; getPinotReadyAction(data)
JEqual L671, r1, r8             ; null == r8: skip
CreateEnvironment r5, r5, 1     ; the copy's scope
StoreToEnvironment r5, 0, r8    ; its slot 0 = the action
... dispatch(r8).catch(CreateClosure F117153 on r5)
L671:
```

Up to W6 the IR says the same: `pinotReadyAction = …; if (…) { closure_131_0 =
pinotReadyAction; … }`. W6 names the slot after the value it is filled from, so the fill
reads `pinotReadyAction = pinotReadyAction`, and W13 drops it as a self-assignment: by
design, a slot and a local of one spelling are one variable ("the render merge `slot =
local` of one spelling", `separate_slots_from_reused_locals` splits them only when the
register is reused). From then on the slot's write is the local's definition, before the
`if`, and the `if` tests the slot.

The two copies just above it in F146058 (`UPDATE_TOKEN`, `AD_PERSONALIZATION_TOGGLES_RESTRICTED`)
are also inside an `if`, but their argument is an object literal built inside it, so their
fill stays inside and B2 calls them.

## Why B2 refuses

`region_on` looks for the statements that touch the copy's scope or create its closures.
On the handler's list it finds two: the definition (it writes the slot) and the `if` (its
then-branch creates F117153). The stretch is both, so the copy's shape is

```
s0 = <input>
if (!(null == s0)) { v0 = in0(584); v1 = v0.dispatch(s0); v1.catch(F117153) }
```

against the original's `s0 = <arg0>; v0 = …; v1 = …; v1.catch(F117153)`: "differs from
the original". The then-branch on its own has the creation but no fill.

## A fix

When the stretch is a fill and then an `if` whose then-branch holds every creation, and
the `if` has no else and its test reads the filled slots only through their values, the
copy is the then-branch, with the fills given from outside:

1. Plan the copy on `[slot = local, ...then_body]`, where `slot = local` is a synthetic
   fill from the local of the slot's name (`slot: None`), one per slot filled before the
   `if`.
2. The fills before the `if` stay where they are: the test reads them, and they are the
   creator's own definitions. They become plain locals, as `built_after` does for a fill
   the caller builds on (`localized`), so the argument is a read of the local.
3. Apply the edit to the then-branch, with the synthetic statement taken out (indices one
   lower).

Conditions: nothing between the fill and the `if`; the test reads nothing else of the
scope; the scope is created only in the then-branch; the slot is written nowhere else in
the creator. The call then evaluates the argument where the copy read it, so nothing
moves, and `running_args_hold` has nothing to check.

The output is the source's:

```js
const pinotReadyAction = obj7.getPinotReadyAction(closure_0);
if (null != pinotReadyAction) {
  dispatchOrResetSocket(pinotReadyAction);
}
```

The same shape should cover any helper called as `x != null && helper(x)` with `x` a
local, the common guard before a dispatch.

## The fixture

`crates/hbc-decomp/tests/fixtures/env/inlined_guarded_copy.js`: `send(action)` pushes a
closure reading `action`, and `ready` calls it as `if (null != a) send(a)` with `a` a
local, and as `send({ … })` inside a second `if`. Both copies are inlined; `send` survives
through `globalThis.keep`. Before the fix, at v98 and v99, B2 called the second copy and
refused the first for the reason above (`--log planb=trace`: "B2 F1 send in F0: differs
from the original", the same shape as Discord's). The decompiled program printed what the
bytecode prints (`2 2 picked,token,kept`) before and after; the fixture guards the output.

`call_originals` has the unit test
`a_copy_guarded_by_its_filled_local_is_called_in_the_branch`: it asserted the refusal
first, then the edit (the definition and the test stay, unslotted; the call is the
then-branch), and that an `if` with an else branch is still refused.

## Results

- The fixture: `original F1 send, 4 of 4 copies called` at v98 and v99 (2 of 4 before),
  printing `const pickResult = obj.pick(obj); if (null != pickResult) { send(pickResult); }`.
- Discord: `dispatchOrResetSocket` 186 of 186; 344 copies called in all, against 339 at
  the build before cb69934 (one of the five is CoachRX's `flushValue` fix in cb69934, seen
  in Discord too). Undeclared unchanged (2,489, the same names). The handler prints
  `if (null != pinotReadyAction) { dispatchOrResetSocket2(pinotReadyAction); }`.
- CoachRX 2.1.233: 33 copies called, output byte-identical to cb69934.
- Gate and the Expensify and Discord ratchets pass.
