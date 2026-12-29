// Shapes another fork fixes: a spread of an array made after the literal, spreads in a
// row, a merged value in a template, a deleted key in a loop, for-of exits.
(function () {
  function say() { print([].slice.call(arguments).map(String).join(" ")); }
  function sp1(a, b) { return [...a, ...b]; } function sp2(a) { return [0, ...a, 9]; } function sp3(a, b, c) { return [...a, 1, 2, ...b, ...c, 3, ...a]; } function sp4(f, a, b) { return f(...a, ...b, 7); }
  say(sp1([1], [2]), sp2([1, 2]), sp3([1], "xy", new Set([8])), sp4(function () { return arguments.length; }, [1], [2, 3]));
  var stringify = JSON.stringify, hasOwnProperty = Object.prototype.hasOwnProperty, slice = Array.prototype.slice;
  function own(o, k) { return hasOwnProperty.call(o, k); } say(own({ f: 1 }, "f"), own({}, "f"), stringify.call(null, [1]), slice.call("abc", 1));
  function recv(o) { return o.fn.call(o); } say(recv({ v: 4, fn: function () { return this && this.v; } }));
  function act(a) { return a.type + "/" + a.type.length; } say(act({ type: "tt" }));
  function tpl(c, s) { var t; if (c) t = s + "A"; else t = `${s}B`; var u = `${t}C${t}`; return [`<${u}>`, ...[t]].join(); } say(tpl(1, "s"), tpl(0, "s"));
  function del(o) { for (var i = 0; i < 2; i++) { var r = delete o["key-" + "x"]; say(r, "key-x" in o); } return delete o.y ? "gone" : "kept"; } say(del({ "key-x": 1, y: 2 }));
  function mv(o) { return [o.f(), `${o.f()}`, o.f()].join(); } var n = 0; say(mv({ f: function () { return ++n; } }));
  function dupe(f) { var r = f(); return r + r + `${r}`; } say(dupe(function () { return ++n; }), n);
  function fill(g) { var body = { nick: g("n") }, e = g("e"); var req = { url: "u", body: body }; req.fail = e.f(); req.then = (function () { var body = 5; return body; })(); return JSON.stringify(req); }
  say(fill(function (k) { return k === "e" ? { f: function () { return "F"; } } : k; }));
  var It = function (n) { var i = 0; return { [Symbol.iterator]() { return this; }, next() { return { done: i >= n, value: i++ }; }, return() { say("closed"); return {}; } }; };
  function fo(n, s) { var t = 0; for (var x of It(n)) { if (x === s) return "r" + t; if (x === 8) break; t += x; } return t; } say(fo(4, -1), fo(5, 3), fo(12, -1));
  function ent(m) { var out = []; for (var [k, v] of m) { out.push(k + v); if (v > 1) out.push(k); } return out.join(); } say(ent(new Map([["a", 1], ["b", 2]])));
  function ES5() { this.l = []; } ES5.prototype.each = function (xs) { var self = this; xs.forEach(function (x) { self.l.push(x * 2); }); return this.l.join(); }; say(new ES5().each([1, 2]));
  var Loose = (function () { function L(a) { this.a = a; } var p = L.prototype; p.map = function (f) { var _t = this; return [1, 2].map(function (x) { return f(x + _t.a); }); }; return L; })(); say(new Loose(3).map(function (x) { return x * x; }));
  globalThis.k = [sp1, sp2, sp3, sp4, own, recv, act, tpl, del, mv, dupe, fill, fo, ent, ES5, Loose];
})();
