function f(m, xs) { var out = []; for (const x of xs) { if (x && m[x]) out.push({ type: "s", file: x, id: m[x] }); } return out; }
function g(xs, a) { for (const x of xs) { if (x && x.after) x.after(a); } }
function h(xs) { var n = []; for (const x of xs) { const y = x ?? {}; n.push(y.a, y.b); } return n; }
print(JSON.stringify(f({ a: 1, b: 0, c: 3 }, ["a", "b", "", "c"])));
g([null, { after(v) { print("after", v); } }, {}], 7);
print(JSON.stringify(h([null, { a: 1, b: 2 }])));
function k(o) { var n = []; for (var p in o) { if (p === "b") p = "z"; n.push(p); } return n; }
print(k({ a: 1, b: 2 }).join());
function c(fns) { var n = []; for (const f of fns) { try { f(); } catch (e) { e = e ?? { m: "none" }; n.push(e.m); } } return n; }
print(c([function () { throw null; }, function () { throw { m: "x" }; }]).join());
