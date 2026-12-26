// versions: 98 99
// A helper hermesc inlined everywhere and then dropped: no creator's body is the helper alone,
// so there is nothing to call (ts-pattern's `chainable`, Discord module 5745). INLINED_HELPERS_PLAN.md
// B3a builds the function from the copies.
(function () {
  function tagged(p) {
    return Object.assign(p, {
      and: function (q) { return p.tag + "&" + q.tag; },
      or: function (q) { return p.tag + "|" + q.tag; },
      select: function (k) { return k === undefined ? "sel:" + p.tag : k + ":" + p.tag; }
    });
  }
  function starts(s) { var t = "starts " + s; return tagged({ tag: t, n: s.length }); }
  function ends(s) { var t = "ends " + s; return tagged({ tag: t, n: -s.length }); }
  function both(a, b) { return [tagged({ tag: a }), tagged({ tag: b })]; }
  function maybe(x) { if (x) { print("yes"); return tagged({ tag: "m" + x }); } return tagged({ tag: "none" }); }
  globalThis.api = { starts: starts, ends: ends, both: both, maybe: maybe };
  var a = api.starts("x"), b = api.ends("yy"), c = api.both("p", "q");
  print([a.and(b), b.or(a), c[0].and(c[1]), c[1].select(), c[0].select("k"), a.n, b.n].join(" "));
  print(api.maybe(1).or(api.maybe(0)), a.and === api.starts("x").and, a.select("z"));
})();
