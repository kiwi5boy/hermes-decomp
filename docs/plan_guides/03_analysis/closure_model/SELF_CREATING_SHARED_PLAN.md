# Open part — shared functions that create themselves

> **State and latest numbers: [STATUS.md](../../STATUS.md).** The full plan, with SC0, SC2a, SC2c, SC3
> and SC4 (done), is [done/SELF_CREATING_SHARED_PLAN.md](done/SELF_CREATING_SHARED_PLAN.md).

**The case.** jQuery's `inspectPrefiltersOrTransports` (Expensify F71548): hermesc inlines `inspect`
twice, and the callback inside it calls `inspect` again, also inlined, so the callback (F107458)
creates itself on a scope of its own. A copy per creator would need a copy of itself without end.
Families that only read their creation scope get a factory (`transforms/creation_factory.rs`), and so do
those that only store a slot of it (this one, since 2026-12-28: the factory takes a function that stores it). Left:

- **SC1 — the parent for plain recursion: blocked.** Installing the one outside creation scope as
  parent is right only for a function that reads level 2 and up. Each of the 28 seen (CoachRX 233 14,
  Expensify 14) also reads level 1, its own creation block, filled just before it creates itself
  (d3-ease's `elastic`). One declaration would turn a loud undeclared name into a silent wrong value.
- **SC2b — families read on several scopes: research.** Take the copy inside the function as the
  helper's body and prove every other site an instance of it, up to constant folding and copy
  propagation: a matcher by value, not by syntax. Then one synthetic function in the scope every
  creation block hangs from, and each site a call. Waiting for it: Discord's
  `notifyEventProcessors` and module 849.

Until then these stay loud: an undeclared name is better than a copy that is wrong past depth two.
