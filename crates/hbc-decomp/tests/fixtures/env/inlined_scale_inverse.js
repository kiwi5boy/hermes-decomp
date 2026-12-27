// versions: 96 98 99
// A scale whose inverse has an inverse: `linear` is inlined into its only caller and into
// `inverse`, which so creates itself and is created once outside. Each must keep its own ends.
(function () {
  globalThis.ends = function (a) { "noinline"; return [a[0], a[1]]; };
  function linear(domain, range) {
    var d = ends(domain), r = ends(range);
    var a = d[0], b = d[1], c = r[0], e = r[1];
    function f(x) { return c + (e - c) * (x - a) / (b - a); }
    f.inverse = function () { return linear([c, e], [a, b]); };
    return f;
  }
  globalThis.scale = function (x, y) { return linear(x, y); };
  var s = scale([0, 10], [100, 200]), i = s.inverse(), j = i.inverse(), k = j.inverse();
  print(s(5), i(150), j(5), k(150), s === j);
})();
