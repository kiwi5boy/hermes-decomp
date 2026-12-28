// Babel's parameter defaults: a test of `arguments` in the body.
var K = 7; var hits = 0; function g() { return ++hits; }
function pick(o) { return o && o.p; }
var mod = { make: function () { return [this === mod, ++hits]; } };
var fs = {
  lit: function (a) { var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : 2; return [a, b]; },
  two: function (a) {
    var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : null;
    var c = arguments.length > 2 && arguments[2] !== undefined ? arguments[2] : true;
    return [a, b, c];
  },
  first: function () { var a = arguments.length > 0 && arguments[0] !== undefined ? arguments[0] : "dark"; var s = {}; if (a === "dark") s.x = 1; return [a, s]; },
  obj: function (a) { var o = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : {}; var p = o.p, q = o.q; return [a, p === undefined ? -1 : p, q]; },
  one: function (a) { var o = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : {}; var t = o.p; return [a, t]; },
  passed: function (a) { var o = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : {}; return Object.assign({}, a, o); },
  arr: function (a) { var o = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : []; o.push(a); return o; },
  filled: function () { var o = arguments.length > 0 && arguments[0] !== undefined ? arguments[0] : { t: 3 }; o.z = 1; return o; },
  call: function (a) { var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : g(); var c = arguments.length > 2 && arguments[2] !== undefined ? arguments[2] : g() + 1; return [a, b, c]; },
  outer: function (a) { var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : K; return [a, b]; },
  earlier: function (a) { var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : a; return [a, b]; },
  plain: function (a) {
    var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : "info";
    var c = arguments.length > 2 ? arguments[2] : undefined;
    return [a, b, c, pick(c)];
  },
  only: function (a) { var c = arguments.length > 1 ? arguments[1] : undefined; return [a, c]; },
  gap: function () {
    var a = arguments.length > 0 && arguments[0] !== undefined ? arguments[0] : 1;
    var c = arguments.length > 2 && arguments[2] !== undefined ? arguments[2] : 3;
    return [a, c];
  },
  skips: function () { var a = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : 1; return [a]; },
  count: function (a) { var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : 2; return [arguments.length, a, b]; },
  whole: function (a) { var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : 2; return [[].slice.call(arguments), a, b]; },
  set: function (a) { arguments[1] = 9; var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : 2; return [a, b]; },
  cap: function (a) { var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : 4; var f = function () { b = b + 1; return a; }; f(); return [f(), b]; },
  fnd: function (a) { var cb = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : function (x) { return x + "!"; }; return typeof cb === "function" ? cb(a) : cb; },
  late: function (a) { hits += 10; var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : g(); return [a, b]; },
  loop: function (a) { var n = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : 3; var t = 0; for (var i = 0; i < n; i++) t += i; return [a, t]; },
  inloop: function (a) { var t = []; for (var i = 0; i < 2; i++) { var o = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : {}; o.i = (o.i || 0) + 1; t.push(o.i); } return t; },
  capnum: function () { var s = arguments.length > 0 && arguments[0] !== undefined ? arguments[0] : 1.5; return (function (x) { return x * s + s; })(2); },
  capundef: function () { var s = arguments.length > 0 && arguments[0] !== undefined ? arguments[0] : undefined; return [1].map(function (x) { return s == null ? x : s; }); },
  method: function (a) { var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : mod.make(); return [a, b]; },
  has: function (a) { return arguments.length > 1 && arguments[1] !== undefined; },
};
function decl(a) { var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : "d"; return a + b; }
fs.decl = decl;
for (var k in fs) {
  print("#" + k, fs[k].length);
  [[], [5], [5, 6], [undefined, 6], [null, null, null], [{ p: 1 }, undefined, 3], [1, { p: 2, q: 3 }, { p: 4 }]].forEach(function (args) {
    try { print(JSON.stringify(fs[k].apply(null, JSON.parse(JSON.stringify(args)).map(function (x, i) { return args[i] === undefined ? undefined : x; }))), hits); } catch (e) { print("threw", e.name); }
  });
}
