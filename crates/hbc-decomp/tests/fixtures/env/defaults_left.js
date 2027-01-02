// versions: 98 99
// The defaults of `defaults_left_babel`, as ES6 writes them.
(function () {
  var log = [], on = null;
  var mod = { make: function (n) { log.push("make", this === mod); return [n]; }, now: function () { log.push("now"); return 9; } };
  function isOff() { return !on; }
  [1].forEach(function () { mod.at = 1; });
  var fs = {
    pattern(a, { p, q }, t = mod.now()) { return [a, p, q, t]; },
    first({ p, q = 2 }, t = mod.now(), u = 1) { return [p, q, t, u]; },
    // The pattern's object is read again.
    again(o, t = mod.now()) { return [o.p, o.q, t]; },
    outer(v = true) { on = v; if (on) log.push("on"); return isOff(); },
    object(v = {}) { on = v; return [1].map(() => on); },
    below(t = mod.now()) { function f() { return [t, mod.at]; } return [f(), [1].map(f)]; },
    // By hand: the pattern is read only if there is no second argument.
    hand(a, b) { if (b === undefined) { var { p } = a; b = p; } return [a, b]; },
  };
  for (var k in fs) {
    print("#" + k, fs[k].length);
    [[{ p: 1 }], [{ p: 1 }, { q: 2 }], [{ q: 3 }, { p: 4 }, 5], [undefined, undefined], [{ get p() { log.push("p"); return 6; } }, undefined, 0]].forEach(function (args) {
      var r;
      try { r = JSON.stringify(fs[k].apply(null, args)); } catch (e) { r = "threw " + e.name; }
      print(r, log.join()); log = []; on = null;
    });
  }
})();
