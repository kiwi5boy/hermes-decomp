// Calls put back where the compiler copied a body, and functions made where they are used, keep the order of what they read.
(function () {
  var log = [], n = 1;
  function T(name, f, make) { var r; n = 1; log = []; try { r = f(make()); } catch (e) { r = "threw " + e.message; } print(name + " " + JSON.stringify([r, n, log])); }
  function mk() { return { x: 1, bump: function () { n += 10; this.x++; log.push("bump"); return n; } }; }
  function copies(o) { return Object.assign(o, { twice: function () { return copies({ x: o.x * 2 }); }, n: function () { return n; } }); }
  function note(v) { log.push("note" + v); return v; }
  function wrap(v, s) { return { v: v, s: s, get: function () { return v + s + n; }, again: function () { return wrap(v + 1, s); } }; }
  function tag(p, s) { log.push(s); return p.x + s; }
  T("copyArg", function (p) { var m = n; p.bump(); return copies({ x: m }).twice().x; }, mk);
  T("copyRead", function (p) { var m = p.x; p.bump(); return [copies({ x: m }).twice().x, p.x]; }, mk);
  T("copyOrder", function (p) { return [copies({ x: note(1) }).x, copies({ x: note(2) }).twice().x]; }, mk);
  T("copyIn", function (p) { var c = copies({ x: p.x }); p.bump(); return [c.twice().x, c.n(), p.x]; }, mk);
  T("wrapArg", function (p) { var w = wrap(n, p.bump()); return [w.get(), w.again().get(), n]; }, mk);
  T("wrapRead", function (p) { var v = p.x, s = p.bump(); var w = wrap(v, s); p.bump(); return [w.get(), w.again().v]; }, mk);
  T("wrapTwo", function (p) { var a = wrap(n, 1), b; p.bump(); b = wrap(n, 2); return [a.get(), b.get(), a.again().v, b.again().v]; }, mk);
  T("tagRead", function (p) { var x = p.x; var t = tag(p, "a"); p.x = 7; return [x, t, tag(p, "b")]; }, mk);
  T("tagNest", function (p) { return tag({ x: tag(p, "a") }, tag({ x: p.bump() }, "b")); }, mk);
  T("fnBefore", function (p) { var m = n; function g() { return m; } m = p.bump(); return [g(), g()]; }, mk);
  T("fnAfter", function (p) { var m; var g = function () { return m; }; log.push(typeof g()); m = p.bump(); return [g(), n]; }, mk);
  T("fnFlags", function (p) { function w() { return a + ":" + b; } var a = p.x & 1, b = p.bump(); return [w(), w()]; }, mk);
  T("fnHoist", function (p) { var r = [k(1)]; p.bump(); function k(v) { return v + n; } r.push(k(2)); return r; }, mk);
  T("fnLoop", function (p) { var o = []; for (var i = 0; i < 3; i++) { let j = i; o.push(function () { return j + n; }); p.bump(); } return o.map(function (f) { return f(); }); }, mk);
  T("fnCond", function (p) { var g; if (p.x) { var q = p.bump(); g = function () { return q; }; } p.bump(); return [g(), n]; }, mk);
  T("guard", function (p) { var h = p.none; var x = p.bump(); try { return h(x); } catch (e) { return [x, n]; } }, mk);
})();
