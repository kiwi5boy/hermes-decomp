// versions: 98 99
// d3's scales: `transformer` is inlined into each scale, and `range`, inside it, twice in
// each copy. The one compiled setter reads `f` on the scope it is created on and
// `interpolate` and `scale` one further out, which is a different scope per scale.
(function () {
  function transformer() {
    var interpolate = function (t) { return t; };
    var calls = 0;
    function scale(x) { calls += 1; return interpolate(x) + "#" + calls; }
    function range(f) {
      return function (a) {
        if (arguments.length) { interpolate = f(a); return scale; }
        return interpolate(0) + "@" + calls;
      };
    }
    scale.range = range(function (a) { return function (t) { return a + t; }; });
    scale.rangeRound = range(function (a) { return function (t) { return Math.round(a + t); }; });
    return scale;
  }
  function linear() { var s = transformer(); s.kind = "linear"; return s; }
  function log() { var s = transformer(); s.kind = "log"; s.base = 10; return s; }
  var a = linear(), b = log(), c = linear();
  a.range(1.5);
  b.rangeRound(2.6);
  print(a.kind, a(1), a(2), a.range(), b.kind, b(1), b.rangeRound(), c(5), c.range());
})();
