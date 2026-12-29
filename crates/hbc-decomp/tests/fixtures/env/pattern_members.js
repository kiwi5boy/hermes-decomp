// Array patterns that set members, not variables.
(function () {
  function log(name) { return function (v) { print(name, v); return v; }; }
  function pair(o, src) { [o.x, o.y] = src; return [o.x, o.y].join(); }
  function mixed(o, src) { var a, b; [a, o.y, b] = src; return [a, o.y, b].join(); }
  function defaults(o, src) { [o.x = 5, o["y z"] = o.x + 1] = src; return [o.x, o["y z"]].join(); }
  function rest(o, src) { [o.first, ...o.more] = src; return o.first + ":" + o.more.join("/"); }
  function swap(l, i, j) { [l[i], l[j]] = [l[j], l[i]]; return l.join(); }
  function self() { [this.a, this.b] = this.src; return this.a + this.b; }
  var kept = {};
  function outer(src) { [kept.p, , kept.q] = src; return JSON.stringify(kept); }
  function calls(f, src) { [f("l").x, f("r").x] = src; return "called"; }
  function setters(src) {
    var o = { set x(v) { print("x", v); }, set y(v) { print("y", v); } };
    [o.x, o.y] = src;
    return "set";
  }
  function* steps() { try { print("one"); yield 1; print("two"); yield 2; print("three"); yield 3; } finally { print("closed"); } }
  print(pair({}, [1, 2]), pair({}, [1]), pair({}, []), mixed({}, "abc"), mixed({}, "a"));
  print(defaults({}, []), defaults({}, [1]), defaults({}, [undefined, 3]), rest({}, [1, 2, 3]), rest({}, []));
  print(swap([1, 2, 3], 0, 2), self.call({ src: [3, 4] }), outer([1, 2, 3]));
  print(calls(function (n) { print(n); return {}; }, steps()));
  print(setters(steps()));
  try { pair(null, steps()); } catch (e) { print(e.constructor.name); }
})();
