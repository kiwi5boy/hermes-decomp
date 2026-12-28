// A generator's `for...of` or early `return` in a `try`: `.return()` and `.throw()` run it all.
function src(n) { let i = 0; return { [Symbol.iterator]() { return this; }, next() { return i < n ? { value: ++i, done: false } : { value: undefined, done: true }; }, return() { print("close"); return {}; } }; }
function* L(x) { yield x; }
const fs = {
  a: function* (xs) { try { for (const x of xs) yield x; } catch (e) { print("c", e); } },
  b: function* (xs) { try { for (const x of xs) yield* L(x); } catch (e) { print("c", e); } },
  c: function* (xs) { try { for (const x of xs) yield x; } catch (e) { print("c", e); yield 9; } },
  d: function* (xs) { try { const r = yield 0; if (r === 9) return []; yield 5; return 6; } finally { print("fin"); } },
  e: function* (xs) { try { yield 0; yield 5; } catch (e) { print("c", e); throw e; } finally { print("fin"); } },
  f: function* (xs) { try { const r = yield 0; if (r === 9) return []; yield 5; return 6; } catch (e) { print("c", e); throw e; } finally { print("fin"); } },
  g: function* (xs) { try { yield 5; return 6; } catch (e) { print("c", e); throw e; } finally { print("fin"); } },
  h: function* (xs) { try { yield 5; return 6; } catch (e) { print("c", e); } finally { print("fin"); } },
};
for (const k in fs) for (const how of ["return", "throw", "next"]) for (let at = 0; at < 4; at++) { print("#" + k + how + at); const g = fs[k](src(2)); for (let i = 0; i < at; i++) { try { print(JSON.stringify(g.next(i))); } catch (e) { print("threw", e); } } for (let i = 0; i < 3; i++) try { print(JSON.stringify(i ? g.next() : g[how]("X"))); } catch (e) { print("threw", e); } }
