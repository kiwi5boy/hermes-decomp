// versions: 98 99
// A generator's defaults run when it is called, not at its first `next()`.
let hits = 0; const g = (x) => { print("default", x); return ++hits; };
const fs = {
  *a(p = g("a")) { print("body"); yield p; },
  *b(p, q = g("b"), r = q + 1) { print("body"); const f = () => p + q; yield f(); q = 7; yield f(); yield r; },
  *c(p, q = 2) { yield p; yield q; },
  *d(p, q = () => 1) { yield p; yield typeof q; },
  *e(p = 1) { try { yield p; } finally { print("fin", p); } },
  *n(p, q) { if (q === undefined) q = 5; yield p; yield q; },
};
for (const k in fs) { print("#" + k, fs[k].length); for (const args of [[], [5], [5, 6]]) { const it = fs[k](...args); print("made"); print(JSON.stringify([...it])); } }
const as = {
  async a(p, q = g("aa")) { print("body"); await 0; return [p, q]; },
  async b(p = 1, q = p + 1) { const f = () => p + q; await 0; p = 4; return f(); },
};
(async () => { for (const k in as) for (const args of [[], [5], [5, 6]]) { print("#async " + k, as[k].length); print(JSON.stringify(await as[k](...args))); } })();
