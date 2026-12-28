// versions: 99
// flags: -O -Xasync-generators
// `async function*`, which hermesc writes as its helpers around a generator
// (v98 stops early in its own VM on `yield*` and `for await` of one).
async function* gen(n) { for (let i = 0; i < n; i++) { const got = yield i; if (got) print("got", got); } return "end"; }
async function* waits() { const a = await Promise.resolve(1); yield a; yield await Promise.resolve(2); }
async function* both(n) { yield "before"; const r = yield* gen(n); yield r; yield* [7, 8]; }
async function* tries(p) { try { yield 1; await p; yield 2; } catch (e) { yield "caught " + e; } finally { print("finally"); } }
const o = { k: 5, async *m(a, b = 2) { yield this.k + a + b; yield arguments.length; } };
const expr = async function* () { yield* waits(); };
function make(x) { return async function* (y) { yield x; x = x + y; yield x; }; }
async function show(name, it) { const all = []; for (;;) { const r = await it.next("s"); all.push(JSON.stringify(r)); if (r.done) break; } print(name, all.join(" ")); }
async function* pulls(list) { const all = []; for await (const x of list) { if (x === 3) break; all.push(x); } yield all.join("+"); yield "end"; }
(async () => {
  const g = gen(3); print(typeof g.next);
  print(JSON.stringify(await g.next())); print(JSON.stringify(await g.next("x"))); print(JSON.stringify(await g.return(9)));
  await show("gen", gen(2)); await show("waits", waits()); await show("both", both(2));
  await show("tries", tries(Promise.resolve())); await show("throws", tries(Promise.reject("no")));
  await show("method", o.m(1)); await show("method", o.m(1, 1)); await show("expr", expr()); await show("make", make(3)(4));
  const t = tries(1); await t.next(); print(JSON.stringify(await t.throw("in"))); print(JSON.stringify(await t.return(5)));
  const all = []; for await (const v of pulls([1, Promise.resolve(2), 3, 4])) all.push(v); print(all.join(","));
})();
