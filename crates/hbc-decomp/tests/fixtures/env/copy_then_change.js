// A copy of a captured variable, still read after the variable changes, is a variable of its own.
(function () {
  var n = 1, cur = null, depth = 0, list = [], str = "s";
  function T(name, f, make) { var r; n = 1; cur = null; depth = 0; list = [1]; str = "s"; try { r = f(make(), 5); } catch (e) { r = "threw " + e.message; } print(name + " " + JSON.stringify([r, n, cur, depth, list, str])); }
  function mk() { return { bump: function () { n += 10; return n; }, set: function (v) { cur = v; return cur; }, deep: function () { depth++; return depth; } }; }
  T("incrTwice", function (p) { return { a: n++, b: n, c: n++, d: n }; }, mk);
  T("incrThree", function (p) { var a = n++, b = n++, c = n++; return [a, b, c, n]; }, mk);
  T("preTwice", function (p) { var a = ++n, b = ++n; return [a, b, a]; }, mk);
  T("mixed", function (p) { var a = n++, b = --n, c = n++ + n++; return [a, b, c]; }, mk);
  T("incrCall", function (p) { var a = ++n; p.bump(); return [a, n]; }, mk);
  T("sumCall", function (p, q) { n = n + q; var a = n; p.bump(); return [a, n]; }, mk);
  T("saveRestore", function (p, q) { var old = cur; cur = q; var r = p.deep() + cur; cur = old; return r; }, mk);
  T("saveCall", function (p, q) { var old = depth; p.deep(); p.deep(); var r = [old, depth]; depth = old; return r; }, mk);
  T("saveTry", function (p, q) { var old = n; n = 9; try { p.bump(); } finally { n = old; } return old; }, mk);
  T("setThenOther", function (p, q) { var t = q + 1; n = t; n = t * 2; return [t, n]; }, mk);
  T("branch", function (p, q) { var t = q + 1; n = t; if (p.deep()) n = 3; return [t, n]; }, mk);
  T("loop", function (p, q) { var out = []; for (var i = 0; i < 3; i++) { var t = n * 2; out.push(t); n = t; n = t + i; out.push(t, n); } return out; }, mk);
  T("loopCarry", function (p, q) { var t = q + n; for (var i = 0; i < 3; i++) { n = t + i; t = n + t; n = t; } return [t, n]; }, mk);
  T("swap", function (p, q) { var t = n; n = depth; depth = t; return [t, n, depth]; }, mk);
  T("arr", function (p, q) { var t = list; list = [2, 3]; return [t, list]; }, mk);
  T("arrMade", function (p, q) { var t = [q]; list = t; list = t.concat(1); return [t, list]; }, mk);
  T("strJoin", function (p, q) { var t = str + "a"; str = t; str = t + "b"; return [t, str]; }, mk);
  T("strJoinCall", function (p, q) { var g = [function () { str += "!"; }]; var t = str + "a"; str = t; g[0](); return [t, str]; }, mk);
  T("own", function (p, q) { var m = q + 1; var k = m; var g = [function () { m *= 2; return m; }]; g[0](); return [k, m, g[0](), k]; }, mk);
  T("ownIncr", function (p, q) { var m = q; var g = [function () { return m; }]; return [m++, m++, g[0](), ++m, m, g[0]()]; }, mk);
  T("ownLate", function (p, q) { var m = q; var g = [function () { return m; }]; var t = m + 1; var r = g[0](); m = t; return [r, t, g[0]()]; }, mk);
  T("ownNext", function (p, q) { var m = null; var g = [function () { return m; }]; var t = { v: q }; var r = g[0](); m = t; t = { v: 9 }; return [r, t, g[0]()]; }, mk);
  T("ownStep", function (p, q) { var m = 0; var g = [function () { return m; }]; var i = 0, out = []; while (i < 3) { m = i; i = i + 1; out.push(g[0](), i); } return [out, g[0](), i]; }, mk);
  T("ownBlock", function (p, q) { var o = []; for (let i = 0; i < 3; i++) { let j = i; o.push(function () { return j++; }); } return o.map(function (f) { return f() + f(); }); }, mk);
  T("ownDefault", function (p, q) { var m = q; if (q === 5) m = p.deep(); var g = [function () { return m; }]; var t = m; m = 8; return [t, g[0]()]; }, mk);
  T("closureLate", function (p, q) { var t = q + 1; n = t; var g = [function () { return t; }]; n = 2; return [g[0](), n]; }, mk);
  T("cond", function (p, q) { var t = n; return [t === 1 ? (n = 4) : t, t, n]; }, mk);
  T("obj", function (p, q) { var o = { v: q }; cur = o; cur = { v: o.v + 1 }; return [o, cur]; }, mk);
})();
