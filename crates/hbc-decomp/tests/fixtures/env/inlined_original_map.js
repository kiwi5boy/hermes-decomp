// versions: 98 99
// B2 (INLINED_HELPERS_PLAN.md): hermesc inlines `counter` into a map callback and keeps it,
// because it escapes. The copy filled both of the scope's slots from one argument; printed as
// a copy it read the original's slot. As a call to the original it reads its own.
(function () {
  function counter(start, step) {
    var n = start;
    return function () { n += step; return n; };
  }
  function a() { var c = counter(1, 2); c(); return c(); }
  function b(x) { var c = counter(x, 10); c(); c(); return c(); }
  function d(list) { return list.map(function (v) { return counter(v, v); }); }
  globalThis.keep = counter;
  var fs = d([1, 2]);
  print(a(), b(5), globalThis.keep(3, 1)(), fs[0](), fs[1](), fs[1]());
})();
