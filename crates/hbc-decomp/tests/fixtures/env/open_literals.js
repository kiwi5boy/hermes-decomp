// A literal whose values are ready at different times: what may stand between it and its last value, and what may not.
(function () {
  var log = [], n = 1;
  function T(name, f) { var r; log = []; n = 1; try { r = f(mk()); } catch (e) { r = "threw " + e.message; } print(name + " " + JSON.stringify([r, log, n])); }
  function mk() {
    return {
      x: 1, y: 2, no: null, list: [3, 4, 5], sub: { k: 7, get: function (v) { log.push("get"); return this.k + (v || 0); } },
      hit: function (v) { log.push("hit"); this.x += 10; n += 1; return v; },
      get seen() { log.push("seen"); return { ask: function (v) { log.push("ask"); return v; } }; }
    };
  }
  // A block that leaves nothing.
  T("ifPlain", function (p) { var s = p.y; if (!s) { s = "none"; } return { a: p.x, b: s, c: p.list }; });
  T("ifDefault", function (p) { return { a: p.x, b: p.no == null ? "d" : p.no, c: p.y ? p.x : p.y, d: 1 }; });
  T("ifNested", function (p) { return { a: p.x, b: p.y ? (p.no ? 1 : 2) : 3, c: [p.x, p.no ? 1 : p.y] }; });
  T("optional", function (p) { return { a: p.x, b: p.no?.z, c: p.sub?.k, d: p.sub?.get(1) }; });
  // One that changes what the literal has read.
  T("ifStores", function (p) { var o = { a: p.x, b: null }; var t = 0; if (p.y) { p.x = 5; t = p.x; } o.b = t; return o; });
  T("ifCalls", function (p) { return { a: p.x, b: p.y ? p.hit(3) : 4, c: p.x }; });
  T("ifCallsVar", function (p) { return { a: n, b: p.y ? p.hit(3) : 4, c: n }; });
  T("callThenIf", function (p) { return { a: p.hit(1), b: p.y ? p.x : 0, c: p.x }; });
  // One that leaves: the read before it has happened by then.
  T("ifReturns", function (p) { var o = { a: p.seen, b: null }; var t = p.y; if (t > 1) { return "out"; } o.b = t; return o; });
  T("ifThrows", function (p) { var o = { a: p.seen, b: null }; var t = p.y; if (t > 1) { throw new Error("out"); } o.b = t; return o; });
  T("loopContinues", function (p) { var out = []; for (var v of p.list) { var o = { a: p.seen, b: null }; var t = v; if (v === 4) continue; o.b = t; out.push(o.b); } return out; });
  // A loop or a switch that only leaves itself.
  T("loopBreaks", function (p) { var o = { a: p.x, b: null }; var t = 0; for (var v of p.list) { if (v === 4) break; t += v; } o.b = t; return o; });
  T("switchBreaks", function (p) { var o = { a: p.x, b: null }; var t; switch (p.y) { case 1: t = "one"; break; case 2: t = "two"; break; default: t = "more"; } o.b = t; return o; });
  // A function made in between.
  T("fnBetween", function (p) { var o = { a: p.x, f: null, b: null }; var f = function () { return p.y; }; o.f = f; o.b = p.y; return [o.a, o.f(), o.b]; });
  T("fnKept", function (p) { var o = { a: null, b: null, c: null }; var f = function (v) { return v + (o.b || 0); }; o.a = f; o.b = p.y; o.c = f; return [o.a(1), o.b, o.c === o.a]; });
  T("fnKeptRuns", function (p) { var o = { a: null, b: null, c: null }; var f = function (v) { return v + (o.a ? 1 : 0); }; o.a = f; o.b = f(p.y); o.c = f; return [o.a(1), o.b, o.c === o.a]; });
  T("fnSeesIt", function (p) { var o = { a: 1, b: null }; var f = function () { return o ? o.a : "none"; }; var t = f(); o.b = t; return o; });
  T("fnSeesItInValue", function (p) { var o = { a: 1, b: null }; var f = function () { return o ? o.a : "none"; }; o.b = f(); return o; });
  T("fnSeesItMapped", function (p) { var o = { a: p.x, b: null }; o.b = p.list.map(function (v) { return v + (o ? o.a : 100); }); return o; });
  // An object read only for its method.
  T("method", function (p) { return { a: p.hit(1), b: p.sub.get(2), c: p.sub.get(3) }; });
  T("methodArr", function (p) { return [p.hit(1), p.sub.get(2), p.hit(3), p.sub.get(n)]; });
  T("methodGetter", function (p) { return { a: p.hit(1), b: p.seen.ask(p.hit(2)), c: p.x }; });
  T("methodArg", function (p) { return { a: p.hit(1), b: p.sub.get(p.sub.k), c: p.sub.get(p.hit(4)) }; });
  T("methodReplaced", function (p) { var s = p.sub; var o = { a: p.hit(1), b: null }; p.sub = { get: function () { return "new"; } }; o.b = s.get(2); return o; });
  T("methodArgReplaces", function (p) { return { a: p.hit(1), b: p.sub.get((p.sub = null, 5)) }; });
  T("methodTwice", function (p) { var s = p.sub; return { a: p.hit(1), b: s.get(2), c: s.get(3) }; });
})();
