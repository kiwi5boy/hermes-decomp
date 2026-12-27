// versions: 96 98 99
// d3-scale's `bimap`: `normalize`, inlined, keeps its own `b` in a scope that
// prints flat beside `bimap`'s. Its divisor and `bimap`'s `d0` hold the same
// value first and took one name, so the divisor became the function put in
// `d0` afterwards.
globalThis.lib = { constant: function (x) { return function () { return x; }; } };
(function () {
  // An import: read from the module's scope, on which `normalize`'s is built.
  var constant = globalThis.lib.constant;
  function normalize(a, b) {
    return (b -= (a = +a))
      ? function (x) { return (x - a) / b; }
      : constant(isNaN(b) ? NaN : 0.5);
  }
  function bimap(domain, range, interpolate) {
    var d0 = domain[0], d1 = domain[1], r0 = range[0], r1 = range[1];
    if (d1 < d0) d0 = normalize(d1, d0), r0 = interpolate(r1, r0);
    else d0 = normalize(d0, d1), r0 = interpolate(r0, r1);
    return function (x) { return r0(d0(x)); };
  }
  // Two callers: hermesc leaves `bimap` a function of its own, as in d3.
  function mix(a, b) { return function (t) { return a * (1 - t) + b * t; }; }
  globalThis.scale = function (domain, range) { return bimap(domain, range, mix); };
  globalThis.steps = function (domain, range) {
    return bimap(domain, range, function (a, b) { return function (t) { return t < 0.5 ? a : b; }; });
  };
})();
var up = globalThis.scale([0, 10], [100, 200]);
var down = globalThis.scale([10, 0], [100, 200]);
print([up(5), up(1), down(5), down(1), globalThis.scale([3, 3], [0, 8])(1), globalThis.steps([9, 1], [0, 8])(2)].join());
