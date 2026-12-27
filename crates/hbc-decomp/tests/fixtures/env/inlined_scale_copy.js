// versions: 96 98 99
// d3-scale's time scale: `calendar` is inlined into the function that starts it and into
// its own `copy`, so `copy` creates itself. Each scale must keep its own values.
(function () {
  function base() { var d = [0, 1]; var s = function (x) { return x; }; s.domain = function (v) { return v ? (d = v, s) : d; }; return s; }
  function copy(from, to) { return to.domain(from.domain()); }
  function calendar(ticks, interval, year, format) {
    var scale = base(), domain = scale.domain;
    var fine = format(".L"), coarse = format("%Y");
    function tickFormat(d) { return year(d) < d ? fine : coarse; }
    scale.ticks = function (n) { var d = domain(); return ticks(d[0], d[1], n == null ? 10 : n); };
    scale.tickFormat = function (d, f) { return f == null ? tickFormat(d) : format(f); };
    scale.nice = function (n) { var d = domain(); return n ? interval(d[0], n) : scale; };
    scale.copy = function () { return copy(scale, calendar(ticks, interval, year, format)); };
    return scale;
  }
  globalThis.time = function (tag) {
    return calendar(function (a, b, n) { return tag + a + b + n; }, function (a, n) { return tag + "i" + a + n; },
      function (d) { return d - (d % 2); }, function (f) { return tag + f; }).domain([2, 3]);
  };
  globalThis.utc = function () {
    return calendar(function (a) { return "u" + a; }, function (a) { return "ui" + a; }, function (d) { return d; }, function (f) { return "u" + f; }).domain([5, 6]);
  };
  var a = time("a"), b = time("b"), c = a.copy(), d = c.copy(), u = utc().copy();
  c.domain([7, 8]);
  print(a.ticks(), b.ticks(1), c.ticks(2), d.ticks(3), u.ticks());
  print(a.tickFormat(3), c.tickFormat(4), d.tickFormat(3, "x"), u.tickFormat(3), b.nice(4), b.nice() === b, d.nice() === d, d.nice(5), u.nice(1));
})();
