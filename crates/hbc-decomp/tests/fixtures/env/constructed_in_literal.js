// versions: 96 98 99
// `{ P: function (t) { … } }` is not `{ P(t) { … } }`: `new` throws on a method.
(function () {
  var log = [];
  var mod = {
    P: function (t) { this.t = t; log.push("P"); },
    _Q: function _Q() { if (!(this instanceof mod._Q)) { return new mod._Q(); } this.q = 1; },
    fn: { init: function (s) { this.s = s; }, plain: function (a) { return this.k + a; }, k: 2 },
    kept(a) { return [a, typeof this]; },
    Method(a) { return a + 1; },
  };
  mod.fn.init.prototype = mod.fn;
  function tried(f) { try { return JSON.stringify(f()); } catch (e) { return e.name; } }
  [["P", mod.P]].forEach(function (e) { log.push(e[0], tried(function () { return new e[1](3); })); });
  print(tried(function () { return new mod.P(1); }), tried(function () { return mod._Q(); }));
  print(tried(function () { var i = new mod.fn.init("x"); return [i.s, i.plain(5), i instanceof mod.fn.init]; }));
  print(tried(function () { return mod.kept(4); }), tried(function () { return mod.Method(4); }));
  print(typeof mod.P.prototype, typeof mod.fn.init.prototype, log.join());
})();
