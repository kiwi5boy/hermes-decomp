// versions: 98 99
// B2 (INLINED_HELPERS_PLAN.md): hermesc inlines the small helpers `counter`
// and `box` into their callers but keeps each, because it also escapes. The
// copies become calls to the surviving original; each copy's closures must
// keep reading their own creation's values.
(function () {
  function counter(start, step) {
    var n = start;
    return function () { n += step; return n; };
  }
  function box(v) {
    return { get: function () { return v; }, set: function (w) { v = w; } };
  }
  function makeAll(list) { return list.map(function (v) { return counter(v, v); }); }
  function pair(a, b) { return [box(a), box(b)]; }
  globalThis.keep = [counter, box];
  var fs = makeAll([1, 2]);
  var p = pair("x", "y");
  p[0].set("z");
  var q = pair(1, 2);
  print(globalThis.keep[0](3, 1)(), fs[0](), fs[1](), fs[1](), p[0].get(), p[1].get(), q[1].get(), globalThis.keep[1](7).get());
})();
