(function () {
  function check(specs, v) { var out = []; for (var k in specs) { if (specs.hasOwnProperty(k)) { var err; try { if (typeof specs[k] !== "function") { var e = Error("bad " + k); e.name = "Inv"; throw e; } err = specs[k](v, k); } catch (ex) { err = ex; } if (err && !(err instanceof Error)) print("warn", k); if (err instanceof Error) out.push(err.message); } } return out.join(); }
  print(check({ a: function () { return null; }, b: 3, c: function () { throw new Error("thrown"); }, d: function () { return new Error("given"); }, e: function () { return "odd"; } }, 1));
})();
