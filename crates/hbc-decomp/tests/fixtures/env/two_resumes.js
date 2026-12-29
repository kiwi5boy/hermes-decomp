// `||`, `&&`, `??` and `?:` whose sides both suspend.
(function () {
  function P(v) { return new Promise(function (r) { r(v); }); }
  async function or(a, b) { return (await a) || (await b); }
  async function and(a, b) { return (await a) && (await b); }
  async function nullish(a, b) { var r = (await a) ?? (await b); return "got " + r; }
  async function test(a, b) { if ((await a) || (await b)) return "yes"; return "no"; }
  async function pick(a, b, c) { return (await a) ? await b : await c; }
  async function three(a, b, c) { return (await a) || (await b) || (await c); }
  async function used(a, b) { var r = [(await a) || (await b), 1]; return r.join(); }
  function* steps() { var r = (yield 1) && (yield 2); return "r " + r; }
  function* tests() { if ((yield 1) || (yield 2)) yield "yes"; else yield "no"; }
  function drive(g, vals) { var out = [], r = g.next(); while (!r.done) { out.push(r.value); r = g.next(vals.shift()); } return out.join() + ":" + r.value; }
  print(drive(steps(), [0]), drive(steps(), [1, 5]), drive(tests(), [0, 0]), drive(tests(), [0, 1]), drive(tests(), [1]));
  function show(n) { return function (v) { print(n, v); }; }
  or(P(0), P(2)).then(show("or")); or(P(1), P(2)).then(show("or"));
  and(P(0), P(2)).then(show("and")); and(P(1), P(2)).then(show("and"));
  nullish(P(null), P(2)).then(show("nullish")); nullish(P(0), P(2)).then(show("nullish"));
  test(P(0), P(0)).then(show("test")); test(P(0), P(1)).then(show("test"));
  pick(P(0), P(1), P(2)).then(show("pick")); pick(P(1), P(3), P(2)).then(show("pick"));
  three(P(0), P(0), P(9)).then(show("three")); used(P(0), P(4)).then(show("used"));
})();
