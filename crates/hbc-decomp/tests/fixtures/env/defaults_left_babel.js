// Babel's parameter defaults that stayed in the body: inside a larger expression,
// below a function or a pattern, into an outer variable, made in steps, never read.
(function () {
  var log = [], K = { k: 1 }, L = 5, on = null, size = 3;
  var mod = { make: function (n) { log.push("make", this === mod); return [n]; }, now: function () { log.push("now"); return 9; } };
  function id(x) { log.push("id"); return x; }
  function touch() { log.push("touch"); size = size + 1; return 1; }
  function isOff() { return !on; }
  [["L", 5]].forEach(function (e) { L = e[1]; });
  var fs = {
    // Inside an expression.
    inside: function (a) { var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : L; return id([a, b]); },
    insideMember: function () { var o = arguments.length > 0 && arguments[0] !== undefined ? arguments[0] : K; var k = o.k; return k; },
    insideLength: function (a) { var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : a.length; return b - 1; },
    insideObject: function () { var b = arguments.length > 0 && arguments[0] !== undefined ? arguments[0] : L; return { fields: b }; },
    // Not moved: the call before it changes what the default reads.
    insideAfter: function (a) { var t = touch(); return [t, arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : size]; },
    // Below a function that reads it.
    below: function () {
      var num = arguments.length > 0 && arguments[0] !== undefined ? arguments[0] : 100; var set = [];
      function ready() { return set.length < num; }
      function add(x) { if (ready()) set.push(x); return ready(); }
      return [add(1), add(2), set, [1].map(ready)];
    },
    belowCalls: function (a) {
      var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : mod.make(a);
      function both() { return [a, b]; }
      return [both(), [1].map(both)];
    },
    // Below a pattern.
    pattern: function (a, _ref) {
      var p = _ref.p, q = _ref.q;
      var t = arguments.length > 2 && arguments[2] !== undefined ? arguments[2] : mod.now();
      return [a, p, q, t];
    },
    // Into an outer variable.
    outer: function () { var v = arguments.length > 0 && arguments[0] !== undefined ? arguments[0] : true; on = v; if (on) log.push("on"); return isOff(); },
    // In steps.
    steps: function (a) {
      var b = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : mod.make(a.size || L);
      return [a, b, [1].map(function () { return b; })];
    },
    // Never read.
    unread: function () { var v = arguments.length > 0 && arguments[0] !== undefined ? arguments[0] : true; return isOff(); },
    // By hand.
    warns: function (a) { if (arguments[1] !== undefined) log.push("one only"); return a; },
  };
  for (var k in fs) {
    print("#" + k, fs[k].length);
    [[[1, 2]], [{ size: 2 }, { p: 1, q: 2 }], ["xy", {}, 3], [undefined, {}, undefined], [0, { k: 4 }]].forEach(function (args) {
      var r;
      try { r = JSON.stringify(fs[k].apply(null, args)); } catch (e) { r = "threw " + e.name; }
      print(r, log.join()); log = []; on = null;
    });
  }
})();
