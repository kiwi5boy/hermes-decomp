// versions: 98 99
// Defaults that stayed in the body: made in steps, read off `this`, kept under two
// names, or below something else. `length` counts the parameters before the first.
(function () {
  var log = [], mod = { F: { sys: function () { log.push("sys", this === mod.F); return "sys"; } } };
  function P(t) { log.push("P"); this.t = t; }
  function T() { log.push("T"); this.n = 1; }
  [["P", P], ["T", T]].forEach(function (e) { mod[e[0]] = e[1]; });
  mod.memo = function (f, d) { return f().concat(d.length); };
  function pick(x) { log.push("pick"); return x; }
  function show(v) { var s = JSON.stringify(v); var l = log.join(); log = []; return s + " " + l; }
  var o = {
    size: 4, opts: { u: 5 }, full: function () { return this.size * 2; },
    made(a, b = new mod.P(new mod.T())) { return [a, b]; },
    method(a, b = mod.F.sys()) { return [a, b]; },
    filled(a, b = new Uint8Array(3).fill(7)) { return [a, b[2], b.length]; },
    self1(a, b = this.size) { return mod.memo(() => [this.size + a, b], [a, b]); },
    self2(a, b = this.opts.u, c = this.full()) { return mod.memo(() => [a, b, c, this.size], [b]); },
    onlySelf(a = this.size) { return a; },
    two(a, n = -1) { var m = typeof n === "number" ? n : 0; var k = m; for (var i = 0; i < 2; i++) k += n; return [a, m, k, n]; },
    kept(a, b = mod) { return mod.memo(() => [a, b === mod], [a, b]); },
    pattern({ p, q }, r = "r") { return [p, q, r]; },
    helper(a, b = {}) { var f = (x) => typeof x === "function", r = [a, b].map(f); b.z = f; return r.concat([b.z].map(f), [1].filter(f)); },
    // Not to be moved: the pattern reads `p` before the default runs.
    ordered({ p }, r = pick(2)) { return [p, r]; },
  };
  class V { a = null; b = pick("field"); constructor(c = { at: 0 }) { this.c = c; this.d = this.a; } }
  for (var k of ["made", "method", "filled", "self1", "self2", "onlySelf", "two", "kept", "helper"]) {
    print("#" + k, o[k].length);
    print(show(o[k](1))); print(show(o[k](1, 2))); print(show(o[k](undefined, undefined, 9)));
  }
  print("#pattern", o.pattern.length, show(o.pattern({ p: 1 })), show(o.pattern({ q: 1 }, 2)));
  print("#ordered", show(o.ordered({ get p() { log.push("p"); return 1; } })), show(o.ordered({ p: 3 }, 4)));
  print("#V", V.length, show(new V()), show(new V(7)));
})();
