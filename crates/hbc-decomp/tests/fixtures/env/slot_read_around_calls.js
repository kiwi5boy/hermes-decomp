// versions: 96 98 99
// A captured variable a call changes: read before the call it has the old value, read
// after it the new one, and a store after the call stays after it.
(function () {
  var n = 0;
  globalThis.bump = function () { "noinline"; n++; return "b" + n; };
  globalThis.a1 = function () { "noinline"; var a = n; bump(); return a + ":" + n; };
  globalThis.a2 = function (m) { "noinline"; return m.set(n, bump()) + "," + n; };
  globalThis.a3 = function () { "noinline"; var r = bump(); return n + r; };
  globalThis.a4 = function (o) { "noinline"; var t = o.f(); n++; return n + ":" + t; };
  globalThis.a5 = function (o) { "noinline"; var t = n; n = 5; var u = bump(); return t + u + n; };
  globalThis.a6 = function (o) { "noinline"; return [n, bump(), n, bump(), n].join(); };
  print(a1(), a2({ set: function (a, b) { return a + "/" + b; } }), a3(), a4({ f: bump }), a5(), a6());
})();
