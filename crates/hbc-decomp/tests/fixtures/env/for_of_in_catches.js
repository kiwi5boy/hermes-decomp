// versions: 98 99
// A `for...of` that yields inside nested `try`s: a `.return()` closes the iterator inside the
// source's own `catch`, which runs when the close throws. v96 misses some closes (STATUS.md).
function src(k, n) { let i = 0; return { [Symbol.iterator]() { return this; }, next() { return i < n ? { value: ++i, done: false } : { value: undefined, done: true }; }, return() { print("close", k); if (k === "bad") throw "close!"; return {}; } }; }
function* L(x) { try { yield x; } finally { print("L", x); } }
const fs = {
  a: function* (xs) { try { try { for (const x of xs) yield x; } catch (e) { print("c", e); } yield "after"; } finally { print("fin"); } return 1; },
  b: function* (xs) { try { for (const x of xs) yield* L(x); } catch (e) { print("c", e); yield "caught"; } return 2; },
  c: function* (xs) { try { try { for (const x of xs) { yield* L(x); } } catch (e) { print("c", e); throw "again"; } } finally { print("fin"); } },
  d: function* (xs) { for (const y of [1, 2]) { try { for (const x of xs) yield x; } catch (e) { print("c", e); continue; } finally { print("fin", y); } } },
  e: function* (xs) { try { for (const x of xs) { try { yield* L(x); } catch (e) { print("in", e); } } } catch (e) { print("out", e); return "r"; } finally { print("fin"); } },
};
for (const k in fs) for (const n of ["good", "bad"]) for (const how of ["return", "throw", "next"]) for (let at = 0; at < 5; at++) { print(k, n, how, at); const g = fs[k](src(n, 2)); for (let i = 0; i < at; i++) { try { print(JSON.stringify(g.next(i))); } catch (e) { print("threw", e); } } for (let i = 0; i < 3; i++) try { print(JSON.stringify(i ? g.next() : g[how]("X"))); } catch (e) { print("threw", e); } }
function drive(k, f) { for (const how of ["return", "throw", "next"]) for (let at = 0; at < 6; at++) { print(k, how, at); const g = f([1, 2]); try { for (let i = 0; i < at; i++) print(JSON.stringify(g.next(i))); print(JSON.stringify(g[how]("X"))); print(JSON.stringify(g.next())); } catch (e) { print("threw", e); } } }
const more = {
  a: function* (xs) { try { try { yield 0; for (const x of xs) { yield* L(x); } } catch (e) { print("c", e); } } finally { print("fin"); } },
  b: function* (xs) { try { try { yield 0; for (const x of xs) { yield* L(x); } } finally { print("in"); } } catch (e) { print("c", e); } },
  c: function* (xs) { try { const r = yield 0; if (r === 9) return []; for (const x of xs) { yield* L(x); } yield 5; return 6; } catch (e) { print("c", e); throw e; } finally { print("fin"); } },
  d: function* (xs) { try { for (const x of xs) { yield* L(x); } } finally { print("fin"); } },
  e: function* (xs) { try { yield 0; let l; for (const x of xs) { l = yield* L(x); if (l) return l; } } finally { print("fin", xs.length); } },
};
for (const k in more) drive(k, more[k]);
