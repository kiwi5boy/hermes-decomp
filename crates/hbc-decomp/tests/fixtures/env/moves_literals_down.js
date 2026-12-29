// A literal finished by a later value is printed where that value is ready. What it already holds keeps the value it had.
(function () {
  var n = 1, k = 1, box = { x: 1 };
  function T(name, f, make) { var r; n = 1; k = 1; try { r = f(make()); } catch (e) { r = "threw " + e.message; } print(name + " " + JSON.stringify(r)); }
  function mk() { return { x: 1, y: 2, inc: function () { return ++this.x; }, bump: function () { n += 10; this.x += 100; return n; }, zero: function () { return 0; } }; }
  function bump() { n += 1; return n; }
  function other(v) { k += 1; if (v) n = v; return k; }
  T("objSlotCall", function (p) { return { a: n, b: p.bump(), c: n }; }, mk);
  T("objSlotTwo", function (p) { return { a: n, b: p.bump(), c: p.inc(), d: n }; }, mk);
  T("objSlotUsed", function (p) { var t = p.bump(); return { a: n, b: t, c: p.bump(), d: t + n }; }, mk);
  T("objReadCall", function (p) { return { a: p.x, b: p.inc(), c: p.x }; }, mk);
  T("arrSlotCall", function (p) { return [n, p.bump(), n]; }, mk);
  T("arrReadCall", function (p) { return [p.x, p.inc(), p.x, p.inc()]; }, mk);
  T("objThenVar", function (p) { var o = { a: n, b: null }; var t = p.bump(); o.b = t + 1; return [o, t]; }, mk);
  T("objThenVarTwice", function (p) { var o = { a: n, b: null, c: null }; var t = p.bump(); o.b = t; n = 7; o.c = n; return [o, t, t]; }, mk);
  T("objSlotStore", function (p) { var o = { a: n, b: null }; n = 5; o.b = n; return o; }, mk);
  T("objSlotStoreCall", function (p) { var o = { a: n, b: null }; n = p.inc(); o.b = n; return o; }, mk);
  T("nestedCalls", function (p) { return { a: p.inc(), s: { q: n, r: p.x }, b: p.bump(), t: n }; }, mk);
  T("nestedArr", function (p) { return [p.inc(), [n, p.x], p.bump(), [n, p.x]]; }, mk);
  T("nestedDeep", function (p) { return { a: { b: { c: n, d: p.bump() }, e: n }, f: [p.x, p.inc()] }; }, mk);
  T("cond", function (p) { return { a: n, b: p.y ? p.bump() : 0, c: n }; }, mk);
  T("condRead", function (p) { return { a: p.x, b: p.zero() || p.bump(), c: p.x }; }, mk);
  T("and", function (p) { return [n, p.y && p.bump(), n]; }, mk);
  T("fnIn", function (p) { var o = { a: n, f: null, b: null }; o.f = function () { return n; }; o.b = p.bump(); return [o, o.f()]; }, mk);
  T("loop", function (p) { var out = []; for (var i = 0; i < 3; i++) out.push({ i: i, n: n, b: p.bump(), x: p.x }); return out; }, mk);
  T("getter", function (p) { var g = { get v() { n += 3; return n; } }; return { a: n, b: g.v, c: n }; }, mk);
  T("getterArr", function (p) { var g = { get v() { p.x += 3; return n; } }; return [p.x, g.v, p.x]; }, mk);
  T("toPrim", function (p) { var g = { valueOf: function () { n += 5; return 1; } }; return { a: n, b: g + 1, c: n, d: p.x }; }, mk);
  T("tpl", function (p) { var g = { toString: function () { n += 5; return "g"; } }; return { a: n, b: "x" + g, c: n }; }, mk);
  T("newObj", function (p) { function C() { n += 2; this.z = n; } return { a: n, b: new C(), c: n }; }, mk);
  T("spread", function (p) { return { a: n, ...{ q: p.bump() }, c: n }; }, mk);
  T("spreadArr", function (p) { return [n, ...[p.bump()], n]; }, mk);
  T("arg", function (p) { return [].concat({ a: n, b: p.bump() }, n, { c: p.x, d: p.inc() }); }, mk);
  T("local", function (p) { var m = 1; function up() { m++; return m; } var s = { up: up, down: function () { m--; } }; [s].forEach(function (q) { q.up(); }); return { a: m, b: s.up(), c: m, d: s.up(), e: m }; }, mk);
  T("param", function (p) { function f(m) { [1].forEach(function () { m++; }); var g = [function () { m *= 2; return m; }]; return { a: m, b: g[0](), c: m }; } return f(4); }, mk);
  T("incr", function (p) { return { a: n++, b: n, c: n++, d: p.bump(), e: n }; }, mk);
  T("twoLits", function (p) { var a = { u: n, v: null }, b = { u: n, v: null }; a.v = p.bump(); b.v = p.bump(); return [a, b]; }, mk);
  T("twoLitsMixed", function (p) { var a = { u: n, v: null }; var t = p.bump(); var b = { u: n, v: t, w: null }; b.w = p.bump(); a.v = b.w; return [a, b]; }, mk);
  T("global", function (p) { globalThis.gg = 1; var h = [function () { return ++globalThis.gg; }]; return { a: globalThis.gg, b: h[0](), c: globalThis.gg }; }, mk);
  T("computed", function (p) { var o = { a: n, b: null }; var q = p["b" + "ump"](); o.b = q; return [o, q, n]; }, mk);
  T("tryIn", function (p) { var o; try { o = { a: n, b: p.bump(), c: p.none() }; } catch (e) { o = [n, p.x]; } return o; }, mk);
  T("overEarly", function (p) { var o = { v: null, u: n }; o.v = p.bump(); return o; }, mk);
  T("overEarlyRead", function (p) { var o = { v: null, u: p.x, w: 1 }; o.v = p.bump(); return o; }, mk);
  T("twoReads", function (p) { var a = { u: 1, v: null }, b = { u: p.x }; a.v = p.bump(); return [a, b]; }, mk);
  T("arrEarly", function (p) { var a = [0, n, p.x]; a[0] = p.bump(); return a; }, mk);
  T("callSlotStore", function (p) { var o = { a: null, b: null }; o.a = p.bump(); n = 7; o.b = n; return [o, n]; }, mk);
  T("callSlotStoreSum", function (p) { var o = { a: null, b: null, c: null }; o.a = p.bump(); n = 7; var t = p.y; o.b = n + t; o.c = p.bump(); return [o, n]; }, mk);
  var it = (function* (p) { var o = { a: n, b: yield 1, c: n, d: p.bump(), e: n }; yield o; return [n, p.bump(), n]; })(mk());
  T("gen", function () { var r = [it.next().value]; n = 50; r.push(it.next().value, it.next().value); return r; }, mk);
  (async function (p) { var o = { a: n, b: await 1, c: n, d: p.bump(), e: n }; print("async " + JSON.stringify(o)); })(mk());
  n = 80;
})();
